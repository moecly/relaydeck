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

    def wait_animations(self, selector: str, timeout: float = 5.0):
        return self.wait_script(
            """
            const element = document.querySelector(arguments[0]);
            if (!element) return false;
            return element
              .getAnimations()
              .every((animation) => animation.playState === "finished");
            """,
            [selector],
            timeout=timeout,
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

    def click_segmented(self, text: str, group_label: str | None = None):
        return self.wait_script(
            """
            const wanted = arguments[0];
            const groupLabel = arguments[1];
            const groups = Array.from(document.querySelectorAll(".segmented"));
            const scope = groupLabel
              ? groups.find(
                  (candidate) => candidate.getAttribute("aria-label") === groupLabel
                )
              : document;
            if (!scope) return false;
            const items = Array.from(scope.querySelectorAll(".segmented-item"));
            const item =
              items.find((candidate) => candidate.textContent.trim() === wanted) ||
              items.find((candidate) => candidate.textContent.trim().startsWith(wanted));
            if (!item || item.disabled) return false;
            item.click();
            return true;
            """,
            [text, group_label],
        )

    def click_profile_row(self, name: str):
        return self.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes(arguments[0]));
            const hit = row?.querySelector(".profile-hit");
            if (!hit || hit.disabled) return false;
            hit.click();
            return true;
            """,
            [name],
        )

    def open_profile_menu(self, name: str):
        return self.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes(arguments[0]));
            const trigger = row?.querySelector(".profile-menu-trigger");
            if (!trigger || trigger.disabled) return false;
            trigger.click();
            return true;
            """,
            [name],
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


def cors_probe(url: str, token: str, origin: str):
    request = urllib.request.Request(
        url,
        headers={
            "Authorization": f"Bearer {token}",
            "Origin": origin,
        },
    )
    with urllib.request.urlopen(request, timeout=5) as response:
        return response.status, response.headers.get("Access-Control-Allow-Origin")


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
    reduced_section = compact[index:]

    def motion_rules_ok(block: str) -> bool:
        return (
            ".motion-view-in" in block
            and ".motion-dialog" in block
            and ".motion-pop-in" in block
            and ".language-toggle" in block
            and ".appearance-trigger" in block
            and ".switch-thumb" in block
            and ".select-chevron" in block
            and (".live-dot:after" in block or ".live-dot::after" in block)
            and (
                ".dialog[open]:backdrop" in block
                or ".dialog[open]::backdrop" in block
            )
            and (
                "[data-motion=value-flash]" in block
                or '[data-motion="value-flash"]' in block
            )
            and "animation:none!important" in block
            and "transform:none!important" in block
            and "transition:none!important" in block
            and "transition-property:background-color,border-color,color,opacity!important"
            in block
            and (".12s" in block or "120ms" in block)
        )

    return (
        "0.01ms" not in compact
        and re.search(r"transition:all\b", compact) is None
        and "data-motion-mode=full" in section
        and "data-motion-mode=reduced" in reduced_section
        and motion_rules_ok(section)
        and motion_rules_ok(reduced_section)
        and ".theme-toggle" not in compact
        and ".appearance-toggle" not in compact
    )


def zero_letter_spacing(value) -> bool:
    return value in ("0", "0px", "normal")


def px_value(value) -> float | None:
    if value is None:
        return None
    text = str(value).strip()
    if text.endswith("px"):
        text = text[:-2]
    try:
        return float(text)
    except ValueError:
        return None


def close_px(value, expected: float, tolerance: float = 0.05) -> bool:
    parsed = px_value(value)
    return parsed is not None and abs(parsed - expected) <= tolerance


def check_scale_static(web_dist: str) -> bool:
    dist = Path(web_dist)
    index_path = dist / "index.html"
    css_assets = sorted((dist / "assets").glob("*.css"))
    if not index_path.exists() or not css_assets:
        return False
    html = index_path.read_text(encoding="utf-8")
    html_compact = re.sub(r"\s+", "", html)
    css = "\n".join(path.read_text(encoding="utf-8") for path in css_assets)
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    compact = re.sub(r"\s+", "", css)
    source_texts = []
    source_index = dist.parent / "index.html"
    if source_index.exists():
        source_texts.append(source_index.read_text(encoding="utf-8"))
    source_dir = dist.parent / "src"
    if source_dir.exists():
        for path in sorted(source_dir.rglob("*")):
            if path.is_file() and path.suffix in {".ts", ".tsx", ".css", ".html"}:
                source_texts.append(path.read_text(encoding="utf-8"))
    source_text = "\n".join(source_texts).lower()
    return (
        "--ui-scale" in html_compact
        and "Math.max(0.9" in html_compact
        and "Math.min(6" in html_compact
        and "window.screen.width/1920" in html_compact
        and "window.screen.height/1080" in html_compact
        and "Math.max(0.9,window.innerWidth/1920)" in html_compact
        and "displayScale-scale<0.02" in html_compact
        and "scale.toFixed(3)" in html_compact
        and "requestAnimationFrame(applyUiScale)" in html_compact
        and 'addEventListener("resize",scheduleUiScale' in html_compact
        and 'addEventListener("orientationchange",scheduleUiScale' in html_compact
        and "innerHeight/1080" not in html_compact
        and re.search(r"--ui-scale:(?:0)?\.9(?=[;}])", compact) is not None
        and re.search(r"(?:min-width:1880px|width>=1880px)", compact) is not None
        and re.search(r"(?:min-height:880px|height>=880px)", compact) is not None
        and re.search(r"(?:min-width:2520px|width>=2520px)", compact) is not None
        and re.search(r"(?:min-height:1220px|height>=1220px)", compact) is not None
        and "--ui-scale:1.333" in compact
        and re.search(r"(?:min-width:2840px|width>=2840px)", compact) is not None
        and re.search(r"(?:max-width:3199px|width<=3199px)", compact) is not None
        and re.search(r"(?:min-width:3030px|width>=3030px)", compact) is not None
        and re.search(r"(?:max-width:3599px|width<=3599px)", compact) is not None
        and re.search(r"(?:min-width:3800px|width>=3800px)", compact) is not None
        and "--ui-scale:2" in compact
        and re.search(r"(?:min-width:5060px|width>=5060px)", compact) is not None
        and re.search(r"(?:min-height:2560px|height>=2560px)", compact) is not None
        and "--ui-scale:2.667" in compact
        and re.search(r"(?:min-width:10140px|width>=10140px)", compact) is not None
        and re.search(r"(?:min-height:5360px|height>=5360px)", compact) is not None
        and "--ui-scale:5.333" in compact
        and "--text-md:calc(17px*var(--ui-scale))" in compact
        and "--control-md:calc(40px*var(--ui-scale))" in compact
        and "--row-default:calc(58px*var(--ui-scale))" in compact
        and "--header-height:calc(57px*var(--ui-scale))" in compact
        and "--nav-row:calc(38px*var(--ui-scale))" in compact
        and "--sidebar:calc(252px*var(--ui-scale))" in compact
        and "--sidebar-narrow:calc(216px*var(--ui-scale))" in compact
        and "--page-pad:calc(26px*var(--ui-scale))" in compact
        and "--panel-pad:calc(17px*var(--ui-scale))" in compact
        and "--kpi-min-height:calc(104px*var(--ui-scale))" in compact
        and "data-density=compact" in compact
        and re.search(r'\[data-contrast=(?:high|"high")\]', compact) is not None
        and re.search(
            r'\[data-contrast=(?:standard|"standard")\]', compact
        )
        is not None
        and re.search(
            r'\[data-motion-mode=(?:full|"full")\]', compact
        )
        is not None
        and re.search(
            r'\[data-motion-mode=(?:reduced|"reduced")\]', compact
        )
        is not None
        and "--content-max:max(" in compact
        and "calc(1440px*var(--ui-scale))" in compact
        and re.search(
            r"--content-max:max\(calc\(1440px\*var\(--ui-scale\)\),95%\)",
            compact,
        )
        is not None
        and "85vw" not in compact
        and "calc(520px*var(--ui-scale))" in compact
        and "calc(620px*var(--ui-scale))" in compact
        and "calc(760px*var(--ui-scale))" in compact
        and "max-height:85dvh" in compact
        and "max-height:90dvh" in compact
        and "calc(360px*var(--ui-scale))" in compact
        and "calc(320px*var(--ui-scale))" in compact
        and "calc(344px*var(--ui-scale))" in compact
        and "calc(430px*var(--ui-scale))" in compact
        and "calc(38px*var(--ui-scale))" in compact
        and ".theme-toggle" not in compact
        and ".appearance-toggle" not in compact
        and ".palette-toggle" not in compact
        and ".contrast-toggle" not in compact
        and ".appearance-row" not in compact
        and re.search(
            r"(?:min-aspect-ratio:21/9|aspect-ratio>=21/9)", compact
        )
        is not None
        and re.search(r"(?:min-width:2800px|width>=2800px)", compact) is not None
        and "zoom:" not in compact
        and "devicepixelratio" not in html.lower()
        and "devicepixelratio" not in source_text
        and re.search(r"\bzoom\s*:", source_text) is None
        and re.search(r"innerheight\s*/\s*1080", source_text) is None
    )


def exercise_copy_action(
    marionette: Marionette,
    selector: str,
    label_fragment: str,
    expected_state: str,
) -> dict:
    action = marionette.script(
        """
        const selector = arguments[0];
        const fragment = arguments[1];
        const buttons = Array.from(document.querySelectorAll(selector))
          .filter((button) => button.getClientRects().length > 0);
        const button = buttons.find((candidate) =>
          (candidate.getAttribute("aria-label") || "").includes(fragment)
        );
        if (!button) {
          return {
            found: false,
            available: buttons.map((candidate) => ({
              label: candidate.getAttribute("aria-label") || "",
              value: candidate.dataset.copyValue || "",
            })),
          };
        }
        const beforeLabel = button.getAttribute("aria-label") || "";
        const value = button.dataset.copyValue || "";
        button.dataset.smokeCopyTarget = "true";
        button.click();
        return { found: true, beforeLabel, value };
        """,
        [selector, label_fragment],
    )
    if not action or not action.get("found"):
        return {"ok": False, "reason": "button not found", "action": action}
    matched = marionette.wait_script(
        """
        const button = document.querySelector('[data-smoke-copy-target="true"]');
        return Boolean(button) && button.dataset.copyState === arguments[0];
        """,
        [expected_state],
        timeout=5,
    )
    detail = marionette.script(
        """
        const button = document.querySelector('[data-smoke-copy-target="true"]');
        if (!button) return null;
        const result = {
          state: button.dataset.copyState || "",
          afterLabel: button.getAttribute("aria-label") || "",
          value: button.dataset.copyValue || "",
          copied: (window.__smokeCopied || []).slice(),
          unhandled: (window.__smokeUnhandled || []).slice(),
        };
        delete button.dataset.smokeCopyTarget;
        return result;
        """
    )
    if not matched or not detail:
        return {
            "ok": False,
            "reason": "copy state not reached",
            "action": action,
            "detail": detail,
        }
    base_ok = (
        detail["state"] == expected_state
        and bool(detail["value"])
        and detail["value"] == action["value"]
        and "复制" in action["beforeLabel"]
        and label_fragment in action["beforeLabel"]
        and label_fragment in detail["afterLabel"]
        and not detail["unhandled"]
    )
    if expected_state == "copied":
        ok = (
            base_ok
            and detail["afterLabel"] != action["beforeLabel"]
            and bool(detail["copied"])
            and detail["copied"][-1] == action["value"]
        )
    else:
        ok = (
            base_ok
            and "失败" in detail["afterLabel"]
            and detail["value"] not in detail["copied"]
        )
    return {"ok": ok, "action": action, "detail": detail}


def card_icons_neutral(state: dict, expect_danger: bool) -> bool:
    if not state or not state.get("icons"):
        return False
    expected = state["expected"]
    icons = state["icons"]
    if expect_danger != any(icon["danger"] for icon in icons):
        return False
    for icon in icons:
        neutral = expected["neutral"]
        danger = expected["danger"]
        accent = expected["accent"]
        if icon["danger"]:
            if (
                icon["background"] != danger["background"]
                or icon["color"] != danger["color"]
            ):
                return False
        elif (
            icon["background"] != neutral["background"]
            or icon["color"] != neutral["color"]
            or icon["background"] == accent["background"]
            or icon["color"] == accent["color"]
        ):
            return False
    return True


def primary_action_count(marionette: Marionette) -> int:
    return marionette.script(
        """
        return Array.from(document.querySelectorAll(".btn-primary"))
          .filter((button) => button.getClientRects().length > 0)
          .filter((button) => !button.closest("dialog"))
          .length;
        """
    )


def measure_card_icons(marionette: Marionette) -> dict:
    return marionette.script(
        """
        const probe = (cssText) => {
          const element = document.createElement("span");
          element.style.cssText = cssText;
          document.body.appendChild(element);
          const style = getComputedStyle(element);
          const result = {
            background: style.backgroundColor,
            color: style.color,
          };
          element.remove();
          return result;
        };
        const expected = {
          neutral: probe(
            "background: var(--surface-control); color: var(--text-muted);"
          ),
          accent: probe(
            "background: var(--accent-soft); color: var(--accent-ink);"
          ),
          danger: probe(
            "background: var(--danger-soft); color: var(--danger-ink);"
          ),
        };
        const icons = Array.from(document.querySelectorAll(".card-icon"))
          .filter((element) => element.getClientRects().length > 0)
          .map((element) => {
            const style = getComputedStyle(element);
            return {
              danger: Boolean(element.closest(".settings-group-danger")),
              background: style.backgroundColor,
              color: style.color,
            };
          });
        return { expected, icons };
        """
    )


