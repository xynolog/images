#!/usr/bin/env python3
"""How long the Archivist takes from its start until its health check answers.

    measure.py --archivist NAME=PROGRAM ... --work DIRECTORY --out RESULTS.json
               --log RESOURCESxEVENTS ... [--runs N] [--states settled,cold,copied,cloned]
               [--starts-alone]

It makes up a log of so many resources with so many events each, starts the
real Archivist on it against a stand-in for its issuer and gateway, and times
each part of the start by the lines the Archivist logs. Nothing of anybody's
knowledge base is read.

The states a start finds the log in:
  settled  every page is on the disk, and in memory
  cold     every page is on the disk, and none is in memory
  copied   the files were just written by a copy, and nothing flushed them
  cloned   the same, by a git clone
"""

import argparse
import hashlib
import itertools
import json
import os
import random
import shutil
import signal
import statistics
import subprocess
import threading
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

DOMAIN = "example.github.io:start-time"
RESOURCE = "https://example.github.io/start-time"
KB = f"did:web:{DOMAIN}"
ALICE = {"@type": "Person", "@id": f"{KB}:users:alice"}
EVENTS_PER_FILE = 10_000
LONGEST_START = 3600


class StandIn(BaseHTTPRequestHandler):
    """The issuer and the gateway, as far as a start asks them anything."""

    protocol_version = "HTTP/1.1"
    keys = {"keys": []}

    def log_message(self, *_):
        pass

    def answer(self, body, status=200):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        origin = f"http://{self.headers['host']}"
        path = self.path.split("?")[0]
        if path == "/.well-known/openid-configuration":
            self.answer({"issuer": origin, "token_endpoint": f"{origin}/token", "jwks_uri": f"{origin}/keys"})
        elif path == "/.well-known/oauth-protected-resource":
            self.answer({"resource": RESOURCE, "authorization_servers": [origin], "bearer_methods_supported": ["header"]})
        elif path == "/api/users/me":
            self.answer({"did": f"{KB}:agents:archivist", "email": None, "name": None, "image": None, "domain": DOMAIN})
        elif path == "/keys":
            self.answer(self.keys)
        else:
            self.send_error(404)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        if self.path == "/token":
            self.answer({"access_token": "a-token", "token_type": "Bearer", "expires_in": 86400})
        elif self.path == "/bus/subscribe":
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.send_header("connection", "close")
            self.end_headers()
            try:
                while True:
                    self.wfile.write(b"event: ping\ndata: {}\n\n")
                    self.wfile.flush()
                    time.sleep(5)
            except OSError:
                pass
        else:
            self.answer({"accepted": True}, 202)


def shard(key):
    """archivist/record/src/shard.rs, for a key of ASCII."""
    value = 0
    for unit in key.encode("ascii"):
        value = (value * 31 + unit) & 0xFFFFFFFF
    signed = value - (1 << 32) if value & 0x80000000 else value
    digits = f"{abs(signed) % 65536:04x}"
    return f"{digits[:2]}/{digits[2:]}"


def an_id(chance):
    return f"{chance.getrandbits(128):032x}"


def stored(chance, sequence, kind, resource, payload):
    event = {
        "type": kind,
        "userId": ALICE["@id"],
        "version": 1,
        "payload": payload,
        "id": an_id(chance),
        "timestamp": "2026-12-25T12:00:00.000Z",
        "metadata": {"sequenceNumber": sequence},
    }
    if resource:
        event["resourceId"] = resource
    return json.dumps(event, separators=(",", ":"))


def place_of(resource):
    return f"documents/{resource[:2]}/{resource}.txt"


def text_of(resource):
    return f"A made-up text, {resource}.\n" * 20


def events_of(chance, resource, events):
    yield stored(chance, 1, "yield:created", resource, {
        "name": f"A made-up text, {resource[:8]}",
        "format": "text/plain",
        "contentChecksum": hashlib.sha256(text_of(resource).encode()).hexdigest(),
        "contentByteSize": len(text_of(resource)),
        "storageUri": f"file://{place_of(resource)}",
        "generator": ALICE,
        "creator": ALICE,
        "wasAttributedTo": [ALICE],
    })
    for sequence in range(2, events + 1):
        start = chance.randrange(100_000)
        yield stored(chance, sequence, "mark:added", resource, {
            "annotation": {
                "@context": "http://www.w3.org/ns/anno.jsonld",
                "type": "Annotation",
                "id": an_id(chance),
                "motivation": "commenting",
                "target": {
                    "type": "SpecificResource",
                    "source": resource,
                    "selector": [
                        {"type": "TextPositionSelector", "start": start, "end": start + 24},
                        {"type": "TextQuoteSelector", "exact": "twenty-four made-up ones", "prefix": "what is before it, some thirty", "suffix": "what is after it, thirty again"},
                    ],
                },
                "body": {"type": "TextualBody", "value": "A comment of about the length somebody might write on a passage.", "purpose": "commenting", "format": "text/plain"},
                "creator": ALICE,
                "generator": ALICE,
                "created": "2026-12-25T12:00:00.000Z",
            },
        })


