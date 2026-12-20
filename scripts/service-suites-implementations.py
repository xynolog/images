#!/usr/bin/env python3
"""Print the implementations file Protocol's service suites run on: what each image here runs.

    python3 scripts/service-suites-implementations.py > implementations.json

Each command is its service's image's command (image_command.py) without the
`--config <path>` it ends with: the harness adds its own, naming a document it
writes (Protocol's conformance/ocaml/harness/services.ml). One file serves
every suite run-service-suites.sh runs: the gateway's, the dispatcher's and
the Archivist's suites each start their service and the gateway, the
Smelter's starts the gateway, the Archivist and one Smelter, the Weaver's
starts the gateway, the Archivist and one Weaver, the Worker's starts the
gateway and one Worker, and the Librarian's starts the gateway, the Archivist,
one Weaver, one Smelter and one Librarian. The Smelter's, the Weaver's, the
Worker's and the Librarian's entries are named for their images. The Weaver is
told to answer its health at the one port its image exposes, which is where
its image answers it. The model catalogue, which the Worker's and the
Librarian's documents name, is the one each image keeps: the file names one
path, so both must keep it at the same. No SDK is held to a suite here, so
that map is empty.

The decoder refuses a member it does not know and a missing one
(conformance/ocaml/harness/implementations.ml), so a run of any suite fails
on any shape here that is not the decoder's.
"""

import json
import sys

from image_command import catalogue, exposed, program

# The Smelter the Smelter's suite holds, whose image and entry share its name.
SMELTER = "smelter"
# The Weaver the Weaver's suite holds, whose image and entry share its name.
WEAVER = "weaver"
# The Worker the Worker's suite holds, whose image and entry share its name.
WORKER = "worker"
# The Librarian the Librarian's suite holds, whose image and entry share its name.
LIBRARIAN = "librarian"


def main() -> None:
    if len(sys.argv) != 1:
        raise SystemExit("usage: service-suites-implementations.py")
    catalogues = {service: catalogue(service) for service in (WORKER, LIBRARIAN)}
    if len(set(catalogues.values())) != 1:
        raise SystemExit(f"The images keep the model catalogue at different paths, and the suites' file names one: {catalogues}")
    implementations = {
        "gateway": program("gateway"),
        "dispatcher": program("dispatcher"),
        "archivist": program("archivist"),
        "sdks": {},
        "workerServices": {WORKER: program(WORKER)},
        "weaverServices": {WEAVER: {"command": program(WEAVER), "healthPort": exposed(WEAVER)}},
        "smelterServices": {SMELTER: program(SMELTER)},
        "librarianServices": {LIBRARIAN: program(LIBRARIAN)},
        "modelCatalogue": catalogues[LIBRARIAN],
    }
    print(json.dumps(implementations, indent=2))


if __name__ == "__main__":
    main()
