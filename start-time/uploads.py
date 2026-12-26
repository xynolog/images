#!/usr/bin/env python3
"""How many uploads a second the Archivist takes, and how long the longest waits.

    uploads.py --archivist NAME=PROGRAM ... --work DIRECTORY --out RESULTS.json
               [--at-once 1,8,32] [--uploads N] [--runs N]

Each upload is a new resource of one small file, sent as the gateway sends a
person's on. Each run is on a new knowledge base, and the programs take turns.
"""

import argparse
import base64
import http.client
import json
import shutil
import statistics
import subprocess
import threading
import time
import uuid
from pathlib import Path

from measure import ALICE, RESOURCE, StandIn, make_log, one_flush, settle, stand_in, start


def encoded(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def service_token(work, issuer):
    """A token of the stand-in's for one of the knowledge base's services."""
    key = work / "issuer.key"
    subprocess.run(["openssl", "genrsa", "-out", str(key), "2048"], check=True, capture_output=True)
    modulus = subprocess.run(["openssl", "rsa", "-in", str(key), "-noout", "-modulus"], check=True, capture_output=True, text=True).stdout
    number = bytes.fromhex(modulus.strip().split("=")[1])
    StandIn.keys = {"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "one", "n": encoded(number), "e": "AQAB"}]}
    now = int(time.time())
    claims = {"iss": issuer, "aud": RESOURCE, "iat": now, "exp": now + 86400, "sub": "gateway", "azp": "gateway", "roles": ["xynolog-service"], "kind": "agent"}
    said = ".".join(encoded(json.dumps(part).encode()) for part in ({"typ": "JWT", "alg": "RS256", "kid": "one"}, claims))
    signature = subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(key)], input=said.encode(), check=True, capture_output=True).stdout
    key.unlink()
    return f"{said}.{encoded(signature)}"


def upload(connection, token, number):
    boundary = uuid.uuid4().hex
    fields = {"name": f"Upload {number}", "format": "text/markdown", "storageUri": f"file://documents/notes/{number}.md"}
    text = f"# Upload {number}\n\n" + "A line of a small file, made up.\n" * 60
    body = "".join(f'--{boundary}\r\ncontent-disposition: form-data; name="{name}"\r\n\r\n{value}\r\n' for name, value in fields.items())
    body += f'--{boundary}\r\ncontent-disposition: form-data; name="file"; filename="upload"\r\ncontent-type: application/octet-stream\r\n\r\n{text}\r\n--{boundary}--\r\n'
    began = time.monotonic()
    connection.request("POST", "/resources", body.encode(), {
        "authorization": f"Bearer {token}",
        "content-type": f"multipart/form-data; boundary={boundary}",
        "Xynolog-Principal": ALICE["@id"],
        "Idempotency-Key": str(uuid.uuid4()),
    })
    answer = connection.getresponse()
    said = answer.read()
    if answer.status != 200:
        raise RuntimeError(f"Upload {number} was answered {answer.status}: {said[:300]!r}")
    return time.monotonic() - began


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("--archivist", action="append", required=True, metavar="NAME=PROGRAM")
    asked.add_argument("--work", type=Path, required=True)
    asked.add_argument("--out", type=Path, required=True)
    asked.add_argument("--at-once", type=lambda counts: [int(count) for count in counts.split(",")], default=[1, 8, 32])
    asked.add_argument("--uploads", type=int, default=640)
    asked.add_argument("--runs", type=int, default=3)
    asked.add_argument("--port", type=int, default=24103)
    args = asked.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    gateway = stand_in()
    token = service_token(args.work, gateway)
    results = {"one flush, ms": one_flush(args.work), "runs": []}
    print(json.dumps(results["one flush, ms"]), flush=True)

    def run(name, program, at_once):
        work = args.work / "uploads"
        shutil.rmtree(work, ignore_errors=True)
        root = work / "kb"
        make_log(root, 10, 5)
        settle()
        took, failed, began_and_ended = [], [], []

        def one_after_another(numbers):
            connection = http.client.HTTPConnection("127.0.0.1", args.port, timeout=300)
            try:
                for number in numbers:
                    took.append(upload(connection, token, number))
            except (OSError, RuntimeError, http.client.HTTPException) as why:
                failed.append(str(why))

        def everybody():
            upload(http.client.HTTPConnection("127.0.0.1", args.port, timeout=300), token, "first")
            senders = [threading.Thread(target=one_after_another, args=(range(sender, args.uploads, at_once),)) for sender in range(at_once)]
            began = time.monotonic()
            for sender in senders:
                sender.start()
            for sender in senders:
                sender.join()
            began_and_ended.append(time.monotonic() - began)

        start(program, work, root, work / "state", args.port, gateway, while_healthy=everybody)
        if failed or len(took) != args.uploads:
            raise SystemExit(f"{len(took)} of {args.uploads} uploads were taken: {failed[:3]}")
        took.sort()
        row = {
            "archivist": name, "at once": at_once, "a second": round(args.uploads / began_and_ended[0], 1),
            "median, ms": round(statistics.median(took) * 1000, 1), "p95, ms": round(took[int(len(took) * 0.95)] * 1000, 1), "longest, ms": round(took[-1] * 1000, 1),
        }
        results["runs"].append(row)
        print(json.dumps(row), flush=True)
        shutil.rmtree(work, ignore_errors=True)

    programs = [archivist.split("=", 1) for archivist in args.archivist]
    for at_once in args.at_once:
        for turn in range(args.runs):
            for name, program in programs if turn % 2 == 0 else reversed(programs):
                run(name, program, at_once)
    args.out.write_text(json.dumps(results, indent=1))

    print("| At once | Archivist | Uploads a second | Median, ms | 95 of 100 within, ms | Longest, ms |\n|---:|---|---:|---:|---:|---:|")
    for at_once in args.at_once:
        for name, _ in programs:
            rows = [row for row in results["runs"] if row["archivist"] == name and row["at once"] == at_once]
            middle = {key: statistics.median(row[key] for row in rows) for key in ("a second", "median, ms", "p95, ms")}
            print(f"| {at_once} | {name} | {middle['a second']:.0f} | {middle['median, ms']:.1f} | {middle['p95, ms']:.1f} | {max(row['longest, ms'] for row in rows):.1f} |")


main()