def make_log(root, resources, events):
    chance = random.Random(resources * 1_000_003 + events)
    settings = root / ".xynolog"
    settings.mkdir(parents=True)
    (settings / "config.yaml").write_text(
        f"project:\n  name: start-time\ngit:\n  sync: false\nsite:\n  domain: {DOMAIN}\n  siteName: Start time\n"
    )
    for _ in range(resources):
        resource = an_id(chance)
        directory = settings / "events" / shard(resource) / resource
        directory.mkdir(parents=True)
        file = root / place_of(resource)
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text_of(resource))
        lines = list(events_of(chance, resource, events))
        for number, first in enumerate(range(0, len(lines), EVENTS_PER_FILE), start=1):
            (directory / f"events-{number:06}.jsonl").write_text("\n".join(lines[first:first + EVENTS_PER_FILE]) + "\n")


def flushed(root):
    """The files and the directories the Archivist flushes as it starts."""
    files, directories = [], {root, root / ".xynolog"}
    for base in ("events", "vocabulary", "principals"):
        for at, _, names in os.walk(root / ".xynolog" / base):
            directories.add(Path(at))
            files.extend(Path(at) / name for name in names)
    return files, sorted(directories)


def flush(path):
    handle = os.open(path, os.O_RDONLY)
    try:
        os.fsync(handle)
    finally:
        os.close(handle)


def timed(paths, threads=1):
    began = time.monotonic()
    if threads == 1:
        for path in paths:
            flush(path)
    else:
        with ThreadPoolExecutor(threads) as pool:
            list(pool.map(flush, paths, chunksize=64))
    return time.monotonic() - began


def one_flush(work):
    """What one flush costs here, in milliseconds: of a small file just written, and of one with nothing to write."""
    place = work / "flushes"
    place.mkdir()
    written, clean, directory = [], [], []
    for number in range(300):
        path = place / str(number)
        path.write_bytes(b"x" * 4096)
        for kind, target in ((written, path), (clean, path), (directory, place)):
            began = time.monotonic()
            flush(target)
            kind.append((time.monotonic() - began) * 1000)
    shutil.rmtree(place)
    return {
        name: {"median": round(statistics.median(took), 3), "p95": round(sorted(took)[int(len(took) * 0.95)], 3), "mean": round(statistics.mean(took), 3)}
        for name, took in (("a file just written", written), ("a file with nothing to write", clean), ("a directory", directory))
    }


def settle():
    subprocess.run(["sync"], check=True)


def forget():
    settle()
    subprocess.run(["sudo", "sh", "-c", "echo 3 > /proc/sys/vm/drop_caches"], check=True)


def stand_in():
    """The stand-in, answering; its origin."""
    server = ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def start(program, work, root, state, port, gateway, under=(), while_healthy=lambda: None):
    """Start the Archivist, wait until it is healthy, stop it, and say when it said what."""
    for directory in (state, work / "anchored-text"):
        directory.mkdir(parents=True, exist_ok=True)
    document = work / "archivist.json"
    document.write_text(json.dumps({
        "gatewayUrl": gateway,
        "identity": {"issuer": gateway},
        "root": str(root),
        "stateHome": str(state),
        "anchoredTextDir": str(work / "anchored-text"),
        "engines": {"jobs": {}, "actors": {}},
        "port": port,
        "skipRebuild": False,
        "staging": {"flushMs": 250, "maxWaitMs": 2000},
        "logLevel": "info",
        "logFormat": "json",
    }))
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=5)
        raise SystemExit(f"Something answers on port {port} already")
    except OSError:
        pass
    said, lines = {}, []
    began = time.monotonic()
    process = subprocess.Popen(
        [*under, program, "--config", str(document)],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        env={**os.environ, "XYNOLOG_OIDC_CLIENT_ID": "archivist", "XYNOLOG_OIDC_CLIENT_SECRET": "made-up"},
    )

    def listen():
        for line in process.stdout:
            at = time.monotonic() - began
            lines.append(line.rstrip())
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            said.setdefault(entry.get("message") or entry.get("msg"), (at, entry))

    listener = threading.Thread(target=listen, daemon=True)
    listener.start()
    healthy = None
    while process.poll() is None and time.monotonic() - began < LONGEST_START:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=5) as answer:
                if answer.status == 200:
                    healthy = time.monotonic() - began
                    break
        except OSError:
            time.sleep(0.01)
    if healthy is not None:
        while_healthy()
    # strace lets what it runs go on without it, so the Archivist is stopped, and strace ends after it.
    archivist = process.pid
    if under:
        archivist = int(subprocess.run(["pgrep", "-P", str(process.pid)], check=True, capture_output=True, text=True).stdout.split()[0])
    os.kill(archivist, signal.SIGTERM)
    process.wait(60)
    listener.join(5)
    if healthy is None:
        raise SystemExit("The Archivist did not become healthy:\n" + "\n".join(lines[-40:]))
    return healthy, said, lines


