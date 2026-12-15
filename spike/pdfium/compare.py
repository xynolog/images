"""P1's spike: compare the dumps, pair by pair, and say where they differ.

Usage: python3 compare.py <dumps dir>

Each pair holds one thing fixed: the same library under both readers, or the
same reader over two libraries. A pair is byte-identical when its two files
are; otherwise every differing path is counted by section, and the first few
are printed.
"""

import hashlib
import json
import sys
from pathlib import Path

PAIRS = [
    ("python-wheel", "rust-wheel", "the readers, at the wheel's PDFium"),
    ("python-bb8076", "rust-bb8076", "the readers, at bblanchon's 8076"),
    ("python-wheel", "python-bb8076", "the Python reader, wheel's PDFium against bblanchon's 8076"),
    ("rust-wheel", "rust-bb8076", "the Rust reader, wheel's PDFium against bblanchon's 8076"),
    ("rust-bb8076", "rust-linked-bb8076", "the Rust reader, dlopen against DT_NEEDED"),
    ("python-wheel", "rust-bb8206", "today's Smelter against the Rust reader at bblanchon's 8206"),
]
SECTIONS = ["open", "raw", "runs", "anchored", "text", "fields", "images"]


def differences(left, right, path, found):
    if type(left) is not type(right):
        found.append((path, left, right))
    elif isinstance(left, dict):
        for key in sorted(set(left) | set(right)):
            differences(left.get(key, "<absent>"), right.get(key, "<absent>"), f"{path}.{key}", found)
    elif isinstance(left, list):
        if len(left) != len(right):
            found.append((f"{path}[len]", len(left), len(right)))
        for index, (a, b) in enumerate(zip(left, right)):
            differences(a, b, f"{path}[{index}]", found)
    elif left != right:
        found.append((path, left, right))


def main(directory):
    dumps = {}
    for path in sorted(directory.glob("*.json")):
        data = path.read_bytes()
        print(f"{path.stem}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")
        dumps[path.stem] = data
    for left, right, what in PAIRS:
        print(f"\n== {left} vs {right}: {what}")
        if left not in dumps or right not in dumps:
            print(f"   not compared: {[name for name in (left, right) if name not in dumps]} missing")
            continue
        if dumps[left] == dumps[right]:
            print("   BYTE-IDENTICAL")
            continue
        a = {document["name"]: document for document in json.loads(dumps[left])["documents"]}
        b = {document["name"]: document for document in json.loads(dumps[right])["documents"]}
        for name in sorted(set(a) | set(b)):
            if name not in a or name not in b:
                print(f"   {name}: only in {left if name in a else right}")
                continue
            per_section = []
            for section in SECTIONS:
                found = []
                differences(a[name].get(section, "<absent>"), b[name].get(section, "<absent>"), section, found)
                if found:
                    per_section.append((section, found))
            if not per_section:
                print(f"   {name}: identical")
                continue
            print(f"   {name}: differs in {', '.join(f'{section} ({len(found)})' for section, found in per_section)}")
            for _, found in per_section:
                for path, x, y in found[:4]:
                    print(f"      {path}: {x!r} | {y!r}")


main(Path(sys.argv[1]))