class FakeController:
    """Small mihomo external-controller fixture for runtime WebUI checks."""

    def __init__(self) -> None:
        self.secret = "browser-smoke-secret"
        self.mode = "rule"
        self.selection = "node-a"
        self.extra_groups = False
        self.delay_requests = []
        self.group_delay_requests = []
        self.delay_delays = {"node-a": 0.4, "node-b": 1.5, "dead": 0.2}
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
                    proxies = {
                        "Proxy": {
                            "name": "Proxy",
                            "type": "Selector",
                            "now": controller.selection,
                            "all": ["node-a", "node-b", "dead"],
                        },
                        "node-a": {
                            "name": "node-a",
                            "type": "Shadowsocks",
                            "history": [{"time": "", "delay": 420}],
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
                    if controller.extra_groups:
                        for index in range(2, 10):
                            name = f"Group-{index:02d}"
                            proxies[name] = {
                                "name": name,
                                "type": "Selector",
                                "now": "node-a",
                                "all": ["node-a", "node-b"],
                            }
                    return self.send_json(200, {"proxies": proxies})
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
                    time.sleep(controller.delay_delays.get(name, 0.05))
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


class FakeIpInfo:
    """Small IP information fixture for the overview exit-IP card."""

    def __init__(self) -> None:
        self.requests = 0
        self.payload = {
            "ip": "203.0.113.42",
            "success": True,
            "country": "Japan",
            "country_code": "JP",
            "region": "Tokyo",
            "city": "Tokyo",
            "latitude": 35.68,
            "longitude": 139.69,
            "connection": {"asn": 2516, "org": "KDDI Corporation"},
            "timezone": {"id": "Asia/Tokyo"},
        }
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(self):
                path = urllib.parse.urlparse(self.path).path
                if path == "/ip":
                    fixture.requests += 1
                    body = json.dumps(fixture.payload).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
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
    ip_info_fixture = FakeIpInfo()
    checks = []
    checks.append(("reduced-motion-css", check_reduced_motion_css(args.web_dist)))
    checks.append(("resolution-scale-static", check_scale_static(args.web_dist)))
    run_id = os.getpid()
    try:
        controller.start()
        subscription_fixture.start()
        ip_info_fixture.start()
        daemon_env = os.environ.copy()
        daemon_env.update(
            {
                "RELAYDECK_IP_INFO_URLS": f"http://127.0.0.1:{ip_info_fixture.port}/ip",
                "RELAYDECK_IP_INFO_DIRECT": "1",
            }
        )
        daemon = subprocess.Popen(
            [
                args.daemon,
                "--home",
                str(home),
                "daemon",
                "--web-dist",
                args.web_dist,
            ],
            env=daemon_env,
            stdout=daemon_log,
            stderr=daemon_log,
        )
        wait_http(f"http://127.0.0.1:{args.port}/healthz")
        token = ensure_session(args.port, "browser smoke API")
        cors_status, cors_origin = cors_probe(
            f"http://127.0.0.1:{args.port}/api/v1/status",
            token,
            "https://relaydeck.home-pc.internal",
        )
        checks.append(
            (
                "cors-default-all-origins",
                cors_status == 200
                and cors_origin == "https://relaydeck.home-pc.internal",
            )
        )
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
        login_popover_before = marionette.script(
            """
            const trigger = document.querySelector(".login-theme .appearance-trigger");
            if (!trigger) return null;
            const described = (trigger.getAttribute("aria-describedby") || "")
              .split(" ")
              .filter(Boolean)
              .map((id) => document.getElementById(id)?.textContent || "")
              .join(" ");
            const value = {
              hasPopup: trigger.getAttribute("aria-haspopup"),
              expanded: trigger.getAttribute("aria-expanded"),
              hasControls: Boolean(trigger.getAttribute("aria-controls")),
              label: trigger.getAttribute("aria-label"),
              described,
            };
            trigger.click();
            return value;
            """
        )
        marionette.wait_script(
            """
            return Boolean(
              document.querySelector('.appearance-popover[role="dialog"]')
            );
            """,
            timeout=5,
        )
        marionette.wait_animations(".appearance-popover")
        login_popover_open = marionette.script(
            """
            const trigger = document.querySelector(".login-theme .appearance-trigger");
            const popover = document.querySelector(
              '.appearance-popover[role="dialog"]'
            );
            if (!trigger || !popover) return null;
            const rect = popover.getBoundingClientRect();
            const overflow = Array.from(popover.querySelectorAll(".segmented")).some(
              (group) => group.scrollWidth > group.clientWidth + 1
            );
            return {
              expanded: trigger.getAttribute("aria-expanded"),
              controlsMatch: trigger.getAttribute("aria-controls") === popover.id,
              fields: Array.from(popover.querySelectorAll("[data-setting]")).map(
                (element) => element.getAttribute("data-setting")
              ),
              fieldLabels: Array.from(
                popover.querySelectorAll(".appearance-field-label")
              ).map((element) => element.textContent.trim()),
              reset: Boolean(
                popover.querySelector('[data-action="appearance-reset"]')
              ),
              inViewport:
                rect.left >= -1 &&
                rect.top >= -1 &&
                rect.right <= window.innerWidth + 1 &&
                rect.bottom <= window.innerHeight + 1,
              overflow,
              highlighted:
                getComputedStyle(trigger).backgroundColor !== "rgba(0, 0, 0, 0)",
            };
            """
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        login_popover_closed = marionette.wait_script(
            """
            const trigger = document.querySelector(".login-theme .appearance-trigger");
            return !document.querySelector(".appearance-popover") &&
              Boolean(trigger) &&
              trigger.getAttribute("aria-expanded") === "false" &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        checks.append(
            (
                "appearance-popover-english",
                login_popover_before is not None
                and login_popover_before["hasPopup"] == "dialog"
                and login_popover_before["expanded"] == "false"
                and login_popover_before["hasControls"]
                and login_popover_before["label"] == "Appearance"
                and "Theme:" in login_popover_before["described"]
                and login_popover_open is not None
                and login_popover_open["expanded"] == "true"
                and login_popover_open["controlsMatch"]
                and login_popover_open["fields"]
                == ["theme", "density", "contrast", "palette", "motion"]
                and login_popover_open["fieldLabels"]
                == ["Theme", "Density", "Contrast", "Palette", "Motion"]
                and login_popover_open["reset"]
                and login_popover_open["inViewport"]
                and not login_popover_open["overflow"]
                and login_popover_open["highlighted"]
                and login_popover_closed is True,
            )
        )
        if not checks[-1][1]:
            print(
                "appearance popover english debug: "
                + json.dumps(
                    {
                        "before": login_popover_before,
                        "open": login_popover_open,
                        "closed": login_popover_closed,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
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
        marionette.script(
            'document.querySelector(".login-theme .appearance-trigger").click();'
        )
        marionette.wait_script(
            'return Boolean(document.querySelector(".appearance-popover"));',
            timeout=5,
        )
        login_appearance = marionette.script(
            """
            const popover = document.querySelector(".appearance-popover");
            if (!popover) return null;
            return {
              labels: Array.from(
                popover.querySelectorAll(".appearance-field-label")
              ).map((element) => element.textContent.trim()),
              settings: Array.from(popover.querySelectorAll("[data-setting]")).map(
                (element) => element.getAttribute("data-setting")
              ),
              resetLabel:
                popover
                  .querySelector('[data-action="appearance-reset"]')
                  ?.textContent.trim() ?? null,
            };
            """
        )
        marionette.script(
            """
            const popover = document.querySelector(".appearance-popover");
            popover
              .querySelector('[data-setting="palette"] [data-value="colorblind"]')
              .click();
            popover
              .querySelector('[data-setting="contrast"] [data-value="high"]')
              .click();
            """
        )
        time.sleep(0.15)
        login_appearance_on = marionette.script(
            """
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.appearance-popover [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: pressed("palette", "colorblind"),
              contrastPressed: pressed("contrast", "high"),
              paletteDefaultPressed: pressed("palette", "default"),
              contrastSystemPressed: pressed("contrast", "system"),
            };
            """
        )
        marionette.script(
            """
            const popover = document.querySelector(".appearance-popover");
            popover
              .querySelector('[data-setting="palette"] [data-value="default"]')
              .click();
            popover
              .querySelector('[data-setting="contrast"] [data-value="system"]')
              .click();
            """
        )
        time.sleep(0.15)
        login_appearance_off = marionette.script(
            """
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.appearance-popover [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: pressed("palette", "colorblind"),
              contrastPressed: pressed("contrast", "high"),
              paletteDefaultPressed: pressed("palette", "default"),
              contrastSystemPressed: pressed("contrast", "system"),
            };
            """
        )
        checks.append(
            (
                "login-appearance-controls",
                login_appearance is not None
                and login_appearance["labels"]
                == ["主题", "密度", "对比度", "色板", "动效"]
                and login_appearance["settings"]
                == ["theme", "density", "contrast", "palette", "motion"]
                and login_appearance["resetLabel"] == "重置"
                and login_appearance_on["paletteAttr"] == "colorblind"
                and login_appearance_on["contrastAttr"] == "high"
                and login_appearance_on["paletteStored"] == "colorblind"
                and login_appearance_on["contrastStored"] == "high"
                and login_appearance_on["palettePressed"] == "true"
                and login_appearance_on["contrastPressed"] == "true"
                and login_appearance_on["paletteDefaultPressed"] == "false"
                and login_appearance_on["contrastSystemPressed"] == "false"
                and login_appearance_off["paletteAttr"] is None
                and login_appearance_off["contrastAttr"] is None
                and login_appearance_off["paletteStored"] == "default"
                and login_appearance_off["contrastStored"] == "system"
                and login_appearance_off["palettePressed"] == "false"
                and login_appearance_off["contrastPressed"] == "false"
                and login_appearance_off["paletteDefaultPressed"] == "true"
                and login_appearance_off["contrastSystemPressed"] == "true",
            )
        )
        marionette.script(
            """
            const popover = document.querySelector(".appearance-popover");
            popover
              .querySelector('[data-setting="theme"] [data-value="dark"]')
              .click();
            popover
              .querySelector('[data-setting="density"] [data-value="compact"]')
              .click();
            popover
              .querySelector('[data-setting="motion"] [data-value="reduced"]')
              .click();
            """
        )
        time.sleep(0.15)
        login_appearance_dirty = marionette.script(
            """
            return {
              themeAttr: document.documentElement.getAttribute("data-theme"),
              densityAttr: document.documentElement.getAttribute("data-density"),
              motionAttr: document.documentElement.getAttribute("data-motion-mode"),
              themeStored: localStorage.getItem("relaydeck.theme"),
              densityStored: localStorage.getItem("relaydeck.density"),
              motionStored: localStorage.getItem("relaydeck.motion"),
            };
            """
        )
        marionette.script(
            """
            document
              .querySelector('.appearance-popover [data-action="appearance-reset"]')
              .click();
            """
        )
        time.sleep(0.15)
        login_appearance_reset = marionette.script(
            """
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.appearance-popover [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            return {
              themeAttr: document.documentElement.getAttribute("data-theme"),
              densityAttr: document.documentElement.getAttribute("data-density"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              motionAttr: document.documentElement.getAttribute("data-motion-mode"),
              themeStored: localStorage.getItem("relaydeck.theme"),
              densityStored: localStorage.getItem("relaydeck.density"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              motionStored: localStorage.getItem("relaydeck.motion"),
              themeSystemPressed: pressed("theme", "system"),
              densityWorkbenchPressed: pressed("density", "workbench"),
              contrastSystemPressed: pressed("contrast", "system"),
              paletteDefaultPressed: pressed("palette", "default"),
              motionSystemPressed: pressed("motion", "system"),
            };
            """
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        marionette.wait_script(
            'return !document.querySelector(".appearance-popover");', timeout=5
        )
        checks.append(
            (
                "appearance-popover-reset",
                login_appearance_dirty["themeAttr"] == "dark"
                and login_appearance_dirty["densityAttr"] == "compact"
                and login_appearance_dirty["motionAttr"] == "reduced"
                and login_appearance_dirty["themeStored"] == "dark"
                and login_appearance_dirty["densityStored"] == "compact"
                and login_appearance_dirty["motionStored"] == "reduced"
                and login_appearance_reset["themeAttr"] is None
                and login_appearance_reset["densityAttr"] is None
                and login_appearance_reset["contrastAttr"] is None
                and login_appearance_reset["paletteAttr"] is None
                and login_appearance_reset["motionAttr"] is None
                and login_appearance_reset["themeStored"] == "system"
                and login_appearance_reset["densityStored"] == "workbench"
                and login_appearance_reset["contrastStored"] == "system"
                and login_appearance_reset["paletteStored"] == "default"
                and login_appearance_reset["motionStored"] == "system"
                and login_appearance_reset["themeSystemPressed"] == "true"
                and login_appearance_reset["densityWorkbenchPressed"] == "true"
                and login_appearance_reset["contrastSystemPressed"] == "true"
                and login_appearance_reset["paletteDefaultPressed"] == "true"
                and login_appearance_reset["motionSystemPressed"] == "true",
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
        checks.append(
            (
                "sidebar-appearance-moved",
                marionette.script(
                    """
                    const sidebar = document.querySelector(".sidebar");
                    const topbar = document.querySelector(".topbar");
                    const refresh = topbar?.querySelector(
                      '.icon-btn[aria-label="刷新"]'
                    );
                    const appearance = topbar?.querySelector(".appearance-trigger");
                    const updated = topbar?.querySelector(".topbar-updated");
                    if (!sidebar || !topbar || !refresh || !appearance || !updated) {
                      return false;
                    }
                    const described = (appearance.getAttribute("aria-describedby") || "")
                      .split(" ")
                      .filter(Boolean)
                      .map((id) => document.getElementById(id)?.textContent || "")
                      .join(" ");
                    const refreshRect = refresh.getBoundingClientRect();
                    const appearanceRect = appearance.getBoundingClientRect();
                    return sidebar.querySelector(".language-toggle") !== null &&
                      sidebar.querySelector(".appearance-trigger") === null &&
                      sidebar.querySelector(".theme-toggle") === null &&
                      sidebar.querySelector(".palette-toggle") === null &&
                      sidebar.querySelector(".contrast-toggle") === null &&
                      (updated.textContent || "").includes("更新于") &&
                      refresh.getAttribute("aria-label") === "刷新" &&
                      appearance.getAttribute("aria-label") === "外观" &&
                      appearance.getAttribute("aria-haspopup") === "dialog" &&
                      appearance.getAttribute("aria-expanded") === "false" &&
                      Boolean(appearance.getAttribute("aria-controls")) &&
                      described.includes("主题") &&
                      described.includes("动效") &&
                      Boolean(refresh.getAttribute("aria-describedby")) &&
                      Math.abs(refreshRect.width - appearanceRect.width) <= 1 &&
                      Math.abs(refreshRect.height - appearanceRect.height) <= 1;
                    """
                )
                is True,
            )
        )
        marionette.script(
            """
            const refresh = document.querySelector(
              '.topbar-actions .icon-btn[aria-label="刷新"]'
            );
            if (!refresh) return false;
            refresh.focus();
            return true;
            """
        )
        topbar_tooltip = marionette.wait_script(
            """
            const tip = document.querySelector(".icon-tooltip");
            if (!tip) return null;
            const rect = tip.getBoundingClientRect();
            const style = getComputedStyle(tip);
            return {
              text: tip.textContent || "",
              visible:
                style.visibility === "visible" &&
                rect.width > 0 &&
                rect.height > 0,
              role: tip.getAttribute("role"),
              inViewport:
                rect.left >= -1 &&
                rect.top >= -1 &&
                rect.right <= window.innerWidth + 1 &&
                rect.bottom <= window.innerHeight + 1,
            };
            """,
            timeout=5,
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        topbar_tooltip_closed = marionette.wait_script(
            'return !document.querySelector(".icon-tooltip");', timeout=5
        )
        marionette.script("document.activeElement?.blur();")
        checks.append(
            (
                "topbar-icon-tooltip",
                topbar_tooltip is not None
                and topbar_tooltip["visible"]
                and topbar_tooltip["role"] == "tooltip"
                and "刷新 daemon 状态" in topbar_tooltip["text"]
                and topbar_tooltip["inViewport"]
                and topbar_tooltip_closed is True,
            )
        )
        overview_ready = marionette.wait_script(
            """
            return Boolean(document.getElementById("home-proxy-group")) &&
              Boolean(document.getElementById("home-proxy-node")) &&
              Boolean(document.querySelector(".home-current-node")) &&
              Boolean(document.querySelector(".home-ip-card")) &&
              Boolean(
                document.querySelector('[data-control="system-proxy"] input[role="switch"]')
              ) &&
              Boolean(document.querySelector('[data-control="tun"] input[role="switch"]'));
            """,
            timeout=15,
        )
        overview_daily_state = marionette.script(
            """
            const systemProxy = document.querySelector('[data-control="system-proxy"]');
            const tun = document.querySelector('[data-control="tun"]');
            const text = document.body.innerText;
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            const openRuntime = Array.from(
              document.querySelectorAll(".page-header .btn-secondary")
            ).find((button) => button.textContent.trim() === "打开运行页");
            const trafficLabel = document.querySelector(".traffic-metric-label");
            const ipCard = document.querySelector(".home-ip-card");
            return {
              scale,
              systemChecked: systemProxy?.querySelector("input[role='switch']")?.checked,
              tunChecked: tun?.querySelector("input[role='switch']")?.checked,
              systemText: systemProxy?.innerText ?? "",
              tunText: tun?.innerText ?? "",
              hasModes: Boolean(document.querySelector('.segmented[aria-label="代理模式"]')),
              hasGroupPicker: Boolean(document.getElementById("home-proxy-group")),
              hasNodePicker: Boolean(document.getElementById("home-proxy-node")),
              hasInlineNodeList: Boolean(
                document.querySelector(".home-proxy-card .proxy-node-list")
              ),
              hasIpCard: Boolean(ipCard),
              ipOffline: ipCard?.innerText.includes("内核未运行") ?? false,
              hasOpenRuntime:
                Boolean(openRuntime) &&
                openRuntime.getClientRects().length > 0 &&
                openRuntime.classList.contains("btn-secondary"),
              hasTrafficCard: text.includes("Traffic Stats"),
              trafficOffline: text.includes("启动内核后显示实时流量。"),
              trafficLabelFontSize: trafficLabel
                ? getComputedStyle(trafficLabel).fontSize
                : null,
              hasProfileCard: text.includes("当前配置"),
              kpiOff: text.includes("系统代理 关") && text.includes("TUN 关"),
              hasLifecycle: text.includes("核心生命周期"),
              hasDiagnostics: text.includes("最近事件"),
              copyButtons: document.querySelectorAll(".main .copy-button").length,
            };
            """
        )
        overview_daily_ok = (
            overview_ready is True
            and overview_daily_state["systemChecked"] is False
            and overview_daily_state["tunChecked"] is False
            and "已关闭" in overview_daily_state["systemText"]
            and "待清理" not in overview_daily_state["systemText"]
            and "已关闭" in overview_daily_state["tunText"]
            and "待清理" not in overview_daily_state["tunText"]
            and overview_daily_state["hasModes"]
            and overview_daily_state["hasGroupPicker"]
            and overview_daily_state["hasNodePicker"]
            and not overview_daily_state["hasInlineNodeList"]
            and overview_daily_state["hasIpCard"]
            and overview_daily_state["ipOffline"]
            and overview_daily_state["hasOpenRuntime"]
            and overview_daily_state["hasTrafficCard"]
            and overview_daily_state["trafficOffline"]
            and close_px(
                overview_daily_state["trafficLabelFontSize"],
                14 * overview_daily_state["scale"],
                0.05,
            )
            and overview_daily_state["hasProfileCard"]
            and overview_daily_state["kpiOff"]
            and not overview_daily_state["hasLifecycle"]
            and not overview_daily_state["hasDiagnostics"]
            and overview_daily_state["copyButtons"] == 0
        )
        if not overview_daily_ok:
            print(
                "overview daily debug: "
                + json.dumps(overview_daily_state, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("overview-daily-controls", overview_daily_ok))

        proxy_controls_url = f"http://127.0.0.1:{args.port}/api/v1/proxy-controls"
        marionette.script(
            """
            document
              .querySelector('[data-control="system-proxy"] input[role="switch"]')
              .click();
            """
        )
        marionette.wait_text("操作失败", timeout=10)
        marionette.wait_script(
            """
            const input = document.querySelector(
              '[data-control="system-proxy"] input[role="switch"]'
            );
            return Boolean(input) && !input.disabled;
            """,
            timeout=10,
        )
        system_proxy_failure = marionette.script(
            """
            const tile = document.querySelector('[data-control="system-proxy"]');
            const input = tile?.querySelector("input[role='switch']");
            return {
              checked: Boolean(input?.checked),
              disabled: Boolean(input?.disabled),
              status: tile?.innerText ?? "",
              successShown: document.body.innerText.includes("系统代理已启用"),
            };
            """
        )
        system_proxy_config = json_api(config_url, token)["system_proxy"]
        system_proxy_controls = json_api(proxy_controls_url, token)["system_proxy"]
        checks.append(
            (
                "overview-system-proxy-failure",
                system_proxy_failure["checked"] is False
                and system_proxy_failure["disabled"] is False
                and not system_proxy_failure["successShown"]
                and "已关闭" in system_proxy_failure["status"]
                and system_proxy_config["enabled"] is False
                and system_proxy_controls["configured"] is False,
            )
        )
        marionette.script(
            """
            const button = document.querySelector(".notice-stack .banner > .icon-btn");
            if (button) button.click();
            return true;
            """
        )
        marionette.wait_text_absent("操作失败")
        marionette.script(
            """
            document.querySelector('[data-control="tun"] input[role="switch"]').click();
            """
        )
        marionette.wait_text("操作失败", timeout=10)
        marionette.wait_script(
            """
            const input = document.querySelector('[data-control="tun"] input[role="switch"]');
            return Boolean(input) && !input.disabled;
            """,
            timeout=10,
        )
        tun_failure = marionette.script(
            """
            const tile = document.querySelector('[data-control="tun"]');
            const input = tile?.querySelector("input[role='switch']");
            return {
              checked: Boolean(input?.checked),
              disabled: Boolean(input?.disabled),
              status: tile?.innerText ?? "",
              successShown: document.body.innerText.includes("TUN 已启用"),
            };
            """
        )
        tun_config = json_api(config_url, token)["tun"]
        tun_controls = json_api(proxy_controls_url, token)["tun"]
        checks.append(
            (
                "overview-tun-failure",
                tun_failure["checked"] is False
                and tun_failure["disabled"] is False
                and not tun_failure["successShown"]
                and "已关闭" in tun_failure["status"]
                and tun_config["enabled"] is False
                and tun_controls["configured"] is False,
            )
        )
        marionette.script(
            """
            const button = document.querySelector(".notice-stack .banner > .icon-btn");
            if (button) button.click();
            return true;
            """
        )
        marionette.wait_text_absent("操作失败")

        density = marionette.script(
            """
            const root = document.documentElement;
            const rootStyle = getComputedStyle(root);
            const pick = (selector) => document.querySelector(selector);
            const rect = (element) => {
              if (!element) return null;
              const box = element.getBoundingClientRect();
              return {
                left: box.left,
                right: box.right,
                top: box.top,
                width: box.width,
                height: box.height,
              };
            };
            const style = (selector) => {
              const element = pick(selector);
              return element ? getComputedStyle(element) : null;
            };
            const kpis = Array.from(
              document.querySelectorAll('.kpi-strip[data-count="5"] > .kpi')
            );
            const strip = pick('.kpi-strip[data-count="5"]');
            const realDefaultBtn = pick(".btn:not(.btn-sm)");
            const btnProbe = realDefaultBtn ? null : document.createElement("button");
            if (btnProbe) {
              btnProbe.className = "btn";
              btnProbe.textContent = "probe";
              btnProbe.style.cssText =
                "position:absolute;left:-9999px;top:0;visibility:hidden;";
              document.body.appendChild(btnProbe);
            }
            const defaultBtn = realDefaultBtn ?? btnProbe;
            const smallBtn = pick(".btn.btn-sm");
            const eyebrow = style(".eyebrow");
            const kpiLabel = style(".kpi-label");
            const pageDescription = style(".page-description");
            const kpiValue = style(".kpi-value");
            const main = pick(".main");
            const mainStyle = main ? getComputedStyle(main) : null;
            const mainContent = pick(".main-content");
            const mainContentStyle = mainContent
              ? getComputedStyle(mainContent)
              : null;
            const workspace = pick(".workspace");
            const topbarInner = pick(".topbar-inner");
            const topbarInnerStyle = topbarInner
              ? getComputedStyle(topbarInner)
              : null;
            const result = {
              lang: root.lang,
              scale: parseFloat(
                rootStyle.getPropertyValue("--ui-scale").trim()
              ),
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
              kpiValue: kpiValue ? {
                fontSize: kpiValue.fontSize,
                minHeight: kpiValue.minHeight,
                lineHeight: kpiValue.lineHeight,
              } : null,
              kpiNote: style(".kpi-note")?.fontSize ?? null,
              topbar: rect(pick(".topbar")),
              topbarInner: rect(topbarInner),
              topbarPaddingLeft: topbarInnerStyle?.paddingLeft ?? null,
              topbarPaddingRight: topbarInnerStyle?.paddingRight ?? null,
              main: rect(main),
              mainContent: rect(mainContent),
              workspace: rect(workspace),
              mainOverflowY: mainStyle?.overflowY ?? null,
              mainContentPaddingLeft: mainContentStyle?.paddingLeft ?? null,
              mainContentPaddingRight: mainContentStyle?.paddingRight ?? null,
              mainContentPaddingTop: mainContentStyle?.paddingTop ?? null,
              sidebar: rect(pick(".sidebar")),
              stripDataCount: strip?.dataset.count ?? null,
              stripLayout: strip?.dataset.layout ?? null,
              kpiMinHeight: style(".kpi")?.minHeight ?? null,
              kpiBoxes: kpis.map((element) => ({
                top: element.offsetTop,
                left: element.offsetLeft,
                width: element.offsetWidth,
                height: element.offsetHeight,
              })),
            };
            btnProbe?.remove();
            return result;
            """
        )
        scale = density.get("scale") or 0.0
        kpi_boxes = density["kpiBoxes"]
        density_ok = (
            density["lang"].startswith("zh")
            and abs(scale - 0.9) <= 0.002
            and close_px(density["bodyFontSize"], 17 * scale, 0.05)
            and density["btn"] is not None
            and close_px(density["btn"]["fontSize"], 16 * scale, 0.05)
            and abs(density["btn"]["height"] - 40 * scale) <= 0.5
            and density["btnSmall"] is not None
            and close_px(density["btnSmall"]["fontSize"], 14 * scale, 0.05)
            and abs(density["btnSmall"]["height"] - 34 * scale) <= 0.5
            and density["nav"] is not None
            and close_px(density["nav"]["fontSize"], 16 * scale, 0.05)
            and abs(density["nav"]["height"] - 38 * scale) <= 0.5
            and close_px(density["cardTitle"], 18 * scale, 0.05)
            and close_px(density["pageTitle"], 26 * scale, 0.05)
            and density["eyebrow"] is not None
            and close_px(density["eyebrow"]["fontSize"], 14 * scale, 0.05)
            and density["kpiLabel"] is not None
            and close_px(density["kpiLabel"]["fontSize"], 14 * scale, 0.05)
            and density["kpiValue"] is not None
            and close_px(density["kpiValue"]["fontSize"], 26 * scale, 0.05)
            and density["kpiNote"] is not None
            and close_px(density["kpiNote"], 14 * scale, 0.05)
            and density["topbar"] is not None
            and abs(density["topbar"]["height"] - 57 * scale) <= 0.5
            and density["sidebar"] is not None
            and abs(density["sidebar"]["width"] - 252 * scale) <= 0.5
            and density["main"] is not None
            and density["workspace"] is not None
            and abs(density["main"]["left"] - density["workspace"]["left"]) <= 1
            and abs(density["main"]["right"] - density["workspace"]["right"]) <= 1
            and abs(density["main"]["width"] - density["workspace"]["width"]) <= 1
            and density["mainOverflowY"] == "auto"
            and density["mainContent"] is not None
            and abs(density["mainContent"]["left"] - density["workspace"]["left"]) <= 1
            and abs(density["mainContent"]["right"] - density["workspace"]["right"]) <= 1
            and close_px(density["mainContentPaddingLeft"], 26 * scale, 0.1)
            and close_px(density["mainContentPaddingTop"], 26 * scale, 0.1)
            and close_px(density["kpiMinHeight"], 104 * scale, 0.1)
            and density["stripDataCount"] == "5"
            and density["stripLayout"] == "5"
            and len(kpi_boxes) == 5
            and all(
                box["width"] >= 200 * scale - 1
                and box["height"] >= 104 * scale - 0.5
                for box in kpi_boxes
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
              doc.body?.innerText.includes("运行概览") &&
              doc.querySelectorAll('.kpi-strip[data-count="5"] > .kpi').length === 5;
            """,
            timeout=15,
        )
        marionette.script(
            """
            const frame = document.getElementById("wide-preview");
            const win = frame.contentWindow;
            Object.defineProperty(win, "screen", {
              configurable: true,
              value: { width: 1920, height: 1080, availWidth: 1920, availHeight: 1080 },
            });
            win.dispatchEvent(new Event("resize"));
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("wide-preview");
            const win = frame?.contentWindow;
            const doc = frame?.contentDocument;
            if (!win || !doc) return false;
            const scale = Number.parseFloat(
              win
                .getComputedStyle(doc.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            return Math.abs(scale - 1) <= 0.002;
            """,
            timeout=5,
        )
        wide_state = marionette.script(
            """
            const frame = document.getElementById("wide-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const styleOf = (selector) => {
              const element = doc.querySelector(selector);
              return element ? win.getComputedStyle(element) : null;
            };
            const rectOf = (element) => {
              if (!element) return null;
              const box = element.getBoundingClientRect();
              return {
                left: box.left,
                right: box.right,
                top: box.top,
                width: box.width,
                height: box.height,
              };
            };
            const workspace = doc.querySelector(".workspace");
            const main = doc.querySelector(".main");
            const mainContent = doc.querySelector(".main-content");
            const topbar = doc.querySelector(".topbar");
            const topbarInner = doc.querySelector(".topbar-inner");
            const sidebar = doc.querySelector(".sidebar");
            const strip = doc.querySelector('.kpi-strip[data-count="5"]');
            const realButton = doc.querySelector(".btn:not(.btn-sm)");
            const btnProbe = realButton ? null : doc.createElement("button");
            if (btnProbe) {
              btnProbe.className = "btn";
              btnProbe.textContent = "probe";
              btnProbe.style.cssText =
                "position:absolute;left:-9999px;top:0;visibility:hidden;";
              doc.body.appendChild(btnProbe);
            }
            const button = realButton ?? btnProbe;
            const cells = Array.from(
              doc.querySelectorAll('.kpi-strip[data-count="5"] > .kpi')
            );
            const mainRect = main.getBoundingClientRect();
            const mainContentRect = mainContent.getBoundingClientRect();
            const workspaceRect = workspace.getBoundingClientRect();
            const result = {
              innerWidth: win.innerWidth,
              innerHeight: win.innerHeight,
              scale: parseFloat(
                win.getComputedStyle(doc.documentElement)
                  .getPropertyValue("--ui-scale")
                  .trim()
              ),
              bodyFontSize: win.getComputedStyle(doc.body).fontSize,
              btn: button ? {
                fontSize: win.getComputedStyle(button).fontSize,
                height: button.getBoundingClientRect().height,
              } : null,
              cardTitle: styleOf(".card h2")?.fontSize ?? null,
              pageTitle: styleOf(".page-header h1")?.fontSize ?? null,
              kpiLabel: styleOf(".kpi-label")?.fontSize ?? null,
              kpiValue: styleOf(".kpi-value")?.fontSize ?? null,
              kpiNote: styleOf(".kpi-note")?.fontSize ?? null,
              kpiMinHeight: styleOf(".kpi")?.minHeight ?? null,
              topbar: rectOf(topbar),
              topbarInner: rectOf(topbarInner),
              topbarPaddingLeft: styleOf(".topbar-inner")?.paddingLeft ?? null,
              topbarPaddingRight: styleOf(".topbar-inner")?.paddingRight ?? null,
              sidebar: rectOf(sidebar),
              workspace: rectOf(workspace),
              mainRect: rectOf(main),
              mainContentRect: rectOf(mainContent),
              mainOverflowY: styleOf(".main")?.overflowY ?? null,
              mainContentPaddingLeft: styleOf(".main-content")?.paddingLeft ?? null,
              mainContentPaddingRight: styleOf(".main-content")?.paddingRight ?? null,
              ratio: workspaceRect.width > 0
                ? mainContentRect.width / workspaceRect.width
                : 0,
              overflow: Math.max(
                doc.documentElement.scrollWidth,
                doc.body.scrollWidth
              ) > win.innerWidth + 1,
              stripLayout: strip?.dataset.layout ?? null,
              kpiBoxes: cells.map((cell) => ({
                top: cell.offsetTop,
                left: cell.offsetLeft,
                width: cell.offsetWidth,
                height: cell.offsetHeight,
              })),
            };
            btnProbe?.remove();
            return result;
            """
        )
        wide_boxes = wide_state["kpiBoxes"]
        wide_scale = wide_state.get("scale") or 0.0
        wide_ok = (
            abs(wide_state["innerWidth"] - 1920) <= 1
            and abs(wide_state["innerHeight"] - 1080) <= 1
            and abs(wide_scale - 1) <= 0.002
            and close_px(wide_state["bodyFontSize"], 17, 0.05)
            and wide_state["btn"] is not None
            and close_px(wide_state["btn"]["fontSize"], 16, 0.05)
            and abs(wide_state["btn"]["height"] - 40) <= 0.5
            and close_px(wide_state["cardTitle"], 18, 0.05)
            and close_px(wide_state["pageTitle"], 26, 0.05)
            and close_px(wide_state["kpiLabel"], 14, 0.05)
            and close_px(wide_state["kpiValue"], 26, 0.05)
            and close_px(wide_state["kpiNote"], 14, 0.05)
            and close_px(wide_state["kpiMinHeight"], 104, 0.1)
            and wide_state["topbar"] is not None
            and abs(wide_state["topbar"]["height"] - 57) <= 0.5
            and wide_state["sidebar"] is not None
            and abs(wide_state["sidebar"]["width"] - 252) <= 0.5
            and wide_state["workspace"] is not None
            and wide_state["mainRect"] is not None
            and abs(wide_state["mainRect"]["left"] - wide_state["workspace"]["left"]) <= 1
            and abs(wide_state["mainRect"]["right"] - wide_state["workspace"]["right"]) <= 1
            and wide_state["mainOverflowY"] == "auto"
            and wide_state["mainContentRect"] is not None
            and close_px(wide_state["mainContentRect"]["width"], 1584.6, 1.0)
            and abs(wide_state["ratio"] - 0.95) <= 0.01
            and (
                abs(
                    (wide_state["mainContentRect"]["left"] - wide_state["workspace"]["left"])
                    - (wide_state["workspace"]["right"] - wide_state["mainContentRect"]["right"])
                )
                <= 1.5
            )
            and wide_state["mainContentRect"]["left"] > wide_state["workspace"]["left"] + 1
            and wide_state["mainContentRect"]["right"] < wide_state["workspace"]["right"] - 1
            and not wide_state["overflow"]
            and wide_state["stripLayout"] == "5"
            and len(wide_boxes) == 5
            and all(
                box["width"] >= 200 and box["height"] >= 104
                for box in wide_boxes
            )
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

        def topbar_aligned(layout):
            topbar_inner = layout.get("topbarInner")
            workspace = layout.get("workspace")
            if not topbar_inner or not workspace:
                return False
            return (
                abs(topbar_inner["left"] - workspace["left"]) <= 1
                and abs(topbar_inner["right"] - workspace["right"]) <= 1
                and abs(topbar_inner["width"] - workspace["width"]) <= 1
            )

        topbar_alignment_ok = (
            topbar_aligned(density)
            and close_px(density["topbarPaddingLeft"], 26 * scale, 0.1)
            and close_px(density["topbarPaddingRight"], 26 * scale, 0.1)
            and close_px(density["mainContentPaddingLeft"], 26 * scale, 0.1)
            and close_px(density["mainContentPaddingRight"], 26 * scale, 0.1)
            and topbar_aligned(wide_state)
            and close_px(wide_state["topbarPaddingLeft"], 26 * wide_scale, 0.1)
            and close_px(wide_state["topbarPaddingRight"], 26 * wide_scale, 0.1)
            and close_px(wide_state["mainContentPaddingLeft"], 26 * wide_scale, 0.1)
            and close_px(wide_state["mainContentPaddingRight"], 26 * wide_scale, 0.1)
            and abs(
                (wide_state["mainContentRect"]["left"] - wide_state["workspace"]["left"])
                - (wide_state["workspace"]["right"] - wide_state["mainContentRect"]["right"])
            )
            <= 1.5
        )
        if not topbar_alignment_ok:
            print(
                "topbar alignment debug: "
                + json.dumps(
                    {
                        "density1440": {
                            "topbarInner": density["topbarInner"],
                            "main": density["main"],
                            "mainContent": density["mainContent"],
                            "workspace": density["workspace"],
                            "topbarPaddingLeft": density["topbarPaddingLeft"],
                            "topbarPaddingRight": density["topbarPaddingRight"],
                            "mainContentPaddingLeft": density["mainContentPaddingLeft"],
                            "mainContentPaddingRight": density["mainContentPaddingRight"],
                        },
                        "wide1920": {
                            "topbarInner": wide_state["topbarInner"],
                            "workspace": wide_state["workspace"],
                            "mainRect": wide_state["mainRect"],
                            "mainContentRect": wide_state["mainContentRect"],
                            "topbarPaddingLeft": wide_state[
                                "topbarPaddingLeft"
                            ],
                            "topbarPaddingRight": wide_state[
                                "topbarPaddingRight"
                            ],
                            "mainContentPaddingLeft": wide_state[
                                "mainContentPaddingLeft"
                            ],
                            "mainContentPaddingRight": wide_state[
                                "mainContentPaddingRight"
                            ],
                        },
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("topbar-alignment", topbar_alignment_ok))
        marionette.script(
            'document.getElementById("wide-preview")?.remove();'
        )

        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        checks.append(
            (
                "settings-diagnostics-surface",
                marionette.script(
                    """
                    const text = document.body.innerText;
                    const titles = Array.from(
                      document.querySelectorAll(".settings-group-heading h2")
                    ).map((heading) => heading.textContent.trim());
                    return document.querySelectorAll(".settings-group").length === 5 &&
                      document.querySelectorAll(".settings-group-danger").length === 1 &&
                      JSON.stringify(titles) ===
                        JSON.stringify(["外观", "Core 与网络", "同步与更新", "诊断", "危险区"]) &&
                      text.includes("核心生命周期") &&
                      text.includes("路径") &&
                      text.includes("Helper") &&
                      text.includes("诊断");
                    """
                )
                is True,
            )
        )
        tun_auth_kv = marionette.wait_script(
            """
            const row = Array.from(
              document.querySelectorAll(".kv > div")
            ).find(
              (candidate) =>
                candidate.querySelector("dt")?.textContent.trim() ===
                "CAP_NET_ADMIN"
            );
            if (!row) return false;
            const label = row.querySelector("dt");
            const value = row.querySelector("dd");
            if (!label || !value) return false;
            const range = document.createRange();
            range.selectNodeContents(label);
            const labelRect = range.getBoundingClientRect();
            const valueRect = value.getBoundingClientRect();
            const rowRect = row.getBoundingClientRect();
            const labelStyle = getComputedStyle(label);
            return {
              label: label.textContent.trim(),
              value: value.textContent.trim(),
              overlapX: labelRect.right > valueRect.left + 0.5,
              labelOverflow: label.scrollWidth > label.clientWidth + 1,
              labelWithinRow: labelRect.right <= rowRect.right + 1,
              overflowWrap: labelStyle.overflowWrap,
              visible: row.getClientRects().length > 0,
            };
            """,
            timeout=15,
        )
        tun_auth_ok = (
            tun_auth_kv is not False
            and tun_auth_kv["label"] == "CAP_NET_ADMIN"
            and tun_auth_kv["value"] in ("yes", "no")
            and tun_auth_kv["overlapX"] is False
            and tun_auth_kv["labelOverflow"] is False
            and tun_auth_kv["labelWithinRow"] is True
            and tun_auth_kv["overflowWrap"] == "anywhere"
            and tun_auth_kv["visible"] is True
        )
        if not tun_auth_ok:
            print(
                "tun authorization debug: "
                + json.dumps(tun_auth_kv, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("tun-authorization-kv", tun_auth_ok))
        marionette.click_text("启动", exact=True)
        marionette.wait_button_enabled("重载配置")
        marionette.wait_text("内核已启动")
        marionette.wait_text("running")
        marionette.click_text("重载配置", exact=True)
        marionette.wait_text("内核已重载")
        marionette.wait_button_enabled("停止")
        marionette.click_text("停止", exact=True)
        marionette.wait_text("内核已停止")
        marionette.wait_text("stopped")
        marionette.wait_button_enabled("启动")
        checks.append(("core-lifecycle", True))

        marionette.click_text("运行")
        marionette.wait_text("离线预览")
        offline_disabled = marionette.wait_script(
            """
            return document.querySelectorAll(
              ".proxy-node-main:disabled, .proxy-node-test:disabled, " +
              ".btn:disabled, .segmented-item:disabled"
            ).length > 0;
            """,
            timeout=10,
        )
        checks.append(("runtime-offline-preview", offline_disabled is True))
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        marionette.script(
            """
            const button = document.querySelector(
              '.settings-group [data-setting="contrast"] [data-value="high"]'
            );
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return document.documentElement.getAttribute("data-contrast") === "high";
            """,
            timeout=5,
        )
        marionette.click_text("运行")
        marionette.wait_text("离线预览")
        marionette.wait_script(
            """
            return document.querySelectorAll(
              ".btn:disabled, .icon-btn:disabled, .segmented-item:disabled, " +
              ".input:disabled, .select-trigger:disabled"
            ).length > 0;
            """,
            timeout=10,
        )
        contrast_disabled = marionette.script(
            """
            const root = document.documentElement;
            const readTokens = () => {
              const style = getComputedStyle(root);
              return {
                textMuted: style.getPropertyValue("--text-muted").trim(),
                textFaint: style.getPropertyValue("--text-faint").trim(),
                textDisabled: style.getPropertyValue("--text-disabled").trim(),
                focusOutline: style
                  .getPropertyValue("--focus-outline")
                  .trim(),
                focusRing: style.getPropertyValue("--focus-ring").trim(),
              };
            };
            const originalTheme = root.getAttribute("data-theme");
            root.setAttribute("data-theme", "light");
            const lightTokens = readTokens();
            root.setAttribute("data-theme", "dark");
            const darkTokens = readTokens();
            if (originalTheme === null) root.removeAttribute("data-theme");
            else root.setAttribute("data-theme", originalTheme);
            const disabled = Array.from(
              document.querySelectorAll(
                ".btn:disabled, .btn[aria-disabled='true'], .icon-btn:disabled, " +
                ".segmented-item:disabled, " +
                ".input:disabled, .select-trigger:disabled"
              )
            ).filter((element) => element.getClientRects().length > 0);
            return {
              contrast: root.getAttribute("data-contrast"),
              lightTokens,
              darkTokens,
              count: disabled.length,
              details: disabled.map((element) => {
                const style = getComputedStyle(element);
                const parent = element.parentElement;
                return {
                  className: String(element.className),
                  segmented: element.classList.contains("segmented-item"),
                  opacity: style.opacity,
                  color: style.color,
                  background: style.backgroundColor,
                  parentBackground: parent
                    ? getComputedStyle(parent).backgroundColor
                    : "",
                };
              }),
            };
            """
        )
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        marionette.script(
            """
            const button = document.querySelector(
              '.settings-group [data-setting="contrast"] [data-value="system"]'
            );
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return document.documentElement.getAttribute("data-contrast") === null;
            """,
            timeout=5,
        )
        contrast_off = marionette.script(
            'return document.documentElement.getAttribute("data-contrast");'
        )
        light_tokens = contrast_disabled["lightTokens"]
        dark_tokens = contrast_disabled["darkTokens"]
        high_contrast_ok = (
            contrast_disabled["contrast"] == "high"
            and contrast_disabled["count"] > 0
            and any(item["segmented"] for item in contrast_disabled["details"])
            and light_tokens["textMuted"] == "#44444c"
            and light_tokens["textFaint"] == "#4f4f58"
            and light_tokens["textDisabled"] == "#44444c"
            and "3px" in light_tokens["focusOutline"]
            and "3px" in light_tokens["focusRing"]
            and "6px" in light_tokens["focusRing"]
            and dark_tokens["textMuted"] == "#c2c2ca"
            and dark_tokens["textFaint"] == "#b4b4bd"
            and dark_tokens["textDisabled"] == "#c2c2ca"
            and all(
                item["opacity"] == "1"
                and item["color"] != "rgba(0, 0, 0, 0)"
                and (
                    item["background"] != "rgba(0, 0, 0, 0)"
                    or (
                        item["segmented"]
                        and item["parentBackground"] != "rgba(0, 0, 0, 0)"
                    )
                )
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
        config["core"]["auto_start"] = True
        config["core"]["auto_close_connection"] = False
        config["network"]["external_controller"] = True
        json_api(config_url, token, "PUT", config)

        json_api(
            f"http://127.0.0.1:{args.port}/api/v1/profiles/{core_profile['id']}/select",
            token,
            "POST",
            {},
        )
        offline_config = json_api(config_url, token)
        offline_config["core"]["api_port"] = 65535
        offline_config["system_proxy"]["enabled"] = False
        offline_config["tun"]["enabled"] = False
        json_api(config_url, token, "PUT", offline_config)
        marionette.click_text("运行")
        marionette.wait_text("离线预览", timeout=15)
        marionette.wait_text(
            "测速、切换模式或节点时会自动启动核心",
            timeout=15,
        )
        auto_start_offline = marionette.script(
            """
            const mode = document.querySelector('.segmented[aria-label="运行模式"]');
            const modeButtons = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            const groupTest = Array.from(document.querySelectorAll("button"))
              .find((button) => button.textContent.trim() === "整组测速");
            const nodeTests = Array.from(
              document.querySelectorAll(".proxy-node-test")
            );
            const nodeRows = Array.from(
              document.querySelectorAll(".proxy-node-main")
            ).filter((element) => element.tagName === "BUTTON");
            return {
              banner: document.body.innerText.includes(
                "测速、切换模式或节点时会自动启动核心"
              ),
              modeCount: modeButtons.length,
              modeEnabled:
                modeButtons.length === 3 &&
                modeButtons.every((button) => !button.disabled),
              groupTestEnabled:
                Boolean(groupTest) && !groupTest.disabled,
              nodeTestsEnabled:
                nodeTests.length > 0 &&
                nodeTests.every((button) => !button.disabled),
              nodeRowsEnabled:
                nodeRows.length > 0 &&
                nodeRows.every((button) => !button.disabled),
            };
            """
        )
        auto_start_ok = (
            auto_start_offline["banner"] is True
            and auto_start_offline["modeEnabled"] is True
            and auto_start_offline["groupTestEnabled"] is True
            and auto_start_offline["nodeTestsEnabled"] is True
            and auto_start_offline["nodeRowsEnabled"] is True
        )
        if not auto_start_ok:
            print(
                "auto start debug: "
                + json.dumps(auto_start_offline, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("runtime-auto-start-without-proxy-tun", auto_start_ok))
        json_api(
            f"http://127.0.0.1:{args.port}/api/v1/profiles/{core_profile['id']}/select",
            token,
            "POST",
            {},
        )
        json_api(config_url, token, "PUT", config)

        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("运行概览")
        marionette.wait_text("控制器就绪", timeout=15)
        marionette.wait_text("node-a", timeout=15)
        home_proxy_ready = marionette.script(
            """
            return Boolean(document.querySelector('.segmented[aria-label="代理模式"]')) &&
              Boolean(document.getElementById("home-proxy-group")) &&
              Boolean(document.getElementById("home-proxy-node")) &&
              document.getElementById("home-proxy-node")?.textContent.includes("node-a") &&
              !document.querySelector(".home-proxy-card .proxy-node-list");
            """
        )
        home_rule_summary = marionette.wait_script(
            """
            const card = document.querySelector(".home-current-node");
            return Boolean(card) &&
              card.getAttribute("data-source") === "connection" &&
              card.querySelector(".home-current-node-name")
                ?.textContent.trim() === "node-a" &&
              card.textContent.includes("活动连接") &&
              card.textContent.includes("1 条连接");
            """,
            timeout=5,
        )
        home_mode_direct = marionette.click_segmented("direct", "代理模式")
        marionette.wait_text("代理模式：direct")
        home_direct_summary = marionette.wait_script(
            """
            const card = document.querySelector(".home-current-node");
            return Boolean(card) &&
              card.getAttribute("data-source") === "direct" &&
              card.getAttribute("data-kind") === "direct" &&
              card.querySelector(".home-current-node-name")
                ?.textContent.trim() === "DIRECT";
            """,
            timeout=5,
        )
        home_mode_clicked = marionette.click_segmented("global", "代理模式")
        marionette.wait_text("代理模式：global")
        marionette.wait_script(
            """
            const trigger = document.getElementById("home-proxy-node");
            const current = document.querySelector(".home-current-node");
            return Boolean(trigger) &&
              trigger.textContent.includes("node-a") &&
              current?.getAttribute("data-source") === "global" &&
              current.querySelector(".home-current-node-name")
                ?.textContent.trim() === "node-a";
            """,
            timeout=5,
        )
        home_node_clicked = marionette.wait_script(
            """
            const trigger = document.getElementById("home-proxy-node");
            if (!trigger || trigger.disabled) return false;
            trigger.click();
            return true;
            """,
            timeout=5,
        )
        home_node_selected = marionette.wait_script(
            """
            const option = Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).find((candidate) => candidate.textContent.includes("node-b"));
            if (!option) return false;
            option.click();
            return true;
            """,
            timeout=5,
        )
        marionette.wait_text("Proxy → node-b")
        marionette.wait_script(
            """
            const trigger = document.getElementById("home-proxy-node");
            const current = document.querySelector(".home-current-node");
            return Boolean(trigger) &&
              trigger.textContent.includes("node-b") &&
              current?.querySelector(".home-current-node-name")
                ?.textContent.trim() === "node-b";
            """,
            timeout=5,
        )
        home_global_summary = marionette.wait_script(
            """
            const card = document.querySelector(".home-current-node");
            return Boolean(card) &&
              card.getAttribute("data-source") === "global" &&
              card.querySelector(".home-current-node-name")
                ?.textContent.trim() === "node-b" &&
              card.querySelector(".home-current-node-chain")
                ?.textContent.trim() === "GLOBAL → Proxy → node-b";
            """,
            timeout=5,
        )
        home_live = marionette.script(
            """
            const card = document.querySelector(".home-traffic-card");
            return Boolean(card) &&
              card.innerText.includes("实时") &&
              Boolean(card.querySelector(".traffic-chart"));
            """
        )
        checks.append(
            (
                "overview-proxy-switching",
                home_proxy_ready is True
                and home_rule_summary is True
                and home_mode_direct is True
                and home_direct_summary is True
                and home_mode_clicked is True
                and home_node_clicked is True
                and home_node_selected is True
                and home_global_summary is True
                and controller.mode == "global"
                and controller.selection == "node-b"
                and home_live is True,
            )
        )
        home_connections = controller.connections
        controller.connections = [
            home_connections[0],
            {
                **home_connections[0],
                "id": "conn-2",
                "chains": ["node-b"],
                "metadata": {
                    **home_connections[0]["metadata"],
                    "host": "example.net",
                },
            },
        ]
        home_rule_clicked = marionette.click_segmented("rule", "代理模式")
        marionette.wait_text("代理模式：rule")
        home_multiple_summary = marionette.wait_script(
            """
            const card = document.querySelector(".home-current-node");
            return Boolean(card) &&
              card.getAttribute("data-source") === "connection" &&
              card.getAttribute("data-kind") === "multiple" &&
              card.querySelector(".home-current-node-name")
                ?.textContent.trim() === "多个出口" &&
              card.textContent.includes("2 个出口") &&
              card.textContent.includes("2 条连接") &&
              card.textContent.includes("node-a") &&
              card.textContent.includes("node-b");
            """,
            timeout=10,
        )
        controller.connections = home_connections
        home_global_restore = marionette.click_segmented("global", "代理模式")
        marionette.wait_text("代理模式：global")
        checks.append(
            (
                "overview-current-node-multiple",
                home_rule_clicked is True
                and home_multiple_summary is True
                and home_global_restore is True,
            )
        )

        controller.connections = []
        home_rule_fallback_clicked = marionette.click_segmented("rule", "代理模式")
        marionette.wait_text("代理模式：rule")
        home_rule_fallback_summary = marionette.wait_script(
            """
            const card = document.querySelector(".home-current-node");
            return Boolean(card) &&
              card.getAttribute("data-source") === "group" &&
              card.getAttribute("data-kind") === "node" &&
              card.querySelector(".home-current-node-name")
                ?.textContent.trim() === "node-b" &&
              card.textContent.includes("选中组") &&
              card.textContent.includes("Match 规则") &&
              card.textContent.includes("DIRECT");
            """,
            timeout=10,
        )
        controller.connections = home_connections
        home_global_restore_after_rule = marionette.click_segmented("global", "代理模式")
        marionette.wait_text("代理模式：global")
        checks.append(
            (
                "overview-rule-fallback-node",
                home_rule_fallback_clicked is True
                and home_rule_fallback_summary is True
                and home_global_restore_after_rule is True,
            )
        )

        ip_info_ready = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            return Boolean(card) &&
              card.querySelector(".ip-info-country-code")
                ?.getAttribute("data-country-code") === "JP" &&
              card.innerText.includes("Japan") &&
              card.innerText.includes("AS2516") &&
              card.innerText.includes("KDDI Corporation") &&
              card.innerText.includes("Asia/Tokyo") &&
              card.querySelector(".ip-info-ip")?.getAttribute("data-visible") === "false";
            """,
            timeout=10,
        )
        ip_info_masked = marionette.script(
            """
            const card = document.querySelector(".home-ip-card");
            return {
              ip: card?.querySelector(".ip-info-ip")?.textContent.trim(),
              visible: card?.querySelector(".ip-info-ip")?.getAttribute("data-visible"),
              countdown: card?.querySelector(".ip-info-countdown")?.getAttribute("data-auto-refresh"),
            };
            """
        )
        marionette.script(
            'document.querySelector(".ip-info-toggle-ip")?.click();'
        )
        ip_info_revealed = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            const ip = card?.querySelector(".ip-info-ip");
            return Boolean(ip) &&
              ip.getAttribute("data-visible") === "true" &&
              ip.textContent.trim() === "203.0.113.42";
            """,
            timeout=5,
        )
        marionette.script(
            'document.querySelector(".ip-info-toggle-ip")?.click();'
        )
        ip_info_hidden_again = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            return card?.querySelector(".ip-info-ip")?.getAttribute("data-visible") === "false";
            """,
            timeout=5,
        )
        marionette.script(
            'document.querySelector(".ip-info-foot input[role=\\"switch\\"]")?.click();'
        )
        ip_info_auto_off = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            return card?.querySelector(".ip-info-countdown")
              ?.getAttribute("data-auto-refresh") === "off";
            """,
            timeout=5,
        )
        marionette.script(
            'document.querySelector(".ip-info-foot input[role=\\"switch\\"]")?.click();'
        )
        ip_info_auto_on = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            return card?.querySelector(".ip-info-countdown")
              ?.getAttribute("data-auto-refresh") === "on";
            """,
            timeout=5,
        )
        ip_requests_before = ip_info_fixture.requests
        marionette.script(
            'document.querySelector(".ip-info-refresh")?.click();'
        )
        ip_refresh_deadline = time.monotonic() + 10
        while (
            time.monotonic() < ip_refresh_deadline
            and ip_info_fixture.requests <= ip_requests_before
        ):
            time.sleep(0.1)
        ip_info_refreshed = marionette.wait_script(
            """
            const card = document.querySelector(".home-ip-card");
            return Boolean(card) &&
              !card.querySelector(".ip-info-refresh")?.disabled;
            """,
            timeout=10,
        )
        checks.append(
            (
                "overview-ip-info",
                ip_info_ready is True
                and ip_info_masked is not None
                and ip_info_masked["visible"] == "false"
                and ip_info_masked["ip"] != "203.0.113.42"
                and ip_info_masked["countdown"] == "on"
                and ip_info_revealed is True
                and ip_info_hidden_again is True
                and ip_info_auto_off is True
                and ip_info_auto_on is True
                and ip_info_refreshed is True
                and ip_info_fixture.requests > ip_requests_before
                and ip_info_fixture.requests >= 2,
            )
        )
        if not checks[-1][1]:
            print(
                "ip info debug: "
                + json.dumps(
                    {
                        "ready": ip_info_ready,
                        "masked": ip_info_masked,
                        "revealed": ip_info_revealed,
                        "hiddenAgain": ip_info_hidden_again,
                        "autoOff": ip_info_auto_off,
                        "autoOn": ip_info_auto_on,
                        "refreshed": ip_info_refreshed,
                        "requests": ip_info_fixture.requests,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )

        controller.extra_groups = True
        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("运行概览")
        marionette.wait_script(
            """
            return Boolean(document.getElementById("home-proxy-group")) &&
              Boolean(document.getElementById("home-proxy-node"));
            """,
            timeout=15,
        )
        marionette.script(
            'document.getElementById("home-proxy-group")?.click();'
        )
        marionette.wait_script(
            """
            return Boolean(document.querySelector(".select-popup")) &&
              Boolean(document.querySelector(".select-search-input"));
            """,
            timeout=5,
        )
        marionette.wait_script(
            """
            return document.activeElement ===
              document.querySelector(".select-search-input");
            """,
            timeout=5,
        )
        marionette.wait_animations(".select-popup")
        select_search_state = marionette.script(
            """
            const popup = document.querySelector(".select-popup");
            const search = document.querySelector(".select-search-input");
            if (!popup || !search) return null;
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            const popupRect = popup.getBoundingClientRect();
            const searchBox = popup.querySelector(".select-search");
            const listbox = popup.querySelector(
              '.select-options[role="listbox"]'
            );
            const options = Array.from(popup.querySelectorAll(".select-option"));
            const searchRect = searchBox?.getBoundingClientRect();
            const listboxRect = listbox?.getBoundingClientRect();
            const listboxStyle = listbox
              ? getComputedStyle(listbox)
              : null;
            return {
              scale,
              focused: document.activeElement === search,
              inputType: search.getAttribute("type"),
              popupWidth: popupRect.width,
              popupHeight: popupRect.height,
              popupOverflowY: getComputedStyle(popup).overflowY,
              listOverflowY: listboxStyle?.overflowY ?? null,
              listScrollHeight: listbox?.scrollHeight ?? null,
              listClientHeight: listbox?.clientHeight ?? null,
              searchBeforeList:
                Boolean(searchRect && listboxRect) &&
                searchRect.bottom <= listboxRect.top + 0.5,
              optionCount: options.length,
              minOptionHeight: Math.min(
                ...options.map((option) => option.getBoundingClientRect().height)
              ),
              listboxInsidePopup: Boolean(listbox),
            };
            """
        )
        marionette.set_value(".select-search-input", "Group-09")
        select_search_filtered = marionette.wait_script(
            """
            const options = Array.from(
              document.querySelectorAll(".select-options .select-option")
            );
            return options.length === 1 &&
              options[0].textContent.includes("Group-09");
            """,
            timeout=5,
        )
        marionette.script(
            """
            const input = document.querySelector(".select-search-input");
            if (!input) return false;
            input.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Enter",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        select_search_selected = marionette.wait_script(
            """
            const trigger = document.getElementById("home-proxy-group");
            return !document.querySelector(".select-popup") &&
              Boolean(trigger) &&
              trigger.textContent.includes("Group-09");
            """,
            timeout=5,
        )
        marionette.script(
            'document.getElementById("home-proxy-group")?.click();'
        )
        marionette.wait_script(
            'return Boolean(document.querySelector(".select-search-input"));',
            timeout=5,
        )
        select_search_reset = marionette.script(
            """
            const search = document.querySelector(".select-search-input");
            if (!search) return null;
            return {
              value: search.value,
              optionCount: document.querySelectorAll(
                ".select-options .select-option"
              ).length,
            };
            """
        )
        marionette.script(
            """
            const search = document.querySelector(".select-search-input");
            (search || document.activeElement || document).dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        select_search_closed = marionette.wait_script(
            """
            const trigger = document.getElementById("home-proxy-group");
            return !document.querySelector(".select-popup") &&
              Boolean(trigger) &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        checks.append(
            (
                "select-search",
                select_search_state is not None
                and select_search_state["focused"] is True
                and select_search_state["inputType"] == "search"
                and select_search_state["popupWidth"]
                <= 360 * select_search_state["scale"] + 1
                and select_search_state["popupHeight"]
                <= 320 * select_search_state["scale"] + 1
                and select_search_state["popupOverflowY"] == "hidden"
                and select_search_state["listOverflowY"] in ("auto", "scroll")
                and select_search_state["listScrollHeight"]
                > select_search_state["listClientHeight"] + 1
                and select_search_state["searchBeforeList"] is True
                and select_search_state["optionCount"] == 9
                and select_search_state["minOptionHeight"]
                >= 38 * select_search_state["scale"] - 0.5
                and select_search_state["listboxInsidePopup"] is True
                and select_search_filtered is True
                and select_search_selected is True
                and select_search_reset is not None
                and select_search_reset["value"] == ""
                and select_search_reset["optionCount"] == 9
                and select_search_closed is True,
            )
        )
        if not checks[-1][1]:
            print(
                "select search debug: "
                + json.dumps(
                    {
                        "state": select_search_state,
                        "filtered": select_search_filtered,
                        "selected": select_search_selected,
                        "reset": select_search_reset,
                        "closed": select_search_closed,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        controller.extra_groups = False
        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("运行概览")
        marionette.wait_script(
            """
            return Boolean(document.getElementById("home-proxy-group")) &&
              Boolean(document.getElementById("home-proxy-node"));
            """,
            timeout=15,
        )

        marionette.click_text("运行")
        marionette.wait_text("运行时工作台")
        marionette.wait_text("控制器 就绪")
        marionette.wait_text("Proxy")
        marionette.wait_text("node-a")
        marionette.wait_text("node-b")
        marionette.wait_text("dead")
        proxy_group_state = marionette.script(
            """
            const toggle = document.querySelector(".proxy-group-toggle");
            const rows = Array.from(document.querySelectorAll(".proxy-node-row"));
            const row = rows[0];
            const regularName = document.querySelector(
              ".proxy-node-row:not(.is-current) .proxy-node-name"
            );
            const regularType = document.querySelector(
              ".proxy-node-row:not(.is-current) .proxy-node-type"
            );
            const currentLabel = document.querySelector(
              ".proxy-node-row.is-current .proxy-node-current"
            );
            const list = document.querySelector(
              ".proxy-groups .proxy-node-list"
            );
            const head = document.querySelector(".proxy-group-head");
            const copy = row?.querySelector(".proxy-node-copy");
            const reload = Array.from(
              document.querySelectorAll(".page-header .btn-secondary")
            ).find((button) => button.textContent.trim() === "重新加载运行时");
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            return {
              scale,
              toggleExpanded: toggle?.getAttribute("aria-expanded"),
              rowCount: rows.length,
              rowHeight: row ? row.getBoundingClientRect().height : null,
              nameFontSize: regularName
                ? getComputedStyle(regularName).fontSize
                : null,
              nameFontWeight: regularName
                ? parseFloat(getComputedStyle(regularName).fontWeight)
                : null,
              typeFontSize: regularType
                ? getComputedStyle(regularType).fontSize
                : null,
              currentFontSize: currentLabel
                ? getComputedStyle(currentLabel).fontSize
                : null,
              columns: list
                ? getComputedStyle(list)
                    .gridTemplateColumns.trim()
                    .split(/\\s+/)
                    .filter(Boolean).length
                : null,
              gap: list ? getComputedStyle(list).gap : null,
              contentVisibility: row
                ? getComputedStyle(row).contentVisibility
                : null,
              containIntrinsicSize: row
                ? getComputedStyle(row).containIntrinsicSize
                : null,
              copyDirection: copy ? getComputedStyle(copy).flexDirection : null,
              headPosition: head ? getComputedStyle(head).position : null,
              headTop: head ? getComputedStyle(head).top : null,
              headBackground: head
                ? getComputedStyle(head).backgroundColor
                : null,
              hasReloadButton:
                Boolean(reload) &&
                reload.getClientRects().length > 0 &&
                reload.classList.contains("btn-secondary"),
              panelVisible: Boolean(document.querySelector(".proxy-group-body")),
              noTruncatedMore: !/\\+\\d+\\s*more/i.test(document.body.innerText),
              hasSearch: Boolean(
                document.querySelector('input[aria-label="搜索代理组或节点"]')
              ),
              tabCount: document.querySelectorAll(
                '.segmented[aria-label="运行视图"] .segmented-item'
              ).length,
              modeCount: document.querySelectorAll(
                '.segmented[aria-label="运行模式"] .segmented-item'
              ).length,
            };
            """
        )
        collapse_clicked = marionette.script(
            """
            const toggle = document.querySelector(".proxy-group-toggle");
            if (!toggle || toggle.disabled) return false;
            toggle.click();
            return true;
            """
        )
        collapsed = marionette.wait_script(
            """
            return document.querySelector(".proxy-group-toggle")
                ?.getAttribute("aria-expanded") === "false" &&
              !document.querySelector(".proxy-group-body") &&
              document.querySelectorAll(".proxy-node-row").length === 0;
            """,
            timeout=5,
        )
        marionette.script(
            'document.querySelector(".proxy-group-toggle").click();'
        )
        expanded = marionette.wait_script(
            """
            return document.querySelector(".proxy-group-toggle")
                ?.getAttribute("aria-expanded") === "true" &&
              document.querySelectorAll(".proxy-node-row").length === 3;
            """,
            timeout=5,
        )
        sticky_state = marionette.script(
            """
            const main = document.querySelector(".main");
            const group = document.querySelector(".proxy-group");
            const head = group?.querySelector(".proxy-group-head");
            if (!main || !group || !head) return null;
            const style = getComputedStyle(head);
            const scrollBefore = main.scrollTop;
            const filler = document.createElement("div");
            filler.style.height = "1200px";
            filler.style.flex = "none";
            group.appendChild(filler);
            const mainTop = main.getBoundingClientRect().top;
            const groupTop = group.getBoundingClientRect().top;
            main.scrollTop = scrollBefore + (groupTop - mainTop) + 60;
            const result = {
              position: style.position,
              top: style.top,
              background: style.backgroundColor,
              scrollTop: main.scrollTop,
              headTop:
                head.getBoundingClientRect().top -
                main.getBoundingClientRect().top,
            };
            filler.remove();
            main.scrollTop = scrollBefore;
            return result;
            """
        )
        checks.append(
            (
                "runtime-proxy-groups",
                proxy_group_state["toggleExpanded"] == "true"
                and proxy_group_state["rowCount"] == 3
                and proxy_group_state["scale"] is not None
                and proxy_group_state["rowHeight"] is not None
                and proxy_group_state["rowHeight"]
                >= 48 * proxy_group_state["scale"] - 0.5
                and proxy_group_state["rowHeight"]
                <= 48 * proxy_group_state["scale"] + 1.5
                and proxy_group_state["columns"] == 2
                and proxy_group_state["gap"] in ("1px", "1px 1px")
                and proxy_group_state["contentVisibility"] == "auto"
                and proxy_group_state["containIntrinsicSize"]
                not in (None, "none")
                and proxy_group_state["copyDirection"] == "row"
                and proxy_group_state["headPosition"] == "sticky"
                and proxy_group_state["headTop"] == "0px"
                and proxy_group_state["headBackground"] not in
                (None, "transparent", "rgba(0, 0, 0, 0)")
                and close_px(
                    proxy_group_state["nameFontSize"],
                    16 * proxy_group_state["scale"],
                    0.05,
                )
                and proxy_group_state["nameFontWeight"] is not None
                and abs(proxy_group_state["nameFontWeight"] - 500) <= 0.5
                and close_px(
                    proxy_group_state["typeFontSize"],
                    14 * proxy_group_state["scale"],
                    0.05,
                )
                and close_px(
                    proxy_group_state["currentFontSize"],
                    14 * proxy_group_state["scale"],
                    0.05,
                )
                and proxy_group_state["hasReloadButton"] is True
                and proxy_group_state["panelVisible"] is True
                and proxy_group_state["noTruncatedMore"] is True
                and proxy_group_state["hasSearch"] is True
                and proxy_group_state["tabCount"] == 3
                and proxy_group_state["modeCount"] == 3
                and collapse_clicked is True
                and collapsed is True
                and expanded is True
                and sticky_state is not None
                and sticky_state["position"] == "sticky"
                and sticky_state["top"] == "0px"
                and sticky_state["background"] not in
                (None, "transparent", "rgba(0, 0, 0, 0)")
                and sticky_state["scrollTop"] > 0
                and abs(sticky_state["headTop"]) <= 1.5,
            )
        )
        marionette.set_value(
            'input[aria-label="搜索代理组或节点"]', "dead"
        )
        proxy_search_filtered = marionette.wait_script(
            """
            const rows = Array.from(document.querySelectorAll(".proxy-node-row"));
            const toggle = document.querySelector(".proxy-group-toggle");
            return rows.length === 1 &&
              rows[0].textContent.includes("dead") &&
              toggle?.disabled === true;
            """,
            timeout=5,
        )
        marionette.set_value(
            'input[aria-label="搜索代理组或节点"]', "no-such-proxy-smoke"
        )
        marionette.wait_text("没有匹配的代理组或节点")
        proxy_search_cleared = marionette.script(
            """
            const button = Array.from(document.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "清除搜索");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        proxy_search_restored = marionette.wait_script(
            """
            const input = document.querySelector(
              'input[aria-label="搜索代理组或节点"]'
            );
            return Boolean(input) &&
              input.value === "" &&
              document.querySelectorAll(".proxy-node-row").length === 3;
            """,
            timeout=5,
        )
        checks.append(
            (
                "runtime-proxy-search",
                proxy_search_filtered is True
                and proxy_search_cleared is True
                and proxy_search_restored is True,
            )
        )
        marionette.script(
            """
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            if (!trigger || trigger.disabled) return false;
            trigger.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).some((option) => option.textContent.trim() === "Selector");
            """,
            timeout=5,
        )
        marionette.script(
            """
            const option = Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).find((candidate) => candidate.textContent.trim() === "Selector");
            if (!option) return false;
            option.click();
            return true;
            """
        )
        marionette.wait_text("没有匹配的代理组或节点")
        type_filter_cleared = marionette.wait_script(
            """
            const button = Array.from(document.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "清除筛选");
            if (!button) return false;
            button.click();
            return true;
            """,
            timeout=5,
        )
        type_filter_restored = marionette.wait_script(
            """
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            return document.querySelectorAll(".proxy-node-row").length === 3 &&
              !document.body.innerText.includes("没有匹配的代理组或节点") &&
              Boolean(trigger?.textContent.includes("全部类型"));
            """,
            timeout=5,
        )
        marionette.script(
            """
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            if (!trigger || trigger.disabled) return false;
            trigger.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).some((option) => option.textContent.trim() === "Shadowsocks");
            """,
            timeout=5,
        )
        marionette.script(
            """
            const option = Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).find((candidate) => candidate.textContent.trim() === "Shadowsocks");
            if (!option) return false;
            option.click();
            return true;
            """
        )
        type_filter_applied = marionette.wait_script(
            """
            const rows = Array.from(document.querySelectorAll(".proxy-node-row"));
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            const toggle = document.querySelector(".proxy-group-toggle");
            return rows.length === 3 &&
              rows.every(
                (row) =>
                  row.querySelector(".proxy-node-type")?.textContent.trim() ===
                  "Shadowsocks"
              ) &&
              toggle?.disabled === true &&
              Boolean(trigger?.textContent.includes("Shadowsocks"));
            """,
            timeout=5,
        )
        marionette.set_value(
            'input[aria-label="搜索代理组或节点"]', "node"
        )
        type_filter_combined = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            const toggle = document.querySelector(".proxy-group-toggle");
            return JSON.stringify(names) === JSON.stringify(["node-a", "node-b"]) &&
              toggle?.disabled === true;
            """,
            timeout=5,
        )
        marionette.set_value(
            'input[aria-label="搜索代理组或节点"]', ""
        )
        type_filter_still_active = marionette.wait_script(
            """
            const rows = document.querySelectorAll(".proxy-node-row");
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            return rows.length === 3 &&
              Boolean(trigger?.textContent.includes("Shadowsocks"));
            """,
            timeout=5,
        )
        sort_name_clicked = marionette.click_segmented("名称", "排序")
        sort_name_filtered = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            return JSON.stringify(names) ===
              JSON.stringify(["dead", "node-a", "node-b"]);
            """,
            timeout=5,
        )
        marionette.script(
            """
            const trigger = document.querySelector(
              '[role="combobox"][aria-label="节点类型"]'
            );
            if (!trigger || trigger.disabled) return false;
            trigger.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).some((option) => option.textContent.trim() === "全部类型");
            """,
            timeout=5,
        )
        marionette.script(
            """
            const option = Array.from(
              document.querySelectorAll(".select-popup .select-option")
            ).find((candidate) => candidate.textContent.trim() === "全部类型");
            if (!option) return false;
            option.click();
            return true;
            """
        )
        sort_filter_cleared = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            const toggle = document.querySelector(".proxy-group-toggle");
            return JSON.stringify(names) ===
              JSON.stringify(["dead", "node-a", "node-b"]) &&
              toggle?.disabled === false;
            """,
            timeout=5,
        )
        sort_delay_clicked = marionette.click_segmented("延迟", "排序")
        sort_delay_history = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            return JSON.stringify(names) ===
              JSON.stringify(["node-b", "node-a", "dead"]);
            """,
            timeout=5,
        )
        sort_default_clicked = marionette.click_segmented("默认", "排序")
        sort_default_restored = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            return JSON.stringify(names) ===
              JSON.stringify(["node-a", "node-b", "dead"]);
            """,
            timeout=5,
        )
        checks.append(
            (
                "runtime-proxy-type-filter-sort",
                type_filter_cleared is True
                and type_filter_restored is True
                and type_filter_applied is True
                and type_filter_combined is True
                and type_filter_still_active is True
                and sort_name_clicked is True
                and sort_name_filtered is True
                and sort_filter_cleared is True
                and sort_delay_clicked is True
                and sort_delay_history is True
                and sort_default_clicked is True
                and sort_default_restored is True,
            )
        )
        marionette.script(
            """
            const existing = document.getElementById("grid-preview");
            if (existing) existing.remove();
            const frame = document.createElement("iframe");
            frame.id = "grid-preview";
            frame.src = "/";
            frame.style.cssText =
              "position:fixed;left:-12000px;top:0;width:3000px;height:1280px;border:0;";
            document.body.appendChild(frame);
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            if (!doc || !doc.body?.innerText.includes("运行概览")) return false;
            const nav = Array.from(doc.querySelectorAll(".nav-item"))
              .find((element) => element.textContent.includes("运行"));
            if (!nav) return false;
            nav.click();
            return true;
            """,
            timeout=20,
        )
        grid_ultrawide = marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            const list = doc?.querySelector(".proxy-groups .proxy-node-list");
            if (!doc || !win || !list) return false;
            if (!doc.body.innerText.includes("运行时工作台")) return false;
            if (list.querySelectorAll(".proxy-node-row").length === 0) return false;
            return {
              width: win.innerWidth,
              height: win.innerHeight,
              columns: win
                .getComputedStyle(list)
                .gridTemplateColumns.trim()
                .split(/\\s+/)
                .filter(Boolean).length,
            };
            """,
            timeout=20,
        )
        marionette.script(
            """
            document.getElementById("grid-preview").style.width = "1600px";
            return true;
            """
        )
        grid_two = marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            const list = doc?.querySelector(".proxy-groups .proxy-node-list");
            if (!doc || !win || !list || Math.abs(win.innerWidth - 1600) > 1) {
              return false;
            }
            const columns = win
              .getComputedStyle(list)
              .gridTemplateColumns.trim()
              .split(/\\s+/)
              .filter(Boolean).length;
            return columns === 2 ? { width: win.innerWidth, columns } : false;
            """,
            timeout=5,
        )
        marionette.script(
            """
            document.getElementById("grid-preview").style.width = "800px";
            return true;
            """
        )
        grid_one = marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            const list = doc?.querySelector(".proxy-groups .proxy-node-list");
            if (!doc || !win || !list || Math.abs(win.innerWidth - 800) > 1) {
              return false;
            }
            const columns = win
              .getComputedStyle(list)
              .gridTemplateColumns.trim()
              .split(/\\s+/)
              .filter(Boolean).length;
            return columns === 1 ? { width: win.innerWidth, columns } : false;
            """,
            timeout=5,
        )
        marionette.script(
            """
            const frame = document.getElementById("grid-preview");
            frame.style.width = "1600px";
            const doc = frame.contentDocument;
            const nav = Array.from(doc.querySelectorAll(".nav-item"))
              .find((element) => element.textContent.includes("概览"));
            if (!nav) return false;
            nav.click();
            return true;
            """
        )
        home_grid_wide = marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            const grid = doc?.querySelector(".home-grid");
            if (!doc || !win || !grid) return false;
            if (!doc.body.innerText.includes("运行概览")) return false;
            const columns = win
              .getComputedStyle(grid)
              .gridTemplateColumns.trim()
              .split(/\\s+/)
              .filter(Boolean).length;
            if (columns !== 2) return false;
            const nested = Array.from(
              doc.querySelectorAll(".main-content *")
            )
              .filter((element) => {
                const style = win.getComputedStyle(element);
                return (
                  ["auto", "scroll"].includes(style.overflowY) &&
                  element.scrollHeight > element.clientHeight + 1
                );
              })
              .map((element) => String(element.className).slice(0, 80));
            return {
              columns,
              hasInlineNodeList: Boolean(
                doc.querySelector(".home-proxy-card .proxy-node-list")
              ),
              nested,
            };
            """,
            timeout=20,
        )
        marionette.script(
            """
            document.getElementById("grid-preview").style.width = "1000px";
            return true;
            """
        )
        home_grid_one = marionette.wait_script(
            """
            const frame = document.getElementById("grid-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            const grid = doc?.querySelector(".home-grid");
            if (!doc || !win || !grid || Math.abs(win.innerWidth - 1000) > 1) {
              return false;
            }
            const columns = win
              .getComputedStyle(grid)
              .gridTemplateColumns.trim()
              .split(/\\s+/)
              .filter(Boolean).length;
            return columns === 1 ? { columns } : false;
            """,
            timeout=5,
        )
        marionette.script(
            'document.getElementById("grid-preview")?.remove();'
        )
        grid_layout_ok = (
            grid_ultrawide is not False
            and grid_ultrawide["columns"] == 3
            and abs(grid_ultrawide["width"] - 3000) <= 1
            and grid_ultrawide["height"] >= 1200
            and grid_two is not False
            and grid_two["columns"] == 2
            and grid_one is not False
            and grid_one["columns"] == 1
            and home_grid_wide is not False
            and home_grid_wide["columns"] == 2
            and not home_grid_wide["hasInlineNodeList"]
            and home_grid_wide["nested"] == []
            and home_grid_one is not False
            and home_grid_one["columns"] == 1
        )
        if not grid_layout_ok:
            print(
                "node grid debug: "
                + json.dumps(
                    {
                        "ultrawide": grid_ultrawide,
                        "two": grid_two,
                        "one": grid_one,
                        "homeWide": home_grid_wide,
                        "homeOne": home_grid_one,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("node-grid-layout", grid_layout_ok))
        node_a_clicked = marionette.wait_script(
            """
            const button = Array.from(document.querySelectorAll(".proxy-node-main"))
              .find((candidate) => candidate.textContent.includes("node-a"));
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """,
            timeout=5,
        )
        marionette.wait_text("Proxy → node-a")
        node_b_clicked = marionette.wait_script(
            """
            const button = Array.from(document.querySelectorAll(".proxy-node-main"))
              .find((candidate) => candidate.textContent.includes("node-b"));
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """,
            timeout=5,
        )
        marionette.wait_text("Proxy → node-b")
        runtime_mode_initial = marionette.script(
            """
            const group = document.querySelector('.segmented[aria-label="运行模式"]');
            const active = group?.querySelector('.segmented-item[aria-pressed="true"]');
            return active?.textContent.trim() ?? null;
            """
        )
        marionette.click_segmented("rule", "运行模式")
        marionette.wait_text("运行模式：rule")
        marionette.click_segmented("global", "运行模式")
        marionette.wait_text("运行模式：global")
        checks.append(
            (
                "runtime-node-and-mode",
                node_a_clicked is True
                and node_b_clicked is True
                and runtime_mode_initial == "global",
            )
        )
        marionette.wait_script(
            """
            const head = document.querySelector(".proxy-group-head");
            const button = Array.from(head?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "整组测速");
            return Boolean(button) && !button.disabled;
            """,
            timeout=5,
        )
        marionette.click_text("整组测速", exact=True)
        group_delay_pending = marionette.wait_script(
            """
            const head = document.querySelector(".proxy-group-head");
            const groupButton = Array.from(head?.querySelectorAll("button") ?? [])
              .find((button) => button.textContent.trim() === "整组测速");
            const nodeButtons = Array.from(
              document.querySelectorAll(".proxy-node-test")
            );
            return Boolean(head) &&
              head.innerText.includes("测速中…") &&
              groupButton?.getAttribute("aria-busy") === "true" &&
              groupButton?.disabled === true &&
              nodeButtons.length === 3 &&
              nodeButtons.every(
                (button) =>
                  button.disabled &&
                  button.getAttribute("aria-busy") === "true"
              );
            """,
            timeout=5,
        )
        node_switch_during_delay = marionette.wait_script(
            """
            const head = document.querySelector(".proxy-group-head");
            const groupButton = Array.from(head?.querySelectorAll("button") ?? [])
              .find((button) => button.textContent.trim() === "整组测速");
            const row = Array.from(document.querySelectorAll(".proxy-node-row"))
              .find(
                (candidate) =>
                  candidate.querySelector(".proxy-node-name")
                    ?.textContent.trim() === "node-a"
              );
            const button = row?.querySelector(".proxy-node-main");
            const pending = Boolean(head) &&
              head.innerText.includes("测速中…") &&
              groupButton?.disabled === true;
            if (!pending || !button) return false;
            if (button.disabled) {
              return { pending: true, enabled: false, clicked: false };
            }
            button.click();
            return { pending: true, enabled: true, clicked: true };
            """,
            timeout=5,
        )
        if node_switch_during_delay and node_switch_during_delay["clicked"]:
            marionette.wait_text("Proxy → node-a")
            node_switch_kept_delay_pending = marionette.wait_script(
                """
                const head = document.querySelector(".proxy-group-head");
                const row = Array.from(document.querySelectorAll(".proxy-node-row"))
                  .find(
                    (candidate) =>
                      candidate.querySelector(".proxy-node-name")
                        ?.textContent.trim() === "node-a"
                  );
                return Boolean(head) &&
                  head.innerText.includes("测速中…") &&
                  row?.getAttribute("data-current") === "true";
                """,
                timeout=5,
            )
        else:
            node_switch_kept_delay_pending = False
        marionette.wait_text("111 ms")
        group_delay_progress = marionette.wait_script(
            """
            const rows = Array.from(document.querySelectorAll(".proxy-node-row"));
            const nodeA = rows.find((row) => row.textContent.includes("node-a"));
            const head = document.querySelector(".proxy-group-head");
            return Boolean(nodeA) &&
              nodeA.textContent.includes("111 ms") &&
              !nodeA.querySelector(".proxy-node-test")
                ?.hasAttribute("aria-busy") &&
              Boolean(head) &&
              head.innerText.includes("测速中…");
            """,
            timeout=5,
        )
        marionette.wait_text("222 ms")
        marionette.wait_text("166 ms")
        marionette.wait_text("超时")
        group_delay_finished = marionette.wait_script(
            """
            const head = document.querySelector(".proxy-group-head");
            const groupButton = Array.from(head?.querySelectorAll("button") ?? [])
              .find((button) => button.textContent.trim() === "整组测速");
            return Boolean(head) &&
              head.innerText.includes("166 ms") &&
              !head.innerText.includes("测速中…") &&
              groupButton?.getAttribute("aria-busy") !== "true" &&
              groupButton?.disabled === false;
            """,
            timeout=5,
        )
        node_switch_after_delay = marionette.script(
            """
            const head = document.querySelector(".proxy-group-head");
            const row = Array.from(document.querySelectorAll(".proxy-node-row"))
              .find(
                (candidate) =>
                  candidate.querySelector(".proxy-node-name")
                    ?.textContent.trim() === "node-a"
              );
            return Boolean(head) &&
              head.innerText.includes("166 ms") &&
              !head.innerText.includes("测速中…") &&
              row?.getAttribute("data-current") === "true";
            """
        )
        delay_counts = {}
        for item in controller.delay_requests:
            delay_counts[item["name"]] = delay_counts.get(item["name"], 0) + 1
        checks.append(
            (
                "runtime-group-delay",
                group_delay_pending is True
                and group_delay_progress is True
                and group_delay_finished is True
                and delay_counts == {"node-a": 1, "node-b": 1, "dead": 2}
                and all(
                    item["url"] == "http://cp.cloudflare.com/generate_204"
                    and item["timeout"] == "10000"
                    for item in controller.delay_requests
                )
                and controller.group_delay_requests == [],
            )
        )
        checks.append(
            (
                "runtime-switch-during-delay",
                isinstance(node_switch_during_delay, dict)
                and node_switch_during_delay.get("pending") is True
                and node_switch_during_delay.get("enabled") is True
                and node_switch_during_delay.get("clicked") is True
                and node_switch_kept_delay_pending is True
                and node_switch_after_delay is True
                and controller.selection == "node-a",
            )
        )
        if not checks[-1][1]:
            print(
                "switch during delay debug: "
                + json.dumps(
                    {
                        "switch": node_switch_during_delay,
                        "keptPending": node_switch_kept_delay_pending,
                        "afterDelay": node_switch_after_delay,
                        "selection": controller.selection,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        marionette.wait_script(
            """
            const button = Array.from(document.querySelectorAll(".proxy-node-main"))
              .find((candidate) => candidate.textContent.includes("node-b"));
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """,
            timeout=5,
        )
        marionette.wait_text("Proxy → node-b")
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".proxy-node-row"))
              .find(
                (candidate) =>
                  candidate.querySelector(".proxy-node-name")
                    ?.textContent.trim() === "node-b"
              );
            return row?.getAttribute("data-current") === "true";
            """,
            timeout=5,
        )
        sort_delay_latest_clicked = marionette.click_segmented("延迟", "排序")
        sort_delay_latest = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            return JSON.stringify(names) ===
              JSON.stringify(["node-a", "node-b", "dead"]);
            """,
            timeout=5,
        )
        sort_default_after_delay = marionette.click_segmented(
            "默认", "排序"
        )
        sort_default_after_delay_ok = marionette.wait_script(
            """
            const names = Array.from(
              document.querySelectorAll(".proxy-node-row .proxy-node-name")
            ).map((element) => element.textContent.trim());
            return JSON.stringify(names) ===
              JSON.stringify(["node-a", "node-b", "dead"]);
            """,
            timeout=5,
        )
        checks.append(
            (
                "runtime-proxy-delay-sort",
                sort_delay_latest_clicked is True
                and sort_delay_latest is True
                and sort_default_after_delay is True
                and sort_default_after_delay_ok is True,
            )
        )
        node_b_before = sum(
            1 for item in controller.delay_requests if item["name"] == "node-b"
        )
        single_delay_clicked = marionette.script(
            """
            const button = document.querySelector(
              'button[aria-label="测试 node-b 延迟"]'
            );
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """
        )
        single_delay_pending = marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".proxy-node-row"))
              .find((candidate) => candidate.textContent.includes("node-b"));
            const button = row?.querySelector(".proxy-node-test");
            return Boolean(row) &&
              row.textContent.includes("测速中…") &&
              button?.getAttribute("aria-busy") === "true" &&
              button?.disabled === true;
            """,
            timeout=5,
        )
        single_delay_ok = False
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            node_b_requests = [
                item for item in controller.delay_requests if item["name"] == "node-b"
            ]
            if len(node_b_requests) == node_b_before + 1:
                single_delay_ok = all(
                    item["url"] == "http://cp.cloudflare.com/generate_204"
                    and item["timeout"] == "10000"
                    for item in node_b_requests
                )
                break
            time.sleep(0.1)
        marionette.wait_script(
            """
            const button = document.querySelector(
              'button[aria-label="测试 node-b 延迟"]'
            );
            return Boolean(button) && !button.hasAttribute("aria-busy");
            """,
            timeout=10,
        )
        checks.append(
            (
                "runtime-single-delay",
                single_delay_clicked is True
                and single_delay_pending is True
                and single_delay_ok is True,
            )
        )
        provider_collapsed = marionette.script(
            """
            const card = document.querySelector(".runtime-provider-card");
            const text = card?.innerText ?? "";
            return Boolean(card) &&
              text.includes("Provider") &&
              text.includes("Provider 元数据默认折叠") &&
              Boolean(
                Array.from(card.querySelectorAll("button")).find(
                  (candidate) => candidate.textContent.trim() === "展开"
                )
              );
            """
        )
        provider_expanded = marionette.script(
            """
            const card = document.querySelector(".runtime-provider-card");
            const button = Array.from(card?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "展开");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("没有 provider")
        checks.append(
            (
                "runtime-provider-collapsed",
                provider_collapsed is True and provider_expanded is True,
            )
        )

        connections_tab_clicked = marionette.click_segmented("连接", "运行视图")
        marionette.wait_script(
            """
            return Boolean(
              document.querySelector('input[aria-label="搜索连接"]')
            );
            """,
            timeout=10,
        )
        marionette.wait_text("example.org")
        runtime_density = marionette.script(
            """
            const pick = (selector) => document.querySelector(selector);
            const style = (selector) => {
              const element = pick(selector);
              return element ? getComputedStyle(element) : null;
            };
            const input = style('input[aria-label="搜索连接"]');
            const table = style(".data-table");
            const header = style(".data-table th");
            const row = pick(".data-table tbody tr");
            const chineseKpi = Array.from(document.querySelectorAll(".kpi-label"))
              .find((element) => element.textContent.trim() === "连接");
            const chineseKpiStyle = chineseKpi
              ? getComputedStyle(chineseKpi)
              : null;
            return {
              scale: parseFloat(
                getComputedStyle(document.documentElement)
                  .getPropertyValue("--ui-scale")
                  .trim()
              ),
              input: input?.fontSize ?? null,
              table: table?.fontSize ?? null,
              rowHeight: row ? row.getBoundingClientRect().height : null,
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
        marionette.click_text("关闭", exact=True)
        runtime_value_flash = marionette.wait_script(
            """
            const kpi = Array.from(document.querySelectorAll(".kpi"))
              .find((item) => item.querySelector(".kpi-label")?.textContent.trim() === "连接");
            const value = kpi?.querySelector('.kpi-value[data-motion="value-flash"]');
            const background = value ? getComputedStyle(value).backgroundColor : "";
            return document.body.innerText.includes("没有活动连接") &&
              Boolean(value) &&
              (background === "rgba(0, 0, 0, 0)" || background === "transparent");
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
              scale: parseFloat(
                getComputedStyle(document.documentElement)
                  .getPropertyValue("--ui-scale")
                  .trim()
              ),
              height: rect.height,
              paragraphFontSize: paragraphStyle?.fontSize ?? null,
              paragraphLineHeight: paragraphStyle?.lineHeight ?? null,
            };
            """
        )
        empty_compact_ok = (
            runtime_empty_state is not None
            and runtime_empty_state["scale"] is not None
            and runtime_empty_state["height"] <= 160 * runtime_empty_state["scale"] + 1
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
                connections_tab_clicked is True
                and controller.selection == "node-b"
                and controller.mode == "global"
                and controller.connections == [],
            )
        )

        logs_tab_clicked = marionette.click_segmented("日志", "运行视图")
        marionette.wait_text("内核日志")
        marionette.wait_text("还没有日志")
        runtime_logs_state = marionette.script(
            """
            const pick = (selector) => document.querySelector(selector);
            const select = pick(".select-trigger");
            const text = document.body.innerText;
            return {
              nativeSelects: document.querySelectorAll("select").length,
              comboboxes: document.querySelectorAll('[role="combobox"]').length,
              selectFont: select ? getComputedStyle(select).fontSize : null,
              hasFilter: Boolean(
                document.querySelector('input[aria-label="过滤日志"]')
              ),
              hasPause: text.includes("暂停"),
              hasClear: text.includes("清空"),
            };
            """
        )
        runtime_scale = runtime_density.get("scale") or 0.0
        runtime_density_ok = (
            abs(runtime_scale - 0.9) <= 0.002
            and close_px(runtime_density["input"], 16 * runtime_scale, 0.05)
            and close_px(runtime_density["table"], 16 * runtime_scale, 0.05)
            and close_px(
                runtime_logs_state["selectFont"], 16 * runtime_scale, 0.05
            )
            and runtime_density["rowHeight"] is not None
            and abs(runtime_density["rowHeight"] - 48 * runtime_scale) <= 1.5
            and runtime_density["header"] is not None
            and close_px(
                runtime_density["header"]["fontSize"],
                14 * runtime_scale,
                0.05,
            )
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
                + json.dumps(
                    {
                        "connections": runtime_density,
                        "logs": runtime_logs_state,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("runtime-density", runtime_density_ok))
        checks.append(
            (
                "runtime-logs-view",
                logs_tab_clicked is True
                and runtime_logs_state["hasFilter"]
                and runtime_logs_state["hasPause"]
                and runtime_logs_state["hasClear"],
            )
        )
        checks.append(
            (
                "runtime-no-native-select",
                runtime_logs_state["nativeSelects"] == 0
                and runtime_logs_state["comboboxes"] > 0,
            )
        )
        marionette.click_text("概览")
        marionette.wait_text("运行概览")

        appearance_trigger_state = marionette.script(
            """
            const trigger = document.querySelector(".topbar .appearance-trigger");
            if (!trigger) return null;
            const described = (trigger.getAttribute("aria-describedby") || "")
              .split(" ")
              .filter(Boolean)
              .map((id) => document.getElementById(id)?.textContent || "")
              .join(" ");
            const before = {
              hasPopup: trigger.getAttribute("aria-haspopup"),
              expanded: trigger.getAttribute("aria-expanded"),
              controls: trigger.getAttribute("aria-controls"),
              described,
            };
            trigger.click();
            return before;
            """
        )
        marionette.wait_script(
            """
            const trigger = document.querySelector(".topbar .appearance-trigger");
            const popover = document.querySelector(".appearance-popover[role=dialog]");
            return Boolean(trigger && popover) &&
              trigger.getAttribute("aria-expanded") === "true" &&
              getComputedStyle(popover).visibility === "visible";
            """,
            timeout=5,
        )
        marionette.wait_animations(".appearance-popover")
        appearance_popover_state = marionette.script(
            """
            const trigger = document.querySelector(".topbar .appearance-trigger");
            const popover = document.querySelector(".appearance-popover[role=dialog]");
            if (!trigger || !popover) return null;
            const rect = popover.getBoundingClientRect();
            return {
              expanded: trigger.getAttribute("aria-expanded"),
              controlsMatch: trigger.getAttribute("aria-controls") === popover.id,
              fieldCount: popover.querySelectorAll(".appearance-field").length,
              settings: Array.from(
                popover.querySelectorAll("[data-setting]")
              ).map((element) => element.getAttribute("data-setting")),
              labels: Array.from(
                popover.querySelectorAll(".appearance-field-label")
              ).map((element) => element.textContent.trim()),
              inViewport:
                rect.left >= -1 &&
                rect.top >= -1 &&
                rect.right <= window.innerWidth + 1 &&
                rect.bottom <= window.innerHeight + 1,
            };
            """
        )
        theme_states = []
        for value, expected_attr, expected_stored in (
            ("light", "light", "light"),
            ("dark", "dark", "dark"),
            ("system", None, "system"),
        ):
            marionette.script(
                """
                const button = document.querySelector(
                  `.appearance-popover [data-setting="theme"] [data-value="${arguments[0]}"]`
                );
                if (!button) return false;
                button.click();
                return true;
                """,
                [value],
            )
            marionette.wait_script(
                """
                const root = document.documentElement;
                const attr = root.getAttribute("data-theme");
                const stored = localStorage.getItem("relaydeck.theme");
                return (
                  arguments[0] === null ? attr === null : attr === arguments[0]
                ) && stored === arguments[1];
                """,
                [expected_attr, expected_stored],
                timeout=5,
            )
            time.sleep(0.05)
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
        marionette.script(
            """
            const button = document.querySelector(
              '.appearance-popover [data-setting="theme"] [data-value="dark"]'
            );
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            return document.documentElement.getAttribute("data-theme") === "dark" &&
              localStorage.getItem("relaydeck.theme") === "dark";
            """,
            timeout=5,
        )
        marionette.script(
            """
            const target = document.activeElement || document;
            target.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        appearance_closed = marionette.wait_script(
            """
            const trigger = document.querySelector(".topbar .appearance-trigger");
            return !document.querySelector(".appearance-popover") &&
              Boolean(trigger) &&
              trigger.getAttribute("aria-expanded") === "false" &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        checks.append(
            (
                "appearance-topbar-popover",
                appearance_trigger_state is not None
                and appearance_trigger_state["hasPopup"] == "dialog"
                and appearance_trigger_state["expanded"] == "false"
                and bool(appearance_trigger_state["controls"])
                and "主题" in appearance_trigger_state["described"]
                and appearance_popover_state is not None
                and appearance_popover_state["expanded"] == "true"
                and appearance_popover_state["controlsMatch"]
                and appearance_popover_state["fieldCount"] == 5
                and appearance_popover_state["settings"]
                == ["theme", "density", "contrast", "palette", "motion"]
                and appearance_popover_state["labels"]
                == ["主题", "密度", "对比度", "色板", "动效"]
                and appearance_popover_state["inViewport"]
                and appearance_closed is True,
            )
        )
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "overview-dark.png")
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        appearance_surface = marionette.script(
            """
            const group = document.querySelector(".settings-group");
            const rows = Array.from(group?.querySelectorAll(".setting-row") ?? []);
            return {
              rowCount: rows.length,
              labels: rows.map(
                (row) =>
                  row.querySelector(".setting-row-text strong")?.textContent.trim() ??
                  ""
              ),
              settings: Array.from(
                group?.querySelectorAll("[data-setting]") ?? []
              ).map((element) => element.getAttribute("data-setting")),
              sidebarMoved:
                document.querySelector(".sidebar .appearance-trigger") === null &&
                document.querySelector(".sidebar .theme-toggle") === null &&
                document.querySelector(".sidebar .palette-toggle") === null &&
                document.querySelector(".sidebar .contrast-toggle") === null,
            };
            """
        )
        marionette.script(
            """
            const click = (setting, value) => {
              const button = document.querySelector(
                `.settings-group [data-setting="${setting}"] [data-value="${value}"]`
              );
              if (!button) return false;
              button.click();
              return true;
            };
            return click("palette", "colorblind") &&
              click("contrast", "high") &&
              click("density", "compact") &&
              click("motion", "reduced");
            """
        )
        marionette.wait_script(
            """
            const root = document.documentElement;
            return root.getAttribute("data-theme") === "dark" &&
              root.getAttribute("data-palette") === "colorblind" &&
              root.getAttribute("data-contrast") === "high" &&
              root.getAttribute("data-density") === "compact" &&
              root.getAttribute("data-motion-mode") === "reduced";
            """,
            timeout=5,
        )
        appearance_on = marionette.script(
            """
            const root = document.documentElement;
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.settings-group [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            const scale = parseFloat(
              getComputedStyle(root).getPropertyValue("--ui-scale").trim()
            );
            const view = document.querySelector(".motion-view-in");
            return {
              scale,
              themeAttr: root.getAttribute("data-theme"),
              densityAttr: root.getAttribute("data-density"),
              contrastAttr: root.getAttribute("data-contrast"),
              paletteAttr: root.getAttribute("data-palette"),
              motionAttr: root.getAttribute("data-motion-mode"),
              themeStored: localStorage.getItem("relaydeck.theme"),
              densityStored: localStorage.getItem("relaydeck.density"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              motionStored: localStorage.getItem("relaydeck.motion"),
              themeDarkPressed: pressed("theme", "dark"),
              densityCompactPressed: pressed("density", "compact"),
              contrastHighPressed: pressed("contrast", "high"),
              paletteColorblindPressed: pressed("palette", "colorblind"),
              motionReducedPressed: pressed("motion", "reduced"),
              bodyFontSize: parseFloat(
                getComputedStyle(document.body).fontSize
              ),
              animationName: view
                ? getComputedStyle(view).animationName
                : null,
            };
            """
        )
        checks.append(
            (
                "appearance-toggles",
                appearance_surface["rowCount"] == 7
                and appearance_surface["labels"]
                == ["主题", "密度", "对比度", "色板", "动效", "语言", "重置外观"]
                and appearance_surface["settings"]
                == ["theme", "density", "contrast", "palette", "motion"]
                and appearance_surface["sidebarMoved"]
                and appearance_on["themeAttr"] == "dark"
                and appearance_on["densityAttr"] == "compact"
                and appearance_on["paletteAttr"] == "colorblind"
                and appearance_on["contrastAttr"] == "high"
                and appearance_on["motionAttr"] == "reduced"
                and appearance_on["themeStored"] == "dark"
                and appearance_on["densityStored"] == "compact"
                and appearance_on["contrastStored"] == "high"
                and appearance_on["paletteStored"] == "colorblind"
                and appearance_on["motionStored"] == "reduced"
                and appearance_on["themeDarkPressed"] == "true"
                and appearance_on["densityCompactPressed"] == "true"
                and appearance_on["contrastHighPressed"] == "true"
                and appearance_on["paletteColorblindPressed"] == "true"
                and appearance_on["motionReducedPressed"] == "true"
                and close_px(
                    appearance_on["bodyFontSize"],
                    16 * appearance_on["scale"],
                    0.05,
                )
                and appearance_on["animationName"] == "none",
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
                    const root = document.documentElement;
                    const scale = parseFloat(
                      getComputedStyle(root).getPropertyValue("--ui-scale").trim()
                    );
                    const view = document.querySelector(".motion-view-in");
                    return root.getAttribute("data-theme") === "dark" &&
                      root.getAttribute("data-density") === "compact" &&
                      root.getAttribute("data-palette") === "colorblind" &&
                      root.getAttribute("data-contrast") === "high" &&
                      root.getAttribute("data-motion-mode") === "reduced" &&
                      localStorage.getItem("relaydeck.theme") === "dark" &&
                      localStorage.getItem("relaydeck.density") === "compact" &&
                      localStorage.getItem("relaydeck.palette") === "colorblind" &&
                      localStorage.getItem("relaydeck.contrast") === "high" &&
                      localStorage.getItem("relaydeck.motion") === "reduced" &&
                      Math.abs(
                        parseFloat(getComputedStyle(document.body).fontSize) -
                          16 * scale
                      ) <= 0.05 &&
                      Boolean(view) &&
                      getComputedStyle(view).animationName === "none" &&
                      document.querySelector(".sidebar .appearance-trigger") === null &&
                      document.querySelector(".sidebar .theme-toggle") === null &&
                      document.querySelector(".sidebar .palette-toggle") === null &&
                      document.querySelector(".sidebar .contrast-toggle") === null;
                    """
                )
                is True,
            )
        )
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        appearance_persisted_controls = marionette.script(
            """
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.settings-group [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            return pressed("theme", "dark") === "true" &&
              pressed("density", "compact") === "true" &&
              pressed("contrast", "high") === "true" &&
              pressed("palette", "colorblind") === "true" &&
              pressed("motion", "reduced") === "true";
            """
        )
        marionette.script(
            """
            const click = (setting, value) => {
              const button = document.querySelector(
                `.settings-group [data-setting="${setting}"] [data-value="${value}"]`
              );
              if (!button) return false;
              button.click();
              return true;
            };
            return click("theme", "system") &&
              click("density", "workbench") &&
              click("contrast", "system") &&
              click("palette", "default") &&
              click("motion", "system");
            """
        )
        marionette.wait_script(
            """
            const root = document.documentElement;
            return root.getAttribute("data-theme") === null &&
              root.getAttribute("data-density") === null &&
              root.getAttribute("data-contrast") === null &&
              root.getAttribute("data-palette") === null &&
              root.getAttribute("data-motion-mode") === null;
            """,
            timeout=5,
        )
        appearance_off = marionette.script(
            """
            const root = document.documentElement;
            const scale = parseFloat(
              getComputedStyle(root).getPropertyValue("--ui-scale").trim()
            );
            const pressed = (setting, value) =>
              document
                .querySelector(
                  `.settings-group [data-setting="${setting}"] [data-value="${value}"]`
                )
                ?.getAttribute("aria-pressed");
            const view = document.querySelector(".motion-view-in");
            return {
              scale,
              systemReduced: window.matchMedia(
                "(prefers-reduced-motion: reduce)"
              ).matches,
              themeAttr: root.getAttribute("data-theme"),
              densityAttr: root.getAttribute("data-density"),
              contrastAttr: root.getAttribute("data-contrast"),
              paletteAttr: root.getAttribute("data-palette"),
              motionAttr: root.getAttribute("data-motion-mode"),
              themeStored: localStorage.getItem("relaydeck.theme"),
              densityStored: localStorage.getItem("relaydeck.density"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              motionStored: localStorage.getItem("relaydeck.motion"),
              themeSystemPressed: pressed("theme", "system"),
              densityWorkbenchPressed: pressed("density", "workbench"),
              contrastSystemPressed: pressed("contrast", "system"),
              paletteDefaultPressed: pressed("palette", "default"),
              motionSystemPressed: pressed("motion", "system"),
              bodyFontSize: parseFloat(
                getComputedStyle(document.body).fontSize
              ),
              animationName: view
                ? getComputedStyle(view).animationName
                : null,
            };
            """
        )
        checks.append(
            (
                "appearance-toggle-off",
                appearance_persisted_controls is True
                and appearance_off["themeAttr"] is None
                and appearance_off["densityAttr"] is None
                and appearance_off["paletteAttr"] is None
                and appearance_off["contrastAttr"] is None
                and appearance_off["motionAttr"] is None
                and appearance_off["themeStored"] == "system"
                and appearance_off["densityStored"] == "workbench"
                and appearance_off["paletteStored"] == "default"
                and appearance_off["contrastStored"] == "system"
                and appearance_off["motionStored"] == "system"
                and appearance_off["themeSystemPressed"] == "true"
                and appearance_off["densityWorkbenchPressed"] == "true"
                and appearance_off["contrastSystemPressed"] == "true"
                and appearance_off["paletteDefaultPressed"] == "true"
                and appearance_off["motionSystemPressed"] == "true"
                and close_px(
                    appearance_off["bodyFontSize"],
                    17 * appearance_off["scale"],
                    0.05,
                )
                and (
                    appearance_off["systemReduced"]
                    or appearance_off["animationName"] != "none"
                ),
            )
        )
        if not checks[-1][1]:
            print(
                "appearance off debug: "
                + json.dumps(appearance_off, ensure_ascii=False),
                file=sys.stderr,
            )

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
                    const scale = parseFloat(
                      getComputedStyle(document.documentElement)
                        .getPropertyValue("--ui-scale")
                        .trim()
                    );
                    const title = document.querySelector(".profile-title strong");
                    const meta = document.querySelector(".profile-meta");
                    const titleStyle = title ? getComputedStyle(title) : null;
                    return document.querySelectorAll("h1").length === 1 &&
                      document.querySelectorAll("select").length === 0 &&
                      document.querySelector('.nav-item[aria-current="page"]') !== null &&
                      titleStyle !== null &&
                      Math.abs(parseFloat(titleStyle.fontSize) - 16 * scale) <= 0.05 &&
                      Math.abs(parseFloat(titleStyle.fontWeight) - 500) <= 0.5 &&
                      meta !== null &&
                      Math.abs(parseFloat(getComputedStyle(meta).fontSize) - 14 * scale) <= 0.05;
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
        marionette.wait_animations("dialog[open]")
        profile_import_state = marionette.script(
            """
            const dialog = document.querySelector("dialog[open]");
            if (!dialog) return null;
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            const rect = dialog.getBoundingClientRect();
            return {
              isLarge: dialog.classList.contains("dialog-lg"),
              width: rect.width,
              height: rect.height,
              viewportHeight: window.innerHeight,
              scale,
              hasUrl: dialog.innerText.includes("订阅 URL"),
              hasApply: dialog.innerText.includes("导入后选中并应用"),
            };
            """
        )
        checks.append(
            (
                "profile-import-modal",
                profile_import_state is not None
                and profile_import_state["isLarge"]
                and profile_import_state["hasUrl"]
                and profile_import_state["hasApply"]
                and close_px(
                    profile_import_state["width"],
                    760 * profile_import_state["scale"],
                    1.0,
                )
                and profile_import_state["height"]
                <= 0.85 * profile_import_state["viewportHeight"] + 1,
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
            const listbox = document.getElementById("profile-kind-listbox");
            const popup = document.querySelector(".select-popup");
            return Boolean(trigger && listbox && popup) &&
              trigger.getAttribute("aria-expanded") === "true" &&
              popup.contains(listbox) &&
              document.querySelector(".select-search") === null &&
              document.querySelector(".select-search-input") === null;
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
        marionette.click_profile_row(profile_name)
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
        menu_trigger_tagged = marionette.script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("Smoke Airport.yaml"));
            const trigger = row?.querySelector(".profile-menu-trigger");
            if (!trigger) return false;
            trigger.dataset.smokeMenuTrigger = "true";
            return true;
            """
        )
        menu_opened = marionette.open_profile_menu("Smoke Airport.yaml")
        menu_ready = marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible" &&
              document.activeElement?.getAttribute("role") === "menuitem";
            """,
            timeout=5,
        )
        menu_settled = marionette.wait_animations('[role="menu"]')
        menu_initial = marionette.script(
            """
            const menu = document.querySelector('[role="menu"]');
            const items = Array.from(menu?.querySelectorAll('[role="menuitem"]') ?? []);
            const rect = menu?.getBoundingClientRect();
            const style = menu ? getComputedStyle(menu) : null;
            const trigger = document.querySelector('[data-smoke-menu-trigger="true"]');
            return {
              scale: parseFloat(
                getComputedStyle(document.documentElement)
                  .getPropertyValue("--ui-scale")
                  .trim()
              ),
              labels: items.map((item) => item.textContent.trim()),
              focused: document.activeElement?.textContent.trim() ?? null,
              inViewport: Boolean(rect) &&
                rect.left >= 0 && rect.top >= 0 &&
                rect.right <= window.innerWidth + 1 &&
                rect.bottom <= window.innerHeight + 1,
              expanded: trigger?.getAttribute("aria-expanded") ?? null,
              width: rect?.width ?? null,
              height: rect?.height ?? null,
              maxWidth: style?.maxWidth ?? null,
              maxHeight: style?.maxHeight ?? null,
              borderRadius: style ? parseFloat(style.borderRadius) : null,
              itemHeights: items.map(
                (item) => item.getBoundingClientRect().height
              ),
            };
            """
        )
        menu_keyboard = marionette.script(
            """
            const focusedItem = () => {
              const active = document.activeElement;
              return active?.getAttribute("role") === "menuitem"
                ? active.textContent.trim()
                : null;
            };
            const press = (key) => {
              const active = document.activeElement;
              if (!active) return null;
              active.dispatchEvent(
                new KeyboardEvent("keydown", {
                  key,
                  bubbles: true,
                  cancelable: true,
                })
              );
              return focusedItem();
            };
            return {
              initial: focusedItem(),
              down: press("ArrowDown"),
              end: press("End"),
              home: press("Home"),
              up: press("ArrowUp"),
            };
            """
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        menu_escape_closed = marionette.wait_script(
            """
            const trigger = document.querySelector('[data-smoke-menu-trigger="true"]');
            return !document.querySelector('[role="menu"]') &&
              Boolean(trigger) &&
              trigger.getAttribute("aria-expanded") === "false" &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        tab_menu_opened = marionette.script(
            """
            const trigger = document.querySelector('[data-smoke-menu-trigger="true"]');
            if (!trigger) return false;
            trigger.click();
            return true;
            """
        )
        tab_menu_ready = marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible" &&
              document.activeElement?.getAttribute("role") === "menuitem";
            """,
            timeout=5,
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Tab",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        menu_tab_closed = marionette.wait_script(
            """
            const trigger = document.querySelector('[data-smoke-menu-trigger="true"]');
            return !document.querySelector('[role="menu"]') &&
              Boolean(trigger) &&
              trigger.getAttribute("aria-expanded") === "false" &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        context_menu_opened = marionette.script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("Smoke Airport.yaml"));
            const hit = row?.querySelector(".profile-hit");
            if (!row || !hit) return false;
            hit.dataset.smokeMenuReturn = "true";
            row.dispatchEvent(
              new MouseEvent("contextmenu", {
                bubbles: true,
                cancelable: true,
                clientX: 420,
                clientY: 260,
              })
            );
            return true;
            """
        )
        context_menu_ready = marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible" &&
              (menu.getAttribute("aria-label") || "").includes("操作") &&
              document.activeElement?.getAttribute("role") === "menuitem" &&
              document.activeElement?.textContent.trim() === "编辑";
            """,
            timeout=5,
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        context_menu_closed = marionette.wait_script(
            """
            const hit = document.querySelector('[data-smoke-menu-return="true"]');
            return !document.querySelector('[role="menu"]') &&
              Boolean(hit) &&
              document.activeElement === hit;
            """,
            timeout=5,
        )
        edit_menu_reopened = marionette.script(
            """
            const trigger = document.querySelector('[data-smoke-menu-trigger="true"]');
            if (!trigger) return false;
            trigger.click();
            return true;
            """
        )
        edit_menu_ready = marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible";
            """,
            timeout=5,
        )
        edit_menu_clicked = marionette.script(
            """
            const item = Array.from(document.querySelectorAll('[role="menuitem"]'))
              .find((candidate) => candidate.textContent.trim() === "编辑");
            if (!item || item.disabled) return false;
            item.click();
            return true;
            """
        )
        marionette.script(
            """
            document.querySelectorAll(
              "[data-smoke-menu-trigger], [data-smoke-menu-return]"
            ).forEach((element) => {
              delete element.dataset.smokeMenuTrigger;
              delete element.dataset.smokeMenuReturn;
            });
            return true;
            """
        )
        marionette.wait_text("保存更改")
        checks.append(
            (
                "profile-actions-menu",
                menu_trigger_tagged is True
                and menu_opened is True
                and menu_ready is True
                and menu_settled is True
                and menu_initial["labels"] == ["编辑", "更新", "删除"]
                and menu_initial["focused"] == "编辑"
                and menu_initial["inViewport"] is True
                and menu_initial["expanded"] == "true"
                and menu_initial["scale"] is not None
                and menu_initial["width"] is not None
                and menu_initial["height"] is not None
                and menu_initial["maxWidth"] is not None
                and menu_initial["maxHeight"] is not None
                and menu_initial["width"]
                <= 360 * menu_initial["scale"] + 1
                and menu_initial["height"]
                <= 320 * menu_initial["scale"] + 1
                and menu_initial["borderRadius"] is not None
                and close_px(
                    menu_initial["borderRadius"],
                    14 * menu_initial["scale"],
                    0.5,
                )
                and len(menu_initial["itemHeights"]) == 3
                and all(
                    height >= 38 * menu_initial["scale"] - 0.5
                    for height in menu_initial["itemHeights"]
                )
                and menu_keyboard
                == {
                    "initial": "编辑",
                    "down": "更新",
                    "end": "删除",
                    "home": "编辑",
                    "up": "删除",
                }
                and menu_escape_closed is True
                and tab_menu_opened is True
                and tab_menu_ready is True
                and menu_tab_closed is True
                and context_menu_opened is True
                and context_menu_ready is True
                and context_menu_closed is True
                and edit_menu_reopened is True
                and edit_menu_ready is True
                and edit_menu_clicked is True,
            )
        )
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

        marionette.click_profile_row("browser-sub")
        marionette.wait_text("已选择 browser-sub")
        marionette.open_profile_menu("browser-sub")
        marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible";
            """,
            timeout=5,
        )
        active_delete_state = marionette.script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("browser-sub"));
            const hit = row?.querySelector(".profile-hit");
            const item = Array.from(document.querySelectorAll('[role="menuitem"]'))
              .find((candidate) => candidate.textContent.trim() === "删除");
            return {
              disabled: Boolean(hit?.disabled) && Boolean(item?.disabled),
              selected: Boolean(row?.classList.contains("is-selected")),
              beforeContent: row
                ? getComputedStyle(row, "::before").content
                : null,
            };
            """
        )
        marionette.script(
            """
            document.activeElement?.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("browser-sub"));
            const trigger = row?.querySelector(".profile-menu-trigger");
            return !document.querySelector('[role="menu"]') &&
              Boolean(trigger) &&
              document.activeElement === trigger;
            """,
            timeout=5,
        )
        checks.append(
            (
                "profile-active-delete-disabled",
                active_delete_state is not None
                and active_delete_state["disabled"] is True
                and active_delete_state["selected"] is True
                and active_delete_state["beforeContent"] in ("none", "normal"),
            )
        )
        marionette.open_profile_menu(profile_name)
        marionette.wait_script(
            """
            const menu = document.querySelector('[role="menu"]');
            return Boolean(menu) &&
              getComputedStyle(menu).visibility === "visible";
            """,
            timeout=5,
        )
        delete_item_clicked = marionette.script(
            """
            const item = Array.from(document.querySelectorAll('[role="menuitem"]'))
              .find((candidate) => candidate.textContent.trim() === "删除");
            if (!item || item.disabled) return false;
            item.click();
            return true;
            """
        )
        marionette.wait_text(f"删除 profile「{profile_name}」及其内容？")
        marionette.wait_animations("dialog[open]")
        delete_confirm_state = marionette.script(
            """
            const dialog = document.querySelector("dialog[open]");
            if (!dialog) return null;
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            return {
              isConfirm: dialog.classList.contains("dialog-confirm"),
              width: dialog.getBoundingClientRect().width,
              scale,
            };
            """
        )
        marionette.click_dialog_button("取消")
        marionette.wait_text_absent("及其内容？")
        delete_cancel_kept = marionette.wait_script(
            """
            return Array.from(document.querySelectorAll(".profile-row"))
              .some((row) => row.textContent.includes(arguments[0]));
            """,
            [profile_name],
            timeout=5,
        )
        checks.append(
            (
                "profile-delete-confirm",
                delete_item_clicked is True
                and delete_cancel_kept is True
                and delete_confirm_state is not None
                and delete_confirm_state["isConfirm"]
                and close_px(
                    delete_confirm_state["width"],
                    520 * delete_confirm_state["scale"],
                    1.0,
                )
            )
        )
        marionette.click_text("概览")
        marionette.wait_text("运行概览")
        onboarding_summary = marionette.wait_script(
            """
            const summary = document.querySelector(".onboarding-summary");
            if (!summary) return null;
            const rect = summary.getBoundingClientRect();
            const scale = parseFloat(
              getComputedStyle(document.documentElement)
                .getPropertyValue("--ui-scale")
                .trim()
            );
            return {
              text: summary.innerText,
              height: rect.height,
              scale,
              listCount: document.querySelectorAll(".onboarding-list").length,
              cardCount: Array.from(document.querySelectorAll(".card"))
                .filter((card) => card.textContent.includes("首次启动")).length,
            };
            """,
            timeout=10,
        )
        onboarding_collapsed_ok = (
            onboarding_summary is not None
            and "首次启动已完成" in onboarding_summary["text"]
            and "首次启动" in onboarding_summary["text"]
            and "内核已可用" in onboarding_summary["text"]
            and "订阅已就绪" in onboarding_summary["text"]
            and onboarding_summary["listCount"] == 0
            and onboarding_summary["cardCount"] == 0
            and onboarding_summary["scale"] is not None
            and onboarding_summary["height"]
            <= 80 * onboarding_summary["scale"] + 1
        )
        if not onboarding_collapsed_ok:
            print(
                "completed onboarding debug: "
                + json.dumps(onboarding_summary, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("completed-onboarding-collapsed", onboarding_collapsed_ok))
        marionette.click_text("Profiles")
        marionette.wait_text("Profile 与订阅")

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
                    const titles = Array.from(
                      document.querySelectorAll(".settings-group-heading h2")
                    ).map((heading) => heading.textContent.trim());
                    return document.querySelectorAll(".settings-group").length === 5 &&
                      document.querySelectorAll(".settings-group-danger").length === 1 &&
                      JSON.stringify(titles) ===
                        JSON.stringify(["外观", "Core 与网络", "同步与更新", "诊断", "危险区"]) &&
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
            marionette.script(
                """
                const main = document.getElementById("main-content");
                if (main) main.scrollTo(0, main.scrollHeight);
                """
            )
            time.sleep(0.2)
            marionette.screenshot(screenshot_dir / "settings-desktop-bottom.png")
            marionette.script(
                """
                const main = document.getElementById("main-content");
                if (main) main.scrollTo(0, 0);
                """
            )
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

        settings_draft_port = mixed_port + 77
        marionette.set_value("#settings-mixed-port", str(settings_draft_port))
        marionette.wait_button_enabled("保存更改")
        tun_toggle_clicked = marionette.script(
            """
            const head = Array.from(
              document.querySelectorAll(".section-toggle-head")
            ).find((candidate) => candidate.innerText.includes("启用 TUN"));
            const input = head?.querySelector('input[role="switch"]');
            if (!input || input.disabled) return false;
            input.click();
            return true;
            """
        )
        marionette.wait_text("操作失败", timeout=10)
        marionette.wait_script(
            """
            const head = Array.from(
              document.querySelectorAll(".section-toggle-head")
            ).find((candidate) => candidate.innerText.includes("启用 TUN"));
            const input = head?.querySelector('input[role="switch"]');
            return Boolean(input) && !input.disabled;
            """,
            timeout=10,
        )
        settings_toggle_state = marionette.script(
            """
            const head = Array.from(
              document.querySelectorAll(".section-toggle-head")
            ).find((candidate) => candidate.innerText.includes("启用 TUN"));
            const input = head?.querySelector('input[role="switch"]');
            const save = Array.from(document.querySelectorAll("button"))
              .find((button) => button.textContent.trim() === "保存更改");
            return {
              checked: Boolean(input?.checked),
              disabled: Boolean(input?.disabled),
              status: head?.innerText ?? "",
              draftValue:
                document.getElementById("settings-mixed-port")?.value ?? null,
              saveDisabled: Boolean(save?.disabled),
            };
            """
        )
        config_after_toggle_failure = json_api(config_url, token)
        checks.append(
            (
                "settings-immediate-toggle-draft",
                tun_toggle_clicked is True
                and settings_toggle_state["checked"] is False
                and settings_toggle_state["disabled"] is False
                and "已关闭" in settings_toggle_state["status"]
                and "待清理" not in settings_toggle_state["status"]
                and settings_toggle_state["draftValue"] == str(settings_draft_port)
                and settings_toggle_state["saveDisabled"] is False
                and config_after_toggle_failure["tun"]["enabled"] is False
                and config_after_toggle_failure["system_proxy"]["enabled"] is False,
            )
        )
        marionette.script(
            """
            const banner = Array.from(
              document.querySelectorAll(".notice-stack .banner")
            ).find((candidate) => candidate.textContent.includes("操作失败"));
            const button = banner?.querySelector(".icon-btn");
            if (button) button.click();
            return Boolean(button);
            """
        )
        marionette.wait_text_absent("操作失败")
        marionette.click_text("重置全部", exact=True)
        marionette.wait_text("放弃所有未保存的更改？")
        marionette.click_dialog_button("放弃更改")
        settings_draft_cleared = marionette.wait_script(
            """
            const save = Array.from(document.querySelectorAll("button"))
              .find((button) => button.textContent.trim() === "保存更改");
            const input = document.getElementById("settings-mixed-port");
            return Boolean(save) &&
              save.disabled &&
              input?.value === arguments[0];
            """,
            [str(mixed_port)],
            timeout=5,
        )
        checks.append(
            (
                "settings-draft-restored",
                settings_draft_cleared is True,
            )
        )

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

        clipboard_ready = marionette.script(
            """
            window.__smokeClipboardMode = "success";
            window.__smokeExecCommandResult = false;
            window.__smokeCopied = [];
            window.__smokeUnhandled = [];
            const writeText = (text) => {
              if (window.__smokeClipboardMode === "reject") {
                return Promise.reject(new Error("clipboard unavailable"));
              }
              window.__smokeCopied.push(text);
              return Promise.resolve();
            };
            let installed = false;
            try {
              Object.defineProperty(navigator, "clipboard", {
                configurable: true,
                value: { writeText },
              });
              installed = true;
            } catch {
              if (navigator.clipboard) {
                try {
                  Object.defineProperty(navigator.clipboard, "writeText", {
                    configurable: true,
                    value: writeText,
                  });
                  installed = true;
                } catch {
                  installed = false;
                }
              }
            }
            const execCommand = () => {
              if (window.__smokeExecCommandResult !== true) return false;
              const textarea = document.querySelector("textarea[readonly]");
              if (textarea) window.__smokeCopied.push(textarea.value);
              return true;
            };
            try {
              Object.defineProperty(document, "execCommand", {
                configurable: true,
                value: execCommand,
              });
            } catch {
              document.execCommand = execCommand;
            }
            window.addEventListener("unhandledrejection", (event) => {
              window.__smokeUnhandled.push(String(event.reason));
            });
            return installed;
            """
        )

        primary_counts = {"settings": primary_action_count(marionette)}
        settings_shell_scroll = marionette.script(
            """
            const shell = document.querySelector(".app-shell");
            const workspace = document.querySelector(".workspace");
            const main = document.querySelector(".main");
            const topbar = document.querySelector(".topbar");
            const sidebar = document.querySelector(".sidebar");
            if (!shell || !workspace || !main || !topbar || !sidebar) return null;
            const shellStyle = getComputedStyle(shell);
            const workspaceStyle = getComputedStyle(workspace);
            const mainStyle = getComputedStyle(main);
            main.scrollTop = 0;
            const before = {
              topbarTop: topbar.getBoundingClientRect().top,
              sidebarTop: sidebar.getBoundingClientRect().top,
              mainTop: main.getBoundingClientRect().top,
            };
            main.scrollTop = 240;
            const after = {
              scrollTop: main.scrollTop,
              windowScrollY: window.scrollY,
              topbarTop: topbar.getBoundingClientRect().top,
              sidebarTop: sidebar.getBoundingClientRect().top,
              mainTop: main.getBoundingClientRect().top,
            };
            const result = {
              shellOverflowX: shellStyle.overflowX,
              shellOverflowY: shellStyle.overflowY,
              workspaceOverflowX: workspaceStyle.overflowX,
              workspaceOverflowY: workspaceStyle.overflowY,
              mainOverflowY: mainStyle.overflowY,
              scrollable: main.scrollHeight > main.clientHeight,
              before,
              after,
            };
            main.scrollTop = 0;
            return result;
            """
        )
        settings_icons = measure_card_icons(marionette)
        settings_copy_surface = marionette.script(
            """
            const buttons = Array.from(
              document.querySelectorAll(".main .copy-button")
            )
              .filter((button) => button.getClientRects().length > 0);
            return {
              count: buttons.length,
              labelsOk: buttons.every((button) =>
                (button.getAttribute("aria-label") || "").startsWith("复制")
              ),
              valuesOk: buttons.every((button) =>
                Boolean(button.dataset.copyValue)
              ),
            };
            """
        )
        settings_copy = exercise_copy_action(
            marionette, ".main .copy-button", "Helper socket 路径", "copied"
        )
        copy_config = exercise_copy_action(
            marionette, ".main .copy-button", "配置路径", "copied"
        )
        marionette.script(
            """
            window.__smokeClipboardMode = "reject";
            window.__smokeExecCommandResult = true;
            """
        )
        copy_fallback = exercise_copy_action(
            marionette, ".main .copy-button", "数据目录", "copied"
        )
        marionette.script(
            """
            window.__smokeClipboardMode = "reject";
            window.__smokeExecCommandResult = false;
            """
        )
        copy_failure = exercise_copy_action(
            marionette, ".main .copy-button", "daemon socket", "failed"
        )
        marionette.script(
            """
            window.__smokeClipboardMode = "success";
            window.__smokeExecCommandResult = false;
            """
        )
        marionette.click_text("概览")
        marionette.wait_text("运行概览")
        overview_icons = measure_card_icons(marionette)
        kpi_typography = marionette.script(
            """
            const root = document.documentElement;
            const scale = parseFloat(
              getComputedStyle(root).getPropertyValue("--ui-scale").trim()
            );
            const kpis = Array.from(
              document.querySelectorAll('.kpi-strip[data-count="5"] > .kpi')
            );
            const values = Array.from(
              document.querySelectorAll(
                '.kpi-strip[data-count="5"] .kpi-value'
              )
            );
            const notes = Array.from(
              document.querySelectorAll(
                '.kpi-strip[data-count="5"] .kpi-note'
              )
            );
            const signatures = values.map((element) => {
              const style = getComputedStyle(element);
              return {
                fontSize: parseFloat(style.fontSize),
                minHeight: parseFloat(style.minHeight),
                lineHeight: parseFloat(style.lineHeight),
                fontWeight: parseFloat(style.fontWeight),
                hasBadge: Boolean(element.querySelector(".badge")),
                hasSpinner: Boolean(element.querySelector(".spinner")),
                hasSegmented: Boolean(element.querySelector(".segmented")),
              };
            });
            const first = signatures[0] || null;
            const consistent = Boolean(first) && signatures.every((item) =>
              Math.abs(item.fontSize - first.fontSize) <= 0.05 &&
              Math.abs(item.minHeight - first.minHeight) <= 0.05 &&
              Math.abs(item.lineHeight - first.lineHeight) <= 0.05 &&
              Math.abs(item.fontWeight - first.fontWeight) <= 0.5
            );
            const forbidden = signatures.some(
              (item) => item.hasBadge || item.hasSpinner || item.hasSegmented
            );
            const noteDetails = notes.map((note) => {
              const style = getComputedStyle(note);
              const lineHeight = parseFloat(style.lineHeight) || 0;
              return {
                title: note.getAttribute("title") || "",
                lineClamp: String(
                  style.webkitLineClamp || style.lineClamp || ""
                ),
                height: note.getBoundingClientRect().height,
                lineHeight,
              };
            });
            const notesOk = noteDetails.length > 0 && noteDetails.every((note) =>
              Boolean(note.title) &&
              note.lineClamp === "2" &&
              note.lineHeight > 0 &&
              note.height <= note.lineHeight * 2.3
            );
            return {
              scale,
              cellCount: kpis.length,
              valueCount: values.length,
              cellsWithValue: kpis.filter(
                (kpi) => kpi.querySelectorAll(".kpi-value").length === 1
              ).length,
              signatures,
              consistent,
              forbidden,
              notesOk,
              noteDetails,
            };
            """
        )
        kpi_typography_ok = (
            kpi_typography["cellCount"] == 5
            and kpi_typography["valueCount"] == 5
            and kpi_typography["cellsWithValue"] == 5
            and kpi_typography["consistent"]
            and not kpi_typography["forbidden"]
            and kpi_typography["notesOk"]
            and kpi_typography["signatures"]
            and close_px(
                kpi_typography["signatures"][0]["fontSize"],
                26 * (kpi_typography["scale"] or 0),
                0.05,
            )
            and abs(kpi_typography["signatures"][0]["fontWeight"] - 600) <= 0.5
        )
        if not kpi_typography_ok:
            print(
                "kpi typography debug: "
                + json.dumps(kpi_typography, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("kpi-typography-consistency", kpi_typography_ok))
        primary_counts["overview"] = primary_action_count(marionette)

        marionette.click_text("Profiles")
        marionette.wait_text("Profile 与订阅")
        profile_copy_surface = marionette.script(
            """
            const rows = Array.from(document.querySelectorAll(".profile-row"));
            const buttons = Array.from(
              document.querySelectorAll(".profile-row .copy-button")
            ).filter((button) => button.getClientRects().length > 0);
            return {
              rows: rows.length,
              count: buttons.length,
              labelsOk: buttons.every((button) =>
                (button.getAttribute("aria-label") || "").includes(
                  "Profile 文件路径"
                )
              ),
              valuesOk: buttons.every((button) =>
                Boolean(button.dataset.copyValue)
              ),
            };
            """
        )
        profile_copy = exercise_copy_action(
            marionette, ".profile-row .copy-button", "Profile 文件路径", "copied"
        )
        primary_counts["profiles"] = primary_action_count(marionette)

        marionette.click_text("规则")
        marionette.wait_text("规则编辑")
        primary_counts["rules"] = primary_action_count(marionette)

        marionette.click_text("运行")
        marionette.wait_text("运行时工作台")
        primary_counts["runtime"] = primary_action_count(marionette)

        marionette.click_text("账户")
        marionette.wait_text("账户与设备")
        marionette.wait_script(
            """
            return document.querySelectorAll(".session-row .copy-button").length > 0;
            """,
            timeout=10,
        )
        account_copy_surface = marionette.script(
            """
            const buttons = Array.from(document.querySelectorAll(".copy-button"))
              .filter((button) => button.getClientRects().length > 0);
            return {
              count: buttons.length,
              currentDevice: Array.from(document.querySelectorAll(".card"))
                .some((card) =>
                  card.textContent.includes("当前设备") &&
                  Boolean(card.querySelector(".copy-button"))
                ),
              sessions: document.querySelectorAll(
                ".session-row .copy-button"
              ).length,
              labelsOk: buttons.every((button) =>
                (button.getAttribute("aria-label") || "").startsWith("复制")
              ),
              valuesOk: buttons.every((button) =>
                Boolean(button.dataset.copyValue)
              ),
            };
            """
        )
        account_copy = exercise_copy_action(
            marionette, ".copy-button", "当前会话 ID", "copied"
        )
        primary_counts["account"] = primary_action_count(marionette)

        copyable_values_ok = (
            clipboard_ready is True
            and settings_copy_surface["count"] >= 4
            and settings_copy_surface["labelsOk"]
            and settings_copy_surface["valuesOk"]
            and settings_copy["ok"]
            and copy_config["ok"]
            and copy_fallback["ok"]
            and copy_failure["ok"]
            and profile_copy_surface["rows"] >= 2
            and profile_copy_surface["count"] >= 2
            and profile_copy_surface["labelsOk"]
            and profile_copy_surface["valuesOk"]
            and profile_copy["ok"]
            and account_copy_surface["currentDevice"]
            and account_copy_surface["sessions"] >= 1
            and account_copy_surface["labelsOk"]
            and account_copy_surface["valuesOk"]
            and account_copy["ok"]
        )
        if not copyable_values_ok:
            print(
                "copyable values debug: "
                + json.dumps(
                    {
                        "clipboard_ready": clipboard_ready,
                        "settings_copy_surface": settings_copy_surface,
                        "settings_copy": settings_copy,
                        "copy_config": copy_config,
                        "copy_fallback": copy_fallback,
                        "copy_failure": copy_failure,
                        "profile_copy_surface": profile_copy_surface,
                        "profile_copy": profile_copy,
                        "account_copy_surface": account_copy_surface,
                        "account_copy": account_copy,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("copyable-values", copyable_values_ok))

        single_primary_ok = (
            len(primary_counts) == 6
            and all(
                isinstance(count, int) and count <= 1
                for count in primary_counts.values()
            )
        )
        if not single_primary_ok:
            print(
                "single primary debug: "
                + json.dumps(primary_counts, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("single-primary-action", single_primary_ok))

        card_icons_ok = (
            card_icons_neutral(settings_icons, expect_danger=True)
            and card_icons_neutral(overview_icons, expect_danger=False)
        )
        if not card_icons_ok:
            print(
                "card icons debug: "
                + json.dumps(
                    {"settings": settings_icons, "overview": overview_icons},
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("card-icons-neutral", card_icons_ok))

        marionette.script(
            """
            const existing = document.getElementById("scale-preview");
            if (existing) existing.remove();
            const frame = document.createElement("iframe");
            frame.id = "scale-preview";
            frame.src = "/";
            frame.style.cssText =
              "position:fixed;left:-20000px;top:0;width:1920px;height:1080px;border:0;";
            document.body.appendChild(frame);
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("scale-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc) &&
              doc.body?.innerText.includes("运行概览") &&
              Boolean(doc.querySelector(".home-grid"));
            """,
            timeout=15,
        )
        time.sleep(0.2)
        def expected_ui_scale(screen_w: int, screen_h: int, window_w: int) -> float:
            display_scale = max(
                0.9, min(6.0, min(screen_w / 1920, screen_h / 1080))
            )
            fit_scale = max(0.9, window_w / 1920)
            ui_scale = min(display_scale, fit_scale)
            if display_scale - ui_scale < 0.02:
                ui_scale = display_scale
            return ui_scale

        scale_cases = (
            # window width, window height, screen width, screen height
            (1280, 720, 1280, 720),
            (1920, 1080, 1920, 1080),
            (1917, 920, 1920, 1080),
            (2560, 1440, 2560, 1440),
            (3440, 1440, 3440, 1440),
            (5120, 1440, 5120, 1440),
            (3840, 2160, 3840, 2160),
            (10240, 5760, 10240, 5760),
            (1920, 1080, 3840, 2160),
            (960, 540, 3840, 2160),
            (1920, 1080, 1366, 768),
        )
        scale_results = []
        for width, height, screen_w, screen_h in scale_cases:
            marionette.script(
                """
                const frame = document.getElementById("scale-preview");
                frame.style.width = `${arguments[0]}px`;
                frame.style.height = `${arguments[1]}px`;
                const win = frame.contentWindow;
                Object.defineProperty(win, "screen", {
                  configurable: true,
                  value: {
                    width: arguments[2],
                    height: arguments[3],
                    availWidth: arguments[2],
                    availHeight: arguments[3],
                  },
                });
                win.dispatchEvent(new Event("resize"));
                """,
                [width, height, screen_w, screen_h],
            )
            expected_rounded = round(
                expected_ui_scale(screen_w, screen_h, width), 3
            )
            marionette.wait_script(
                """
                const frame = document.getElementById("scale-preview");
                const win = frame?.contentWindow;
                const doc = frame?.contentDocument;
                if (!win || !doc) return false;
                const scale = Number.parseFloat(
                  win
                    .getComputedStyle(doc.documentElement)
                    .getPropertyValue("--ui-scale")
                    .trim()
                );
                return Math.abs(scale - arguments[0]) <= 0.002;
                """,
                [expected_rounded],
                timeout=5,
            )
            state = marionette.script(
                """
                const frame = document.getElementById("scale-preview");
                const win = frame.contentWindow;
                const doc = frame.contentDocument;
                const rootStyle = win.getComputedStyle(doc.documentElement);
                const bodyStyle = win.getComputedStyle(doc.body);
                const realButton = doc.querySelector(".btn:not(.btn-sm)");
                const btnProbe = realButton ? null : doc.createElement("button");
                if (btnProbe) {
                  btnProbe.className = "btn";
                  btnProbe.textContent = "probe";
                  btnProbe.style.cssText =
                    "position:absolute;left:-9999px;top:0;visibility:hidden;";
                  doc.body.appendChild(btnProbe);
                }
                const button = realButton ?? btnProbe;
                const topbar = doc.querySelector(".topbar");
                const sidebar = doc.querySelector(".sidebar");
                const main = doc.querySelector(".main");
                const mainContent = doc.querySelector(".main-content");
                const workbench = doc.querySelector(".home-grid, .workbench-grid");
                const result = {
                  requestedWidth: arguments[0],
                  requestedHeight: arguments[1],
                  screenWidth: arguments[2],
                  screenHeight: arguments[3],
                  innerWidth: win.innerWidth,
                  innerHeight: win.innerHeight,
                  scale: parseFloat(
                    rootStyle.getPropertyValue("--ui-scale").trim()
                  ),
                  bodyFontSize: parseFloat(bodyStyle.fontSize),
                  buttonHeight: button
                    ? button.getBoundingClientRect().height
                    : null,
                  topbarHeight: topbar
                    ? topbar.getBoundingClientRect().height
                    : null,
                  sidebarWidth: sidebar
                    ? sidebar.getBoundingClientRect().width
                    : null,
                  mainPaddingLeft: mainContent
                    ? parseFloat(win.getComputedStyle(mainContent).paddingLeft)
                    : null,
                  mainWidth: mainContent
                    ? mainContent.getBoundingClientRect().width
                    : null,
                  mainFullWidth: main
                    ? main.getBoundingClientRect().width
                    : null,
                  workbenchColumns: workbench
                    ? win
                        .getComputedStyle(workbench)
                        .gridTemplateColumns.trim()
                        .split(/\\s+/)
                        .filter(Boolean).length
                    : null,
                };
                btnProbe?.remove();
                return result;
                """,
                [width, height, screen_w, screen_h],
            )
            scale_results.append(state)
        marionette.script(
            'document.getElementById("scale-preview")?.remove();'
        )

        resolution_scale_ok = len(scale_results) == len(scale_cases)
        for state in scale_results:
            expected_scale = expected_ui_scale(
                state["screenWidth"],
                state["screenHeight"],
                state["requestedWidth"],
            )
            expected_rounded = round(expected_scale, 3)
            sidebar_base = 216 if state["requestedWidth"] <= 1180 else 252
            expected_sidebar = sidebar_base * expected_rounded
            expected_workspace = (
                state["requestedWidth"] - expected_sidebar
                if state["requestedWidth"] > 900
                else state["requestedWidth"]
            )
            expected_max_width = max(
                1440 * expected_rounded,
                0.95 * expected_workspace,
            )
            expected_main_width = min(
                expected_workspace,
                expected_max_width,
            )
            is_ultrawide = (
                state["requestedWidth"] >= 2800
                and state["requestedWidth"] / state["requestedHeight"] >= 21 / 9
            )
            expected_columns = (
                3
                if is_ultrawide
                else 1
                if state["requestedWidth"] <= 1080
                else 2
            )
            resolution_scale_ok = resolution_scale_ok and (
                abs(state["innerWidth"] - state["requestedWidth"]) <= 1
                and abs(state["innerHeight"] - state["requestedHeight"]) <= 1
                and abs(state["scale"] - expected_rounded) <= 0.002
                and abs(state["bodyFontSize"] - 17 * expected_rounded) <= 0.1
                and state["buttonHeight"] is not None
                and abs(state["buttonHeight"] - 40 * expected_rounded) <= 0.8
                and state["topbarHeight"] is not None
                and abs(state["topbarHeight"] - 57 * expected_rounded) <= 0.8
                and state["sidebarWidth"] is not None
                and abs(state["sidebarWidth"] - expected_sidebar) <= 1.0
                and state["mainPaddingLeft"] is not None
                and abs(
                    state["mainPaddingLeft"] - 26 * expected_rounded
                )
                <= 0.5
                and state["mainWidth"] is not None
                and abs(state["mainWidth"] - expected_main_width) <= 2.0
                and state["mainFullWidth"] is not None
                and abs(state["mainFullWidth"] - expected_workspace) <= 2.0
                and state["workbenchColumns"] == expected_columns
            )
        if not resolution_scale_ok:
            print(
                "resolution scale debug: "
                + json.dumps(scale_results, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("resolution-scale", resolution_scale_ok))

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
                if label == "overview" and width in (1024, 1180, 1440):
                    kpi_layouts[width] = marionette.script(
                        """
                        const strip = document.querySelector(
                          '.kpi-strip[data-count="5"]'
                        );
                        if (!strip) return null;
                        return {
                          scale: parseFloat(
                            getComputedStyle(document.documentElement)
                              .getPropertyValue("--ui-scale")
                              .trim()
                          ),
                          boxes: Array.from(strip.children)
                            .filter((element) => element.classList.contains("kpi"))
                            .map((element) => ({
                              top: element.offsetTop,
                              left: element.offsetLeft,
                              width: element.offsetWidth,
                              height: element.offsetHeight,
                            })),
                        };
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

        five_1440_layout = kpi_layouts.get(1440) or {}
        five_1440 = five_1440_layout.get("boxes") or []
        five_1440_scale = five_1440_layout.get("scale") or 0.0
        five_1440_ok = (
            len(five_1440) == 5
            and all(
                box["width"] >= 200 * five_1440_scale - 1
                and box["height"] >= 104 * five_1440_scale - 0.5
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

        five_1180_layout = kpi_layouts.get(1180) or {}
        five_1180 = five_1180_layout.get("boxes") or []
        five_1180_scale = five_1180_layout.get("scale") or 0.0
        five_1180_ok = (
            len(five_1180) == 5
            and all(
                box["width"] >= 200 * five_1180_scale - 1
                and box["height"] >= 104 * five_1180_scale - 0.5
                for box in five_1180
            )
            and max(box["top"] for box in five_1180)
            - min(box["top"] for box in five_1180)
            <= 1
        )
        if not five_1180_ok:
            print(
                "kpi 1180 debug: "
                + json.dumps(five_1180_layout, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("kpi-strip-five-columns-1180", five_1180_ok))

        three_two_1024_layout = kpi_layouts.get(1024) or {}
        three_two_1024 = three_two_1024_layout.get("boxes") or []
        three_two_1024_scale = three_two_1024_layout.get("scale") or 0.0
        three_two_1024_ok = False
        if len(three_two_1024) == 5:
            row_one = three_two_1024[:3]
            row_two = three_two_1024[3:]
            three_two_1024_ok = (
                max(box["top"] for box in row_one)
                - min(box["top"] for box in row_one)
                <= 1
                and max(box["top"] for box in row_two)
                - min(box["top"] for box in row_two)
                <= 1
                and row_two[0]["top"] > row_one[0]["top"]
                and all(
                    box["width"] >= 200 * three_two_1024_scale - 1
                    and box["height"] >= 104 * three_two_1024_scale - 0.5
                    for box in three_two_1024
                )
            )
        if not three_two_1024_ok:
            print(
                "kpi 1024 debug: "
                + json.dumps(three_two_1024_layout, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("kpi-strip-three-two-1024", three_two_1024_ok))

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
                      shell: (() => {
                        const shellEl = doc.querySelector(".app-shell");
                        const workspaceEl = doc.querySelector(".workspace");
                        const mainEl = doc.querySelector(".main");
                        if (!shellEl || !workspaceEl || !mainEl) return null;
                        const shellStyle = win.getComputedStyle(shellEl);
                        const workspaceStyle = win.getComputedStyle(workspaceEl);
                        const mainStyle = win.getComputedStyle(mainEl);
                        return {
                          shellOverflowX: shellStyle.overflowX,
                          shellOverflowY: shellStyle.overflowY,
                          workspaceOverflowX: workspaceStyle.overflowX,
                          workspaceOverflowY: workspaceStyle.overflowY,
                          mainOverflowY: mainStyle.overflowY,
                          documentScrollable:
                            doc.documentElement.scrollHeight >
                            win.innerHeight + 1,
                        };
                      })(),
                      overflowOffenders: (() => {
                        if (
                          Math.max(
                            doc.documentElement.scrollWidth,
                            doc.body.scrollWidth
                          ) <=
                          win.innerWidth + 1
                        ) {
                          return [];
                        }
                        const clipped = (element) => {
                          let parent = element.parentElement;
                          while (parent && parent !== doc.body) {
                            const style = win.getComputedStyle(parent);
                            if (
                              ["auto", "scroll", "hidden", "clip"].includes(
                                style.overflowX
                              )
                            ) {
                              return true;
                            }
                            parent = parent.parentElement;
                          }
                          return false;
                        };
                        return Array.from(doc.querySelectorAll("body *"))
                          .filter((element) => {
                            if (clipped(element)) return false;
                            const rect = element.getBoundingClientRect();
                            if (rect.width <= 0 || rect.height <= 0) {
                              return false;
                            }
                            return (
                              rect.right > win.innerWidth + 1 || rect.left < -1
                            );
                          })
                          .slice(0, 8)
                          .map((element) => {
                            const rect = element.getBoundingClientRect();
                            return {
                              tag: element.tagName,
                              className: String(element.className).slice(0, 80),
                              text: (element.textContent || "")
                                .trim()
                                .slice(0, 48),
                              left: Number(rect.left.toFixed(1)),
                              right: Number(rect.right.toFixed(1)),
                            };
                          });
                      })(),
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
                        const win = frame.contentWindow;
                        const strip = doc.querySelector(
                          '.kpi-strip[data-count="5"]'
                        );
                        if (!strip) return null;
                        return {
                          scale: parseFloat(
                            win.getComputedStyle(doc.documentElement)
                              .getPropertyValue("--ui-scale")
                              .trim()
                          ),
                          boxes: Array.from(strip.children)
                            .filter((element) => element.classList.contains("kpi"))
                            .map((element) => ({
                              top: element.offsetTop,
                              left: element.offsetLeft,
                              width: element.offsetWidth,
                              height: element.offsetHeight,
                            })),
                        };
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
            layout = narrow_kpi_layouts.get(width) or {}
            boxes = layout.get("boxes") or []
            scale_value = layout.get("scale") or 0.0
            narrow_kpi_ok = narrow_kpi_ok and (
                len(boxes) == 5
                and len({box["top"] for box in boxes}) == 5
                and all(
                    box["width"] >= 200 * scale_value - 1
                    and box["height"] >= 104 * scale_value - 0.5
                    for box in boxes
                )
            )
        for width in (560, 680):
            layout = narrow_kpi_layouts.get(width) or {}
            boxes = layout.get("boxes") or []
            scale_value = layout.get("scale") or 0.0
            narrow_kpi_ok = narrow_kpi_ok and (
                len(boxes) == 5
                and abs(boxes[0]["top"] - boxes[1]["top"]) <= 1
                and boxes[0]["left"] != boxes[1]["left"]
                and len({box["left"] for box in boxes}) <= 2
                and boxes[4]["top"] > boxes[3]["top"]
                and boxes[4]["width"] > boxes[0]["width"] + 1
                and all(
                    box["width"] >= 200 * scale_value - 1
                    and box["height"] >= 104 * scale_value - 0.5
                    for box in boxes
                )
            )
        if not narrow_kpi_ok:
            print(
                "narrow kpi debug: "
                + json.dumps(narrow_kpi_layouts, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("narrow-kpi-layouts", narrow_kpi_ok))

        narrow_shell_state = next(
            (
                state
                for state in narrow_states
                if state["page"] == "overview" and state["requested"] == 680
            ),
            None,
        )
        narrow_shell = narrow_shell_state.get("shell") if narrow_shell_state else None
        desktop_shell_ok = (
            settings_shell_scroll is not None
            and settings_shell_scroll["shellOverflowX"] == "hidden"
            and settings_shell_scroll["shellOverflowY"] == "hidden"
            and settings_shell_scroll["workspaceOverflowX"] == "hidden"
            and settings_shell_scroll["workspaceOverflowY"] == "hidden"
            and settings_shell_scroll["mainOverflowY"] == "auto"
            and settings_shell_scroll["scrollable"]
            and settings_shell_scroll["after"]["scrollTop"] > 0
            and settings_shell_scroll["after"]["windowScrollY"] == 0
            and abs(
                settings_shell_scroll["after"]["topbarTop"]
                - settings_shell_scroll["before"]["topbarTop"]
            )
            <= 1
            and abs(
                settings_shell_scroll["after"]["sidebarTop"]
                - settings_shell_scroll["before"]["sidebarTop"]
            )
            <= 1
            and abs(
                settings_shell_scroll["after"]["mainTop"]
                - settings_shell_scroll["before"]["mainTop"]
            )
            <= 1
        )
        narrow_shell_ok = (
            narrow_shell is not None
            and narrow_shell["shellOverflowX"] == "visible"
            and narrow_shell["shellOverflowY"] == "visible"
            and narrow_shell["workspaceOverflowX"] == "visible"
            and narrow_shell["workspaceOverflowY"] == "visible"
            and narrow_shell["mainOverflowY"] == "visible"
            and narrow_shell["documentScrollable"] is True
        )
        shell_scroll_ok = desktop_shell_ok and narrow_shell_ok
        if not shell_scroll_ok:
            print(
                "shell scroll debug: "
                + json.dumps(
                    {
                        "desktop": settings_shell_scroll,
                        "narrow": narrow_shell,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("shell-main-scroll", shell_scroll_ok))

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

        def preview_size(width: int, height: int):
            marionette.script(
                """
                const frame = document.getElementById("responsive-preview");
                frame.style.width = `${arguments[0]}px`;
                frame.style.height = `${arguments[1]}px`;
                """,
                [width, height],
            )
            time.sleep(0.25)

        def preview_nav(text: str):
            marionette.wait_script(
                """
                const frame = document.getElementById("responsive-preview");
                const doc = frame?.contentDocument;
                if (!doc) return false;
                const button = Array.from(doc.querySelectorAll(".nav-item"))
                  .find((candidate) => candidate.textContent.includes(arguments[0]));
                if (!button) return false;
                button.click();
                return true;
                """,
                [text],
            )

        nav_states = []
        for width in (800, 740, 390, 380):
            preview_size(width, 720)
            nav_states.append(
                marionette.script(
                    """
                    const frame = document.getElementById("responsive-preview");
                    const doc = frame.contentDocument;
                    const win = frame.contentWindow;
                    const display = (selector) => {
                      const element = doc.querySelector(selector);
                      return element ? win.getComputedStyle(element).display : null;
                    };
                    const items = Array.from(doc.querySelectorAll(".nav-item")).map(
                      (element) => {
                        const rect = element.getBoundingClientRect();
                        return {
                          label: element.getAttribute("aria-label") || "",
                          title: element.getAttribute("title") || "",
                          width: rect.width,
                          height: rect.height,
                        };
                      }
                    );
                    return {
                      requested: arguments[0],
                      actual: win.innerWidth,
                      overflow:
                        Math.max(
                          doc.documentElement.scrollWidth,
                          doc.body.scrollWidth
                        ) >
                        win.innerWidth + 1,
                      brandCopy: display(".brand-copy"),
                      sidebarBrand: display(".sidebar-brand"),
                      topbarCrumb: display(".topbar-crumb"),
                      labels: Array.from(doc.querySelectorAll(".nav-label")).map(
                        (element) => win.getComputedStyle(element).display
                      ),
                      items,
                    };
                    """,
                    [width],
                )
            )
        nav_by_width = {state["requested"]: state for state in nav_states}

        def nav_items_ok(state):
            return len(state["items"]) == 6 and all(
                item["label"]
                and item["title"]
                and item["width"] > 0
                and item["height"] > 0
                for item in state["items"]
            )

        narrow_nav_ok = (
            all(
                abs(state["actual"] - state["requested"]) <= 1
                and not state["overflow"]
                and nav_items_ok(state)
                for state in nav_states
            )
            and nav_by_width[800]["brandCopy"] == "none"
            and nav_by_width[800]["sidebarBrand"] != "none"
            and nav_by_width[800]["topbarCrumb"] != "none"
            and all(value != "none" for value in nav_by_width[800]["labels"])
            and all(value == "none" for value in nav_by_width[740]["labels"])
            and all(
                item["width"] >= 43.5 and item["height"] >= 43.5
                for item in nav_by_width[740]["items"]
            )
            and nav_by_width[390]["brandCopy"] == "none"
            and nav_by_width[390]["sidebarBrand"] != "none"
            and nav_by_width[390]["topbarCrumb"] == "none"
            and all(value == "none" for value in nav_by_width[390]["labels"])
            and all(
                item["width"] >= 43.5 and item["height"] >= 43.5
                for item in nav_by_width[390]["items"]
            )
            and nav_by_width[380]["sidebarBrand"] == "none"
            and nav_by_width[380]["topbarCrumb"] == "none"
            and all(value == "none" for value in nav_by_width[380]["labels"])
            and all(
                item["width"] >= 43.5 and item["height"] >= 43.5
                for item in nav_by_width[380]["items"]
            )
        )
        if not narrow_nav_ok:
            print(
                "narrow nav debug: "
                + json.dumps(nav_states, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("narrow-nav-icons", narrow_nav_ok))

        preview_size(1200, 260)
        preview_nav("设置")
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc) &&
              doc.body?.innerText.includes("运行设置") &&
              Boolean(doc.getElementById("settings-log-level"));
            """,
            timeout=10,
        )
        time.sleep(0.3)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const main = doc.querySelector(".main");
            const trigger = doc.getElementById("settings-log-level");
            if (!main || !trigger) return false;
            for (let attempt = 0; attempt < 3; attempt += 1) {
              main.scrollTop += trigger.getBoundingClientRect().top - 200;
            }
            return true;
            """
        )
        time.sleep(0.15)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("settings-log-level");
            if (!trigger) return false;
            trigger.focus();
            trigger.click();
            return true;
            """
        )
        time.sleep(0.25)
        popover_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const trigger = doc.getElementById("settings-log-level");
            const popup = doc.querySelector(".select-popup");
            const listbox = doc.getElementById("settings-log-level-listbox");
            if (!trigger || !popup || !listbox) return null;
            const tr = trigger.getBoundingClientRect();
            const pr = popup.getBoundingClientRect();
            const mainRect = doc.querySelector(".main").getBoundingClientRect();
            const style = win.getComputedStyle(popup);
            return {
              expanded: trigger.getAttribute("aria-expanded"),
              above: popup.classList.contains("is-above"),
              triggerTop: tr.top,
              triggerBottom: tr.bottom,
              popupTop: pr.top,
              popupBottom: pr.bottom,
              popupHeight: pr.height,
              mainTop: mainRect.top,
              mainBottom: mainRect.bottom,
              viewportHeight: win.innerHeight,
              maxHeight: parseFloat(style.maxHeight),
              popupOverflowY: style.overflowY,
              listOverflowY: win.getComputedStyle(listbox).overflowY,
              listScrollHeight: listbox.scrollHeight,
              listClientHeight: listbox.clientHeight,
              optionCount: listbox.querySelectorAll('[role="option"]').length,
            };
            """
        )
        popover_padding = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("settings-log-level");
            const popup = doc.querySelector(".select-popup");
            const listbox = popup?.querySelector(".select-options");
            if (!trigger || !popup || !listbox) return null;
            const pr = popup.getBoundingClientRect();
            const target =
              doc.elementFromPoint(pr.left + pr.width / 2, pr.top + 1.5) || popup;
            target.dispatchEvent(
              new PointerEvent("pointerdown", {
                bubbles: true,
                cancelable: true,
                pointerType: "mouse",
                button: 0,
              })
            );
            target.dispatchEvent(
              new PointerEvent("pointerup", {
                bubbles: true,
                cancelable: true,
                pointerType: "mouse",
                button: 0,
              })
            );
            trigger.blur();
            listbox.scrollTop = listbox.scrollHeight;
            return {
              targetInside: popup.contains(target),
              scrollTop: listbox.scrollTop,
            };
            """
        )
        time.sleep(0.15)
        popover_still_open = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("settings-log-level");
            return {
              open:
                doc.getElementById("settings-log-level-listbox") !== null &&
                trigger?.getAttribute("aria-expanded") === "true",
              activeIsBody: doc.activeElement === doc.body,
            };
            """
        )
        popover_tab = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const trigger = doc.getElementById("settings-log-level");
            const popup = doc.querySelector(".select-popup");
            if (!trigger || !popup) return null;
            const selector =
              'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
            const candidates = Array.from(doc.querySelectorAll(selector)).filter(
              (element) =>
                element.tabIndex >= 0 &&
                element.getClientRects().length > 0 &&
                !popup.contains(element) &&
                element.getAttribute("aria-hidden") !== "true"
            );
            const index = candidates.indexOf(trigger);
            const expected = candidates[index + 1] || trigger;
            const event = new win.KeyboardEvent("keydown", {
              key: "Tab",
              bubbles: true,
              cancelable: true,
            });
            (doc.activeElement || doc.body).dispatchEvent(event);
            return {
              defaultPrevented: event.defaultPrevented,
              expectedTag: expected?.tagName || "",
              expectedId: expected?.id || "",
              activeTag: doc.activeElement?.tagName || "",
              activeId: doc.activeElement?.id || "",
              movedToExpected: doc.activeElement === expected,
            };
            """
        )
        time.sleep(0.15)
        popover_tab_after = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("settings-log-level");
            return {
              expanded: trigger?.getAttribute("aria-expanded"),
              popupGone:
                doc.getElementById("settings-log-level-listbox") === null,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("settings-log-level");
            if (!trigger) return false;
            trigger.focus();
            trigger.click();
            return true;
            """
        )
        time.sleep(0.2)
        popover_escape = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const trigger = doc.getElementById("settings-log-level");
            const popup = doc.querySelector(".select-popup");
            if (!trigger || !popup) return null;
            const target = popup.querySelector('[role="option"]') || trigger;
            target.focus();
            const event = new win.KeyboardEvent("keydown", {
              key: "Escape",
              bubbles: true,
              cancelable: true,
            });
            target.dispatchEvent(event);
            return {
              defaultPrevented: event.defaultPrevented,
              focusReturned: doc.activeElement === trigger,
            };
            """
        )
        time.sleep(0.15)
        popover_escape_after = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            return {
              expanded: doc
                .getElementById("settings-log-level")
                ?.getAttribute("aria-expanded"),
              popupGone:
                doc.getElementById("settings-log-level-listbox") === null,
            };
            """
        )
        popover_placement_ok = (
            popover_state is not None
            and popover_state["expanded"] == "true"
            and popover_state["above"] is True
            and popover_state["optionCount"] == 5
            and popover_state["popupBottom"]
            <= popover_state["triggerTop"] + 0.5
            and popover_state["popupTop"] >= popover_state["mainTop"] - 1
            and popover_state["popupBottom"]
            <= popover_state["viewportHeight"] + 0.5
            and 0 < popover_state["maxHeight"] < 320 * 0.9
            and popover_state["popupHeight"] <= popover_state["maxHeight"] + 1
            and popover_state["popupOverflowY"] == "hidden"
            and popover_state["listOverflowY"] in ("auto", "scroll")
            and popover_state["listScrollHeight"]
            > popover_state["listClientHeight"] + 1
            and popover_padding is not None
            and popover_padding["scrollTop"] > 0
            and popover_still_open is not None
            and popover_still_open["open"]
            and popover_tab is not None
            and popover_tab["defaultPrevented"]
            and popover_tab["movedToExpected"]
            and popover_tab_after["expanded"] == "false"
            and popover_tab_after["popupGone"]
            and popover_escape is not None
            and popover_escape["defaultPrevented"]
            and popover_escape["focusReturned"]
            and popover_escape_after["expanded"] == "false"
            and popover_escape_after["popupGone"]
        )
        if not popover_placement_ok:
            print(
                "popover debug: "
                + json.dumps(
                    {
                        "state": popover_state,
                        "padding": popover_padding,
                        "still_open": popover_still_open,
                        "tab": popover_tab,
                        "tab_after": popover_tab_after,
                        "escape": popover_escape,
                        "escape_after": popover_escape_after,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("popover-placement", popover_placement_ok))

        preview_size(1440, 900)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            frame.contentDocument.documentElement.setAttribute("dir", "rtl");
            """
        )
        preview_nav("概览")
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("运行概览")
            );
            """,
            timeout=10,
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.querySelector(".meter")
            );
            """,
            timeout=10,
        )
        time.sleep(0.35)
        rtl_meter = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const meter = doc.querySelector(".meter");
            const bar = doc.querySelector(".meter-bar");
            if (!meter || !bar) return null;
            const mr = meter.getBoundingClientRect();
            const br = bar.getBoundingClientRect();
            const style = win.getComputedStyle(bar);
            const parts = style.transformOrigin.trim().split(/\\s+/);
            let originX = parseFloat(parts[0] || "0");
            if (String(parts[0]).endsWith("%")) {
              originX = (originX / 100) * mr.width;
            }
            return {
              direction: win.getComputedStyle(doc.documentElement).direction,
              originX,
              meterWidth: mr.width,
              meterLeft: mr.left,
              meterRight: mr.right,
              barLeft: br.left,
              barRight: br.right,
              barWidth: br.width,
              transform: style.transform,
            };
            """
        )

        preview_nav("运行")
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const mode = doc?.querySelector('.segmented[aria-label="运行模式"]');
            const items = mode
              ? Array.from(mode.querySelectorAll(".segmented-item"))
              : [];
            return Boolean(doc) &&
              doc.body?.innerText.includes("运行时工作台") &&
              items.length === 3;
            """,
            timeout=10,
        )
        time.sleep(0.35)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const direct = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            )
              .find((item) => item.textContent.trim() === "direct");
            if (direct && !direct.disabled) direct.click();
            return Boolean(direct && !direct.disabled);
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            return active?.textContent.trim() === "direct" &&
              items.every((item) => !item.disabled);
            """,
            timeout=10,
        )
        time.sleep(0.25)
        rtl_segmented = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            const thumb = mode?.querySelector(".segmented-thumb");
            const active = items.find(
              (item) => item.getAttribute("aria-pressed") === "true"
            );
            if (!thumb || !active) return null;
            const ar = active.getBoundingClientRect();
            const tr = thumb.getBoundingClientRect();
            const matrix = new win.DOMMatrixReadOnly(
              win.getComputedStyle(thumb).transform
            );
            return {
              disabled: items.some((item) => item.disabled),
              active: active.textContent.trim(),
              activeIndex: items.indexOf(active),
              centerDiff: Math.abs(
                ar.left + ar.width / 2 - (tr.left + tr.width / 2)
              ),
              translateX: matrix.m41,
              thumbWidth: tr.width,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const global = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            )
              .find((item) => item.textContent.trim() === "global");
            if (global && !global.disabled) global.click();
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            return active?.textContent.trim() === "global" &&
              items.every((item) => !item.disabled);
            """,
            timeout=10,
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            if (!active) return false;
            active.focus();
            active.dispatchEvent(
              new win.KeyboardEvent("keydown", {
                key: "ArrowRight",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        rtl_arrow_right = marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            return active?.textContent.trim() === "rule" &&
              items.every((item) => !item.disabled);
            """,
            timeout=10,
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            if (!active) return false;
            active.focus();
            active.dispatchEvent(
              new win.KeyboardEvent("keydown", {
                key: "ArrowLeft",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        rtl_arrow_left = marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const active = mode?.querySelector(
              '.segmented-item[aria-pressed="true"]'
            );
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            return active?.textContent.trim() === "global" &&
              items.every((item) => !item.disabled);
            """,
            timeout=10,
        )
        time.sleep(0.25)
        rtl_segmented_after = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const mode = doc.querySelector('.segmented[aria-label="运行模式"]');
            const items = Array.from(
              mode?.querySelectorAll(".segmented-item") ?? []
            );
            const thumb = mode?.querySelector(".segmented-thumb");
            const active = items.find(
              (item) => item.getAttribute("aria-pressed") === "true"
            );
            if (!thumb || !active) return null;
            const ar = active.getBoundingClientRect();
            const tr = thumb.getBoundingClientRect();
            const matrix = new win.DOMMatrixReadOnly(
              win.getComputedStyle(thumb).transform
            );
            return {
              active: active.textContent.trim(),
              centerDiff: Math.abs(
                ar.left + ar.width / 2 - (tr.left + tr.width / 2)
              ),
              translateX: matrix.m41,
            };
            """
        )

        preview_nav("Profiles")
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("Profile 与订阅")
            );
            """,
            timeout=10,
        )
        time.sleep(0.3)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const button = Array.from(doc.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "导入订阅");
            if (button) button.click();
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc?.querySelector("dialog[open] .switch input:checked"));
            """,
            timeout=10,
        )
        time.sleep(0.35)
        switch_checked = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const input = doc.querySelector("dialog[open] .switch input:checked");
            if (!input) return null;
            const row = input.closest(".toggle-row");
            const track = row.querySelector(".switch-track");
            const thumb = row.querySelector(".switch-thumb");
            const tr = track.getBoundingClientRect();
            const hr = thumb.getBoundingClientRect();
            const matrix = new win.DOMMatrixReadOnly(
              win.getComputedStyle(thumb).transform
            );
            return {
              checked: input.checked,
              trackCenter: tr.left + tr.width / 2,
              thumbCenter: hr.left + hr.width / 2,
              translateX: matrix.m41,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const input = doc.querySelector("dialog[open] .switch input:checked");
            if (input) input.click();
            """
        )
        time.sleep(0.25)
        switch_unchecked = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const input = doc.querySelector(
              "dialog[open] .switch input:not(:checked)"
            );
            if (!input) return null;
            const row = input.closest(".toggle-row");
            const track = row.querySelector(".switch-track");
            const thumb = row.querySelector(".switch-thumb");
            const tr = track.getBoundingClientRect();
            const hr = thumb.getBoundingClientRect();
            const matrix = new win.DOMMatrixReadOnly(
              win.getComputedStyle(thumb).transform
            );
            return {
              checked: input.checked,
              trackCenter: tr.left + tr.width / 2,
              thumbCenter: hr.left + hr.width / 2,
              translateX: matrix.m41,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const input = doc.querySelector(
              "dialog[open] .switch input:not(:checked)"
            );
            if (input) input.click();
            """
        )
        time.sleep(0.25)
        switch_rechecked = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const input = doc.querySelector("dialog[open] .switch input:checked");
            if (!input) return null;
            const row = input.closest(".toggle-row");
            const track = row.querySelector(".switch-track");
            const thumb = row.querySelector(".switch-thumb");
            const tr = track.getBoundingClientRect();
            const hr = thumb.getBoundingClientRect();
            const matrix = new win.DOMMatrixReadOnly(
              win.getComputedStyle(thumb).transform
            );
            return {
              checked: input.checked,
              trackCenter: tr.left + tr.width / 2,
              thumbCenter: hr.left + hr.width / 2,
              translateX: matrix.m41,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const dialog = doc.querySelector("dialog[open]");
            const cancel = Array.from(dialog?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "取消");
            if (cancel) cancel.click();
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
        time.sleep(0.2)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const button = Array.from(doc.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "新建 profile");
            if (button) button.click();
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc?.querySelector("dialog[open]")) &&
              Boolean(doc.getElementById("profile-kind"));
            """,
            timeout=10,
        )
        time.sleep(0.35)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const trigger = doc.getElementById("profile-kind");
            if (!trigger) return false;
            trigger.focus();
            trigger.click();
            return true;
            """
        )
        time.sleep(0.2)
        rtl_select = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const trigger = doc.getElementById("profile-kind");
            const popup = doc.querySelector(".select-popup");
            const listbox = doc.getElementById("profile-kind-listbox");
            if (!trigger || !popup || !listbox) return null;
            const tr = trigger.getBoundingClientRect();
            const pr = popup.getBoundingClientRect();
            return {
              direction: win.getComputedStyle(doc.documentElement).direction,
              popupAlignsTrigger:
                Math.abs(pr.left - tr.left) <= 1.5 &&
                Math.abs(pr.right - tr.right) <= 1.5,
              popupInside:
                pr.left >= -0.5 && pr.right <= win.innerWidth + 0.5,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const trigger = doc.getElementById("profile-kind");
            if (!trigger) return false;
            trigger.dispatchEvent(
              new win.KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc) &&
              doc.getElementById("profile-kind-listbox") === null;
            """,
            timeout=10,
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const dialog = doc.querySelector("dialog[open]");
            const cancel = Array.from(dialog?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "取消");
            if (cancel) cancel.click();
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
        rtl_ok = (
            rtl_meter is not None
            and rtl_meter["direction"] == "rtl"
            and abs(rtl_meter["originX"] - rtl_meter["meterWidth"]) <= 1
            and abs(rtl_meter["barRight"] - rtl_meter["meterRight"]) <= 1
            and rtl_meter["barWidth"] < rtl_meter["meterWidth"]
            and rtl_meter["barLeft"] > rtl_meter["meterLeft"]
            and rtl_segmented is not None
            and not rtl_segmented["disabled"]
            and rtl_segmented["active"] == "direct"
            and rtl_segmented["activeIndex"] == 2
            and rtl_segmented["centerDiff"] <= 2
            and rtl_segmented["translateX"] < 0
            and rtl_arrow_right is True
            and rtl_arrow_left is True
            and rtl_segmented_after is not None
            and rtl_segmented_after["active"] == "global"
            and rtl_segmented_after["centerDiff"] <= 2
            and rtl_segmented_after["translateX"] < 0
            and all(
                state is not None
                and state["checked"] is expected_checked
                and (
                    state["thumbCenter"] < state["trackCenter"]
                    if expected_checked
                    else state["thumbCenter"] > state["trackCenter"]
                )
                and (
                    state["translateX"] < 0
                    if expected_checked
                    else abs(state["translateX"]) <= 0.5
                )
                for state, expected_checked in zip(
                    (switch_checked, switch_unchecked, switch_rechecked),
                    (True, False, True),
                )
            )
            and rtl_select is not None
            and rtl_select["direction"] == "rtl"
            and rtl_select["popupAlignsTrigger"]
            and rtl_select["popupInside"]
        )
        if not rtl_ok:
            print(
                "rtl debug: "
                + json.dumps(
                    {
                        "meter": rtl_meter,
                        "segmented": rtl_segmented,
                        "arrow_right": rtl_arrow_right,
                        "arrow_left": rtl_arrow_left,
                        "segmented_after": rtl_segmented_after,
                        "switch_checked": switch_checked,
                        "switch_unchecked": switch_unchecked,
                        "switch_rechecked": switch_rechecked,
                        "select": rtl_select,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("rtl-mirroring", rtl_ok))

        preview_size(1200, 320)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            frame.contentDocument.documentElement.removeAttribute("dir");
            """
        )
        time.sleep(0.2)
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const button = Array.from(doc.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "新建 profile");
            if (button) button.click();
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc?.querySelector("dialog[open]")) &&
              Boolean(doc.getElementById("profile-name"));
            """,
            timeout=10,
        )
        time.sleep(0.4)
        modal_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const dialog = doc.querySelector("dialog[open]");
            if (!dialog) return null;
            const head = dialog.querySelector(".dialog-head");
            const body = dialog.querySelector(".dialog-body");
            const foot = dialog.querySelector(".dialog-foot");
            const rect = (element) => {
              const value = element.getBoundingClientRect();
              return {
                top: value.top,
                bottom: value.bottom,
                left: value.left,
                right: value.right,
                width: value.width,
                height: value.height,
              };
            };
            const selector =
              'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
            const focusables = Array.from(dialog.querySelectorAll(selector)).filter(
              (element) =>
                element.tabIndex >= 0 &&
                element.getClientRects().length > 0 &&
                element.getAttribute("aria-hidden") !== "true" &&
                !element.hasAttribute("hidden")
            );
            const style = win.getComputedStyle(body);
            return {
              viewportHeight: win.innerHeight,
              dialog: rect(dialog),
              head: rect(head),
              body: rect(body),
              foot: rect(foot),
              bodyOverflowY: style.overflowY,
              bodyScrollHeight: body.scrollHeight,
              bodyClientHeight: body.clientHeight,
              focusCount: focusables.length,
              firstFocusable:
                focusables[0]?.id ||
                focusables[0]?.className ||
                focusables[0]?.tagName ||
                "",
              lastFocusableText:
                focusables[focusables.length - 1]?.textContent.trim() || "",
            };
            """
        )
        modal_scrolled = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const dialog = doc.querySelector("dialog[open]");
            if (!dialog) return null;
            const head = dialog.querySelector(".dialog-head");
            const body = dialog.querySelector(".dialog-body");
            const foot = dialog.querySelector(".dialog-foot");
            body.scrollTop = body.scrollHeight;
            const dialogRect = dialog.getBoundingClientRect();
            const headRect = head.getBoundingClientRect();
            const footRect = foot.getBoundingClientRect();
            return {
              scrollTop: body.scrollTop,
              headTop: headRect.top,
              headBottom: headRect.bottom,
              footTop: footRect.top,
              footBottom: footRect.bottom,
              dialogTop: dialogRect.top,
              dialogBottom: dialogRect.bottom,
            };
            """
        )
        modal_trap = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const dialog = doc.querySelector("dialog[open]");
            if (!dialog) return null;
            const selector =
              'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
            const focusables = Array.from(dialog.querySelectorAll(selector)).filter(
              (element) =>
                element.tabIndex >= 0 &&
                element.getClientRects().length > 0 &&
                element.getAttribute("aria-hidden") !== "true" &&
                !element.hasAttribute("hidden")
            );
            const first = focusables[0];
            const last = focusables[focusables.length - 1];
            if (!first || !last) return null;
            last.focus();
            const forward = new win.KeyboardEvent("keydown", {
              key: "Tab",
              bubbles: true,
              cancelable: true,
            });
            last.dispatchEvent(forward);
            const wrappedForward =
              doc.activeElement === first && forward.defaultPrevented;
            first.focus();
            const backward = new win.KeyboardEvent("keydown", {
              key: "Tab",
              bubbles: true,
              cancelable: true,
              shiftKey: true,
            });
            first.dispatchEvent(backward);
            const wrappedBackward =
              doc.activeElement === last && backward.defaultPrevented;
            return { wrappedForward, wrappedBackward };
            """
        )
        modal_scroll_focus_ok = (
            modal_state is not None
            and modal_state["dialog"]["top"] >= -0.5
            and modal_state["dialog"]["bottom"]
            <= modal_state["viewportHeight"] + 0.5
            and modal_state["head"]["height"] > 0
            and modal_state["foot"]["height"] > 0
            and modal_state["head"]["top"]
            >= modal_state["dialog"]["top"] - 0.5
            and modal_state["foot"]["bottom"]
            <= modal_state["dialog"]["bottom"] + 0.5
            and modal_state["bodyOverflowY"] in ("auto", "scroll")
            and modal_state["bodyScrollHeight"]
            > modal_state["bodyClientHeight"] + 1
            and modal_state["focusCount"] >= 3
            and modal_scrolled is not None
            and modal_scrolled["scrollTop"] > 0
            and abs(modal_scrolled["headTop"] - modal_state["head"]["top"]) <= 1
            and abs(modal_scrolled["headBottom"] - modal_state["head"]["bottom"])
            <= 1
            and abs(modal_scrolled["footTop"] - modal_state["foot"]["top"]) <= 1
            and abs(modal_scrolled["footBottom"] - modal_state["foot"]["bottom"])
            <= 1
            and abs(modal_scrolled["dialogTop"] - modal_state["dialog"]["top"])
            <= 1
            and abs(
                modal_scrolled["dialogBottom"] - modal_state["dialog"]["bottom"]
            )
            <= 1
            and modal_trap is not None
            and modal_trap["wrappedForward"]
            and modal_trap["wrappedBackward"]
        )
        if not modal_scroll_focus_ok:
            print(
                "modal scroll focus debug: "
                + json.dumps(
                    {
                        "state": modal_state,
                        "scrolled": modal_scrolled,
                        "trap": modal_trap,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
        checks.append(("modal-scroll-focus", modal_scroll_focus_ok))
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const dialog = doc.querySelector("dialog[open]");
            const cancel = Array.from(dialog?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "取消");
            if (cancel) cancel.click();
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
        preview_size(320, 720)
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
            const appearance = doc.querySelector(".login-theme .appearance-trigger");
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
              appearanceVisible:
                Boolean(appearance) &&
                appearance.getClientRects().length > 0 &&
                appearance.getAttribute("aria-label") === "外观",
              oldTogglesAbsent:
                doc.querySelector(".theme-toggle") === null &&
                doc.querySelector(".palette-toggle") === null &&
                doc.querySelector(".contrast-toggle") === null,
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
            and narrow_login_state["appearanceVisible"]
            and narrow_login_state["oldTogglesAbsent"]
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
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const trigger = frame?.contentDocument?.querySelector(
              ".login-theme .appearance-trigger"
            );
            if (!trigger) return false;
            trigger.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const popover = doc?.querySelector(".appearance-popover[role=dialog]");
            return Boolean(popover) &&
              frame.contentWindow.getComputedStyle(popover).visibility === "visible";
            """,
            timeout=5,
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const popover = frame?.contentDocument?.querySelector(
              ".appearance-popover[role=dialog]"
            );
            if (!popover) return false;
            return popover
              .getAnimations()
              .every((animation) => animation.playState === "finished");
            """,
            timeout=5,
        )
        narrow_login_popover_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const popover = doc.querySelector(".appearance-popover[role=dialog]");
            if (!popover) return null;
            const rect = popover.getBoundingClientRect();
            const segmentedItems = Array.from(
              popover.querySelectorAll(".segmented-item")
            );
            const reset = popover.querySelector('[data-action="appearance-reset"]');
            return {
              viewportWidth: win.innerWidth,
              viewportHeight: win.innerHeight,
              inViewport:
                rect.left >= -1 &&
                rect.top >= -1 &&
                rect.right <= win.innerWidth + 1 &&
                rect.bottom <= win.innerHeight + 1,
              noHorizontalOverflow:
                popover.scrollWidth <= popover.clientWidth + 1 &&
                Math.max(
                  doc.documentElement.scrollWidth,
                  doc.body.scrollWidth
                ) <= win.innerWidth + 1,
              minSegmentedHeight:
                segmentedItems.length > 0
                  ? Math.min(
                      ...segmentedItems.map(
                        (item) => item.getBoundingClientRect().height
                      )
                    )
                  : null,
              resetHeight: reset
                ? reset.getBoundingClientRect().height
                : null,
            };
            """
        )
        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const win = frame?.contentWindow;
            if (!doc || !win) return false;
            const target = doc.activeElement || doc.body;
            target.dispatchEvent(
              new win.KeyboardEvent("keydown", {
                key: "Escape",
                bubbles: true,
                cancelable: true,
              })
            );
            return true;
            """
        )
        narrow_login_popover_closed = marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            if (!doc) return false;
            const trigger = doc.querySelector(".login-theme .appearance-trigger");
            return !doc.querySelector(".appearance-popover") &&
              Boolean(trigger) &&
              trigger.getAttribute("aria-expanded") === "false" &&
              doc.activeElement === trigger;
            """,
            timeout=5,
        )
        checks.append(
            (
                "narrow-login-appearance",
                narrow_login_popover_state is not None
                and narrow_login_popover_state["inViewport"]
                and narrow_login_popover_state["noHorizontalOverflow"]
                and narrow_login_popover_state["minSegmentedHeight"] is not None
                and narrow_login_popover_state["minSegmentedHeight"] >= 43.5
                and narrow_login_popover_state["resetHeight"] is not None
                and narrow_login_popover_state["resetHeight"] >= 43.5
                and narrow_login_popover_closed is True,
            )
        )
        if not checks[-1][1]:
            print(
                "narrow login appearance debug: "
                + json.dumps(
                    {
                        "state": narrow_login_popover_state,
                        "closed": narrow_login_popover_closed,
                    },
                    ensure_ascii=False,
                ),
                file=sys.stderr,
            )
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
                    const refresh = Array.from(
                      document.querySelectorAll(".page-header .btn-secondary")
                    ).find((button) => button.textContent.trim() === "刷新会话");
                    return text.includes("当前设备") &&
                      text.includes("设备会话") &&
                      text.includes("修改密码") &&
                      Boolean(refresh) &&
                      refresh.getClientRects().length > 0;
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
        ip_info_fixture.stop()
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