def parts(healthy, said, lines, resources):
    """The start's parts, in seconds, once it is sure that the whole log was read as a real one."""
    def at(message):
        if message not in said:
            raise SystemExit(f"The Archivist never logged {message!r}:\n" + "\n".join(lines[:40]))
        return said[message]

    confirmed, _ = at("Gateway confirmed")
    rebuilding, _ = at("Rebuilding materialized views from the event log")
    rebuilt, views = at("Views rebuilt")
    text = json.dumps(views)
    told = {name: _found(views, name) for name in ("views", "failed")}
    if told != {"views": resources, "failed": 0}:
        raise SystemExit(f"The log was not read as a real one, of {resources} resources: {text}")
    odd = [line for line in lines if "not an event" in line or "not replayed" in line or "is not a shard" in line]
    if odd:
        raise SystemExit("The log holds what is no event:\n" + "\n".join(odd[:10]))
    measured = said.get("Parts of the rebuild", (0, {}))[1]
    return {
        **{name: measured[name] for name in ("seconds", "megabytes") if name in measured},
        "healthy": round(healthy, 3),
        "until the gateway is confirmed": round(confirmed, 3),
        "flush": round(rebuilding - confirmed, 3),
        "rebuild": round(rebuilt - rebuilding, 3),
        "after it": round(healthy - rebuilt, 3),
    }


def _found(entry, name):
    if isinstance(entry, dict):
        if name in entry:
            return entry[name]
        for value in entry.values():
            found = _found(value, name)
            if found is not None:
                return found
    return None


def measure(args, resources, events, gateway):
    work = args.work / f"{resources}x{events}"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    root, state = work / "kb", work / "state"
    make_log(root, resources, events)
    # The first start adds the vocabulary a knowledge base begins with.
    start(next(iter(args.archivist.values())), work, root, state, args.port, gateway)
    files, directories = flushed(root)
    found = {
        "resources": resources,
        "events": resources * events,
        "files": len(files),
        "directories": len(directories),
        "megabytes": round(sum(path.stat().st_size for path in files) / 1e6, 1),
        "starts": [],
    }
    print(json.dumps({key: value for key, value in found.items() if key != "starts"}), flush=True)
    if "cloned" in args.states:
        for command in (["init", "--quiet"], ["add", "--all"], ["-c", "user.name=x", "-c", "user.email=x@example.org", "-c", "commit.gpgsign=false", "commit", "--quiet", "--message", "A made-up log"]):
            subprocess.run(["git", "-C", str(root), *command], check=True)

    def fresh(kind):
        copy = work / "copy"
        shutil.rmtree(copy, ignore_errors=True)
        shutil.rmtree(work / "copy-state", ignore_errors=True)
        settle()
        began = time.monotonic()
        if kind == "copied":
            copy.mkdir()
            subprocess.run(["cp", "-r", str(root / ".xynolog"), str(root / "documents"), str(copy)], check=True)
        else:
            subprocess.run(["git", "clone", "--quiet", "--no-hardlinks", str(root), str(copy)], check=True)
        return copy, time.monotonic() - began

    def record(name, kind, took, wrote=None):
        row = {"archivist": name, "state": kind, **took, **({"writing the files": round(wrote, 3)} if wrote is not None else {})}
        found["starts"].append(row)
        print(json.dumps(row), flush=True)

    for _ in range(args.runs):
        for kind, (name, program) in itertools.product(args.states, args.archivist.items()):
            if kind in ("copied", "cloned"):
                copy, wrote = fresh(kind)
                outcome = start(program, work, copy, work / "copy-state", args.port, gateway)
                record(name, kind, parts(*outcome, resources), wrote)
            else:
                {"settled": settle, "cold": forget}[kind]()
                record(name, kind, parts(*start(program, work, root, state, args.port, gateway), resources))
    if args.starts_alone:
        shutil.rmtree(work, ignore_errors=True)
        return found

    # What the flushes alone cost, by one thread as the Archivist does them and by several.
    found["flushes alone"] = []
    for kind in [kind for kind in ("settled", "copied") if kind in args.states]:
        for threads in args.threads:
            if kind == "settled":
                settle()
                tree = root
            else:
                tree, _ = fresh("copied")
            files, directories = flushed(tree)
            row = {"state": kind, "threads": threads, "files": round(timed(files, threads), 3), "directories": round(timed(directories, threads), 3)}
            found["flushes alone"].append(row)
            print(json.dumps(row), flush=True)
    fresh("copied")
    began = time.monotonic()
    settle()
    found["one sync of the whole system after a copy"] = round(time.monotonic() - began, 3)
    began = time.monotonic()
    for path in flushed(root)[0]:
        path.stat()
    found["finding every file and its size"] = round(time.monotonic() - began, 3)

    if shutil.which("strace"):
        counts = work / "flushes.txt"
        settle()
        start(next(iter(args.archivist.values())), work, root, state, args.port, gateway, ("strace", "-f", "-c", "-e", "trace=fsync,fdatasync", "-o", str(counts)))
        found["flushes counted"] = {
            line.split()[-1]: int(line.split()[3]) for line in counts.read_text().splitlines() if line.strip().endswith(("fsync", "fdatasync"))
        }
        print(json.dumps(found["flushes counted"]), flush=True)
    shutil.rmtree(work, ignore_errors=True)
    return found


