#!/usr/bin/env python3
"""Print the implementations file Protocol's service suites run on: what each image here runs.

    python3 scripts/service-suites-implementations.py > implementations.json

Each command is its service's image's command (image_command.py) without the
`--config <path>` it ends with: the harness adds its own, naming a document it
writes (Protocol's conformance/ocaml/harness/services.ml). One file serves
every suite test-service-suites.sh runs: the gateway's, the dispatcher's and
the Archivist's suites each start their service and the gateway, the
Smelter's starts the gateway, the Archivist and one Smelter, and the Weaver's
starts the gateway, the Archivist and one Weaver. The Smelter's and the
Weaver's entries are named for their images. The Weaver is told to answer its
health at the one port its image exposes, which is where its image answers
it. Nothing else is held to a suite here, so every other map is empty.

The decoder refuses a member it does not know and a missing one
(conformance/ocaml/harness/implementations.ml), so a run of any suite fails
on any shape here that is not the decoder's.
"""

import json
import sys

from image_command import exposed, program

# The Smelter the Smelter's suite holds, whose image and entry share its name.
SMELTER = "smelter"
# The Weaver the Weaver's suite holds, whose image and entry share its name.
WEAVER = "weaver"


def main() -> None:
    if len(sys.argv) != 1:
        raise SystemExit("usage: service-suites-implementations.py")
    implementations = {
        "gateway": program("gateway"),
        "dispatcher": program("dispatcher"),
        "archivist": program("archivist"),
        "sdks": {},
        "workerServices": {},
        "weaverServices": {WEAVER: {"command": program(WEAVER), "healthPort": exposed(WEAVER)}},
        "smelterServices": {SMELTER: program(SMELTER)},
        "librarianServices": {},
    }
    print(json.dumps(implementations, indent=2))


if __name__ == "__main__":
    main()
