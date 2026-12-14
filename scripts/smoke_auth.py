"""Create or reuse a RelayDeck HTTP session for smoke tests."""

import json
import urllib.error
import urllib.request


DEFAULT_PASSWORD = "-".join(["relaydeck", "smoke", "test", "2026"])


def _post(port: int, path: str, body: dict) -> dict:
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=json.dumps(body).encode(),
        method="POST",
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=20) as response:
        return json.loads(response.read())


def ensure_session(
    port: int,
    device_name: str = "smoke test",
    password: str = DEFAULT_PASSWORD,
) -> str:
    try:
        result = _post(
            port,
            "/api/v1/auth/setup",
            {"password": password, "device_name": device_name},
        )
    except urllib.error.HTTPError as error:
        if error.code != 409:
            detail = error.read().decode(errors="replace")
            raise RuntimeError(f"auth setup failed: HTTP {error.code}: {detail}") from error
        result = _post(
            port,
            "/api/v1/auth/login",
            {"password": password, "device_name": device_name},
        )
    return result["token"]
