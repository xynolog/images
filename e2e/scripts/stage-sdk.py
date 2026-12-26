#!/usr/bin/env python3
"""
Lay an SDK artifact bundle's npm packages in ``.sdk/``, where e2e's
package.json takes them from.

Usage::

    python3 e2e/scripts/stage-sdk.py <bundle directory> <e2e directory>

``@xynolog/core`` becomes ``.sdk/xynolog-core.tgz``. The name leaves out the
version, so package.json and package-lock.json read the same whichever SDK
commit the bundle was built from. What an earlier run laid there goes first.

The bundle is one ``build-tools/prepare-sdk-artifacts.sh`` prints, which has
verified it.
"""

import json
import shutil
import sys
from pathlib import Path
from typing import TypedDict


class Artifact(TypedDict):
    """What this reads of an entry of the bundle's artifacts.json."""

    ecosystem: str
    package: str
    path: str


def main() -> None:
    if len(sys.argv) != 3:
        raise SystemExit("usage: stage-sdk.py <bundle directory> <e2e directory>")
    bundle = Path(sys.argv[1])
    staged = Path(sys.argv[2]) / ".sdk"
    artifacts: list[Artifact] = json.loads((bundle / "artifacts.json").read_text())["artifacts"]
    packages = [artifact for artifact in artifacts if artifact["ecosystem"] == "npm"]
    if not packages:
        raise SystemExit(f"{bundle} holds no npm package")
    if staged.exists():
        shutil.rmtree(staged)
    staged.mkdir()
    for package in packages:
        name = package["package"].removeprefix("@").replace("/", "-")
        shutil.copyfile(bundle / package["path"], staged / f"{name}.tgz")


if __name__ == "__main__":
    main()
