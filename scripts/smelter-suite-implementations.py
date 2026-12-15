#!/usr/bin/env python3
"""Print the implementations file Protocol's Smelter suite runs on: what each image here runs.

    python3 scripts/smelter-suite-implementations.py > implementations.json

Each command is the exec-form CMD of its service's Dockerfile, which
shared/boot.sh runs unchanged when XYNOLOG_SUPERVISE is unset, without the
`--config <path>` it ends with: the harness adds its own, naming a document it
writes (Protocol's conformance/ocaml/harness/services.ml). The suite starts the
gateway, the Archivist and one Smelter. The dispatcher is named too, though the
suite never starts it, since the file's decoder requires every member
(conformance/ocaml/harness/implementations.ml). The Smelter's entry is named
for its image. Nothing else is held to a suite here, so every other map is
empty.

The decoder refuses a member it does not know and a missing one, so a run of
the suite fails on any shape here that is not the decoder's.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# The service the suite holds, whose image and entry share its name.
SMELTER = "smelter"

EXEC_FORM_CMD = re.compile(r"^CMD (\[.*\])$", re.MULTILINE)


def command(service: str) -> list[str]:
    """The command the service's image runs, without the `--config <path>` it ends with."""
    dockerfile = ROOT / service / "Dockerfile"
    found = EXEC_FORM_CMD.findall(dockerfile.read_text(encoding="utf-8"))
    if len(found) != 1:
        raise SystemExit(f"{dockerfile} has {len(found)} exec-form CMD lines, not one")
    words = json.loads(found[0])
    program: list[str] = [word for word in words if isinstance(word, str)]
    if program != words:
        raise SystemExit(f"{dockerfile}'s CMD is not a list of strings: {found[0]}")
    if len(program) < 3 or program[-2] != "--config" or not program[-1] or program[-1].startswith("--"):
        raise SystemExit(f"{dockerfile}'s CMD does not end with --config <path>: {found[0]}")
    return program[:-2]


def main() -> None:
    if len(sys.argv) != 1:
        raise SystemExit("usage: smelter-suite-implementations.py")
    implementations = {
        "gateway": command("gateway"),
        "dispatcher": command("dispatcher"),
        "archivist": command("archivist"),
        "sdks": {},
        "workerServices": {},
        "weaverServices": {},
        "smelterServices": {SMELTER: command(SMELTER)},
        "librarianServices": {},
    }
    print(json.dumps(implementations, indent=2))


if __name__ == "__main__":
    main()
