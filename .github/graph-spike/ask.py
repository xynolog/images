"""Scratch for the graph spike, deleted with it: one HTTP request, printed with the server's whole answer.

Every request is printed with `>>>` and every answer with `<<<`, under a line
`===== <label>` that names the probe. No answer stops a run: a refusal is
printed like any other answer, and a connection that gives no HTTP answer
is printed as that. A login is handed apart from the headers that are
printed, and is put on the request after they are: it is printed only as
`Authorization: <redacted>`.
"""

from __future__ import annotations

import http.client
import json
import time
import traceback
import urllib.error
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass, field


@dataclass
class Answer:
    status: int | None
    headers: dict[str, str] = field(default_factory=dict)
    body: bytes = b""

    def json(self) -> object:
        try:
            return json.loads(self.body)
        except ValueError:
            return None


def _print_body(raw: bytes) -> None:
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        print(f"<<< body: {len(raw)} bytes, not UTF-8; the first 512 as hex:")
        print("<<< " + raw[:512].hex(" "))
        return
    print(f"<<< body ({len(raw)} bytes):")
    print(text)


def ask(label: str, method: str, url: str, body: object = None, headers: dict[str, str] | None = None, quiet: bool = False, login: str | None = None) -> Answer:
    sent = dict(headers or {})
    data = None
    if body is not None:
        data = json.dumps(body, ensure_ascii=False).encode()
        sent.setdefault("Content-Type", "application/json")
    if not quiet:
        print(f"\n===== {label}")
        print(f">>> {method} {url}")
        if login is not None:
            print(">>> Authorization: <redacted>")
        for name, value in sent.items():
            print(f">>> {name}: {value}")
        if data is not None:
            print(f">>> {data.decode()}")
    request = urllib.request.Request(url, data=data, method=method, headers=sent)
    if login is not None:
        request.add_header("Authorization", login)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            status, reason, answered, raw = response.status, response.reason, response.headers, response.read()
    except urllib.error.HTTPError as error:
        status, reason, answered, raw = error.code, error.reason, error.headers, error.read()
    except (urllib.error.URLError, http.client.HTTPException, OSError) as error:
        if not quiet:
            print(f"<<< no HTTP answer: {error!r}", flush=True)
        return Answer(None)
    if not quiet:
        print(f"<<< {status} {reason}")
        for name, value in answered.items():
            print(f"<<< {name}: {value}")
        _print_body(raw)
        print(flush=True)
    return Answer(status, {name.lower(): value for name, value in answered.items()}, raw)


def wait_until(label: str, ready: Callable[[], bool], seconds: int) -> bool:
    started = time.monotonic()
    while time.monotonic() - started < seconds:
        if ready():
            print(f"READY {label} after {time.monotonic() - started:.0f}s", flush=True)
            return True
        time.sleep(2)
    print(f"NOT READY {label} within {seconds}s", flush=True)
    return False


def section(name: str, run: Callable[[], None]) -> None:
    """One part of a spike: a bug in it is printed, and the next part still runs."""
    print(f"\n\n######## {name}", flush=True)
    try:
        run()
    except Exception:
        print(f"SECTION CRASHED {name}")
        traceback.print_exc()


def result(name: str, verdict: str, detail: object = "") -> None:
    """A line the findings quote: `RESULT | <name> | <verdict> | <detail>`."""
    print(f"RESULT | {name} | {verdict} | {json.dumps(detail, ensure_ascii=False) if not isinstance(detail, str) else detail}", flush=True)
