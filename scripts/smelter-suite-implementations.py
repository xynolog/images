#!/usr/bin/env python3
"""Print the implementations file Protocol's Smelter suite runs on: what each image here runs.

    python3 scripts/smelter-suite-implementations.py > implementations.json

Each command is its service's image's command (image_command.py) without the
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
import sys

from image_command import program

# The service the suite holds, whose image and entry share its name.
SMELTER = "smelter"


def main() -> None:
    if len(sys.argv) != 1:
        raise SystemExit("usage: smelter-suite-implementations.py")
    implementations = {
        "gateway": program("gateway"),
        "dispatcher": program("dispatcher"),
        "archivist": program("archivist"),
        "sdks": {},
        "workerServices": {},
        "weaverServices": {},
        "smelterServices": {SMELTER: program(SMELTER)},
        "librarianServices": {},
    }
    print(json.dumps(implementations, indent=2))


if __name__ == "__main__":
    main()
