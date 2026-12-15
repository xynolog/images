"""P1's spike: every document Protocol's smelter/extraction-cases.json names, copied into one directory.

Usage: python3 documents.py <protocol checkout> <documents dir>

A case's fixture, the two held beside them, and each case whose bytes are
text (written as inline-<n>.bin). A case given only by its length is
declined by its size alone, and never reaches a reader.
"""

import json
import shutil
import sys
from pathlib import Path

protocol, documents = Path(sys.argv[1]), Path(sys.argv[2])
table = json.loads((protocol / "specs/src/smelter/extraction-cases.json").read_text(encoding="utf-8"))
fixtures = protocol / table["fixtures"]
documents.mkdir(parents=True)
names = [case["fixture"] for case in table["cases"] if "fixture" in case]
names += sorted(table["heldBeside"].values())
for name in names:
    shutil.copyfile(fixtures / name, documents / name)
for number, case in enumerate(table["cases"]):
    given = case.get("bytes", {})
    if "utf8" in given:
        (documents / f"inline-{number}.bin").write_bytes(given["utf8"].encode("utf-8"))
for path in sorted(documents.iterdir()):
    print(f"{path.name} {path.stat().st_size}")