def table(results):
    """The medians, as a Markdown table."""
    rows = [
        "| Resources | Events | Files | Directories | MB | State | Archivist | Healthy after, s | Flush, s | Rebuild, s | The rest, s |",
        "|---:|---:|---:|---:|---:|---|---|---:|---:|---:|---:|",
    ]
    for log in results["logs"]:
        for kind, name in dict.fromkeys((row["state"], row["archivist"]) for row in log["starts"]):
            starts = [row for row in log["starts"] if (row["state"], row["archivist"]) == (kind, name)]
            middle = {key: statistics.median(row[key] for row in starts) for key in ("healthy", "flush", "rebuild")}
            rest = middle["healthy"] - middle["flush"] - middle["rebuild"]
            most = max(row["healthy"] for row in starts)
            rows.append(
                f"| {log['resources']:,} | {log['events']:,} | {log['files']:,} | {log['directories']:,} | {log['megabytes']:,} | {kind} | {name} "
                f"| {middle['healthy']:.2f} (most {most:.2f}) | {middle['flush']:.2f} | {middle['rebuild']:.2f} | {rest:.2f} |"
            )
    return "\n".join(rows + parts_table(results))


def parts_table(results):
    """The medians of the rebuild's parts, as another Markdown table, where they were timed."""
    columns = {}
    for log in results["logs"]:
        for row in log["starts"]:
            if "seconds" in row:
                shown = {**row["seconds"], "the rebuild": row["rebuild"], **{f"MB {name}": much for name, much in row["megabytes"].items()}}
                columns.setdefault(f"{log['resources']:,} of {log['events'] // log['resources']}, {row['state']}", []).append(shown)
    if not columns:
        return []
    names = list(next(iter(columns.values()))[0])
    return [
        "",
        "| Seconds | " + " | ".join(columns) + " |",
        "|---|" + "---:|" * len(columns),
        *(f"| {name} | " + " | ".join(f"{statistics.median(row[name] for row in rows):,.2f}" for rows in columns.values()) + " |" for name in names),
    ]


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True, metavar="NAME=PROGRAM")
    asked.add_argument("--starts-alone", action="store_true")
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--out", type=Path, required=True)
    asked.add_argument("--log", action="append", required=True, metavar="RESOURCESxEVENTS")
    asked.add_argument("--runs", type=int, default=3)
    asked.add_argument("--states", type=lambda names: names.split(","), default=["settled", "cold", "copied", "cloned"])
    asked.add_argument("--threads", type=lambda counts: [int(count) for count in counts.split(",")], default=[1, 8, 32])
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    args.archivist = dict(named.split("=", 1) for named in args.archivist)
    args.work.mkdir(parents=True, exist_ok=True)

    gateway = stand_in()
    results = {"one flush, ms": one_flush(args.work), "logs": []}
    print(json.dumps(results["one flush, ms"]), flush=True)
    for log in args.log:
        resources, events = (int(part) for part in log.split("x"))
        results["logs"].append(measure(args, resources, events, gateway))
        args.out.write_text(json.dumps(results, indent=1))
    print(table(results))


if __name__ == "__main__":
    main()
