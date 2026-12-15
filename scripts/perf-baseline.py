#!/usr/bin/env python3
"""Measure the P3 daemon/render budgets on a local machine."""

import argparse
import http.client
import json
import math
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from smoke_auth import ensure_session


BUDGETS = {
    "cold_start_p95_ms": 2000.0,
    "idle_rss_mib": 100.0,
    "status_p95_ms": 50.0,
    "render_10mib_ms": 500.0,
}


def wait_health(port: int, timeout: float = 20.0) -> float:
    started = time.monotonic()
    deadline = started + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz", timeout=0.5) as response:
                if response.status == 200:
                    return (time.monotonic() - started) * 1000.0
        except Exception:
            time.sleep(0.01)
    raise RuntimeError(f"daemon did not become healthy on port {port}")


def token_for(port: int) -> str:
    return ensure_session(port, "perf baseline")


def api_json(port: int, token: str, method: str, path: str, body=None):
    payload = None
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        payload = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}", data=payload, method=method, headers=headers
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.loads(response.read())


def start_daemon(daemon: str, home: Path, port: int):
    log = open(home / "daemon.log", "wb")
    process = subprocess.Popen(
        [daemon, "--home", str(home), "daemon", "--web-dist", "apps/web/dist"],
        stdout=log,
        stderr=log,
    )
    try:
        started = wait_health(port)
    except Exception:
        process.terminate()
        raise
    return process, log, started


def stop_daemon(process, log):
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
    log.close()


def rss_mib(pid: int) -> float:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1]) / 1024.0
    raise RuntimeError("VmRSS not found")


def percentile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    index = max(0, math.ceil(fraction * len(ordered)) - 1)
    return ordered[index]


def status_latencies(port: int, token: str, count: int = 100) -> list[float]:
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    values = []
    try:
        for _ in range(count):
            started = time.perf_counter()
            connection.request("GET", "/api/v1/status", headers={"Authorization": f"Bearer {token}"})
            response = connection.getresponse()
            response.read()
            if response.status != 200:
                raise RuntimeError(f"status returned {response.status}")
            values.append((time.perf_counter() - started) * 1000.0)
    finally:
        connection.close()
    return values


def render_latency(example: Path) -> tuple[float, int, int]:
    output = subprocess.run(
        [str(example)], check=True, text=True, capture_output=True
    ).stdout.strip()
    fields = dict(item.split("=", 1) for item in output.split())
    return float(fields["render_10mib_ms"]), int(fields["input_bytes"]), int(fields["output_bytes"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", default="target/release/relaydeck")
    parser.add_argument("--cli", default="target/release/relaydeck")
    parser.add_argument("--render-example", default="target/release/examples/render_bench")
    parser.add_argument("--port", type=int, default=6170, help="must match the daemon web.port")
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    for path in (args.daemon, args.cli, args.render_example):
        if not Path(path).is_file():
            raise SystemExit(f"missing {path}; build release binaries first")

    cold_starts = []
    for _ in range(args.repeats):
        home = Path(tempfile.mkdtemp(prefix="relaydeck-perf-"))
        try:
            process, log, started = start_daemon(args.daemon, home, args.port)
            stop_daemon(process, log)
            cold_starts.append(started)
        finally:
            shutil.rmtree(home, ignore_errors=True)

    home = Path(tempfile.mkdtemp(prefix="relaydeck-perf-"))
    process = None
    log = None
    try:
        process, log, _ = start_daemon(args.daemon, home, args.port)
        token = token_for(args.port)
        config = api_json(args.port, token, "GET", "/api/v1/config")
        config["core"]["kind"] = "fake"
        config["core"]["auto_start"] = False
        api_json(args.port, token, "PUT", "/api/v1/config", config)
        profile = api_json(
            args.port,
            token,
            "POST",
            "/api/v1/profiles",
            {
                "name": "perf-core",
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
        api_json(
            args.port,
            token,
            "POST",
            f"/api/v1/profiles/{profile['id']}/select",
            {},
        )
        api_json(args.port, token, "POST", "/api/v1/core/start", {})
        time.sleep(10)
        rss = rss_mib(process.pid)
        latencies = status_latencies(args.port, token)
    finally:
        if process:
            stop_daemon(process, log)
        shutil.rmtree(home, ignore_errors=True)

    render_ms, input_bytes, output_bytes = render_latency(Path(args.render_example))
    results = {
        "cold_start_ms": cold_starts,
        "cold_start_p95_ms": percentile(cold_starts, 0.95),
        "idle_rss_mib": rss,
        "status_p50_ms": percentile(latencies, 0.50),
        "status_p95_ms": percentile(latencies, 0.95),
        "render_10mib_ms": render_ms,
        "render_input_bytes": input_bytes,
        "render_output_bytes": output_bytes,
    }
    failed = []
    for key, budget in BUDGETS.items():
        if results[key] > budget:
            failed.append(key)
    if args.json:
        print(json.dumps({"results": results, "budgets": BUDGETS, "failed": failed}, indent=2))
    else:
        print(f"cold_start_ms={results['cold_start_ms']}")
        print(f"cold_start_p95_ms={results['cold_start_p95_ms']:.2f} budget<=2000")
        print(f"idle_rss_mib={results['idle_rss_mib']:.2f} budget<=100")
        print(f"status_p50_ms={results['status_p50_ms']:.3f}")
        print(f"status_p95_ms={results['status_p95_ms']:.3f} budget<=50")
        print(f"render_10mib_ms={results['render_10mib_ms']:.2f} budget<=500")
        print(f"render_input_bytes={results['render_input_bytes']}")
    if failed:
        raise SystemExit(f"budget exceeded: {', '.join(failed)}")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"perf baseline failed: {error}", file=sys.stderr)
        raise
