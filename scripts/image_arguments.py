#!/usr/bin/env python3
"""The container images a service's Dockerfile is built from: each an argument with no default, which names its image.

    python3 scripts/image_arguments.py built <service>     its build arguments, each image built once in the engine
    python3 scripts/image_arguments.py named <service>     its build arguments, and nothing done
    python3 scripts/image_arguments.py recipe <service>    what its last stage is made from, as JSON

`FROM ${RUST_BUILDER_IMAGE}` is built from the image ci-images.json declares as
`rust-builder`: one it pulls a copy of, or one it builds once
(build-tools/ci-images.py). So which image a service's is built from is
written in its Dockerfile alone.

`built` and `named` print an argument a line, <name>=<reference>.
build-session.sh asks for `built`. The publish workflow asks for `named`: a
release is built from the image main published, which its suites ran on, and
stops where there is none.

`recipe` is for the checks that read what an image installs and ships
(check-notice-components.mjs, audit-supervision.sh):

    installs   the Dockerfiles whose last stages make the image's, its own first
    base       the upstream image under them
    stages     each stage that is an upstream image, and which
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]

FROM = re.compile(r"^FROM (\S+)(?: AS (\S+))?$", re.MULTILINE)
ARGUMENT = re.compile(r"\$\{([A-Z][A-Z0-9_]*)_IMAGE\}")


def declared() -> tuple[dict[str, Any], dict[str, Any]]:
    """What ci-images.json pulls, and what it builds once."""
    table: dict[str, Any] = json.loads((ROOT / "ci-images.json").read_text(encoding="utf-8"))
    return table["pulls"], table["builds"]


def stages(dockerfile: str) -> list[tuple[str, str]]:
    """Each stage of a Dockerfile: the image it is FROM, as written, and its name, empty where it has none."""
    text = (ROOT / dockerfile).read_text(encoding="utf-8")
    found: list[tuple[str, str]] = FROM.findall(text)
    if not found or len(found) != len(re.findall(r"^\s*FROM\s", text, re.MULTILINE | re.IGNORECASE)):
        raise SystemExit(f"{dockerfile} has a FROM line that is not FROM <image>, or FROM <image> AS <stage>, or none")
    if found[-1][1]:
        raise SystemExit(f"{dockerfile}'s last stage, the image, has the name {found[-1][1]}: a stage with a name is not one that ships")
    return found


def image_name(argument: str) -> str:
    """The name in ci-images.json of the image that ${<argument>_IMAGE} is."""
    return argument.lower().replace("_", "-")


def arguments(service: str) -> dict[str, str]:
    """The arguments the service's Dockerfile is FROM, without _IMAGE, and the image of ci-images.json each is."""
    pulls, builds = declared()
    dockerfile = f"{service}/Dockerfile"
    found: dict[str, str] = {}
    for image, _ in stages(dockerfile):
        match = ARGUMENT.fullmatch(image)
        if match:
            name = image_name(match[1])
            if (name in pulls) == (name in builds):
                raise SystemExit(f"{dockerfile} is FROM {image}, and ci-images.json does not declare one {name}")
            found[match[1]] = name
    return found


def inputs(service: str) -> list[str]:
    """The files the images built once are made from, of those the service's is built from (changed-images.py)."""
    _, builds = declared()
    made = [builds[name] for name in arguments(service).values() if name in builds]
    return [path for build in made for path in (build["dockerfile"], *build["inputs"])]


def references(service: str, command: str) -> list[str]:
    """The service's build arguments: a pulled image's copy, and one built once as ci-images.py's `command` gives it."""
    pulls, _ = declared()
    lines: list[str] = []
    for argument, name in arguments(service).items():
        ask = [str(ROOT / "build-tools/ci-images.py"), "--root", str(ROOT), "copy" if name in pulls else command, name]
        asked = subprocess.run([sys.executable, "-B", *ask], stdout=subprocess.PIPE, text=True)
        if asked.returncode:
            raise SystemExit(asked.returncode)
        lines.append(f"{argument}_IMAGE={asked.stdout.strip()}")
    return lines


def upstream(pull: str | dict[str, Any]) -> str:
    """The image a pull names, with {} for a version that a command reads."""
    image: str = pull if isinstance(pull, str) else pull["image"]
    return image


def recipe(service: str) -> dict[str, Any]:
    pulls, builds = declared()
    own = f"{service}/Dockerfile"
    named: dict[str, str] = {}
    for image, stage in stages(own):
        match = ARGUMENT.fullmatch(image)
        if stage and match and image_name(match[1]) in pulls:
            named[stage] = upstream(pulls[image_name(match[1])])

    installs = [own]
    base = stages(own)[-1][0]
    match = ARGUMENT.fullmatch(base)
    if match:
        name = image_name(match[1])
        if name not in builds:
            raise SystemExit(f"{own}'s last stage is FROM {base}, and ci-images.json builds no {name}")
        installs.append(builds[name]["dockerfile"])
        base = stages(installs[-1])[-1][0]
        images: dict[str, str] = builds[name]["images"]
        if base not in {f"${{{argument}}}" for argument in images}:
            raise SystemExit(f"{installs[-1]}'s last stage is FROM {base}, which is none of the images ci-images.json gives it")
        base = upstream(pulls[images[base[2:-1]]])
    return {"installs": installs, "base": base, "stages": named}


def main() -> None:
    if len(sys.argv) != 3 or sys.argv[1] not in ("built", "named", "recipe"):
        raise SystemExit("usage: image_arguments.py built|named|recipe <service>")
    asked, service = sys.argv[1:]
    if asked == "recipe":
        print(json.dumps(recipe(service)))
    else:
        print("\n".join(references(service, "built" if asked == "built" else "tag")))


if __name__ == "__main__":
    main()
