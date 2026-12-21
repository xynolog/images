"""scripts/image_arguments.py: what a service's Dockerfile is built from, by the names ci-images.json gives."""

import json
from pathlib import Path
from typing import Any

import image_arguments
import pytest

DECLARED: dict[str, dict[str, Any]] = {
    "pulls": {"alpine": "alpine:3.25", "rust": {"command": ["true"], "image": "rust:{}-alpine"}, "typst": "ghcr.io/typst/typst:0.15.1"},
    "builds": {"runtime": {"dockerfile": "shared/runtime/Dockerfile", "inputs": [], "images": {"ALPINE_IMAGE": "alpine"}}},
}
SERVICE = "FROM ${RUST_IMAGE} AS chef\nFROM chef AS builder\nFROM ${TYPST_IMAGE} AS typst\nFROM ${RUNTIME_IMAGE}\n"


@pytest.fixture
def root(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setattr(image_arguments, "ROOT", tmp_path)
    (tmp_path / "ci-images.json").write_text(json.dumps(DECLARED))
    (tmp_path / "shared/runtime").mkdir(parents=True)
    (tmp_path / "shared/runtime/Dockerfile").write_text("ARG ALPINE_IMAGE\nFROM ${ALPINE_IMAGE}\nRUN apk add tini\n")
    (tmp_path / "service").mkdir()
    (tmp_path / "service/Dockerfile").write_text(SERVICE)
    return tmp_path


def test_the_recipe_follows_the_last_stage_to_the_upstream_image_under_it(root: Path) -> None:
    assert image_arguments.recipe("service") == {
        "installs": ["service/Dockerfile", "shared/runtime/Dockerfile"],
        "base": "alpine:3.25",
        "stages": {"chef": "rust:{}-alpine", "typst": "ghcr.io/typst/typst:0.15.1"},
    }


@pytest.mark.parametrize(
    ("dockerfile", "refusal"),
    [
        (SERVICE.replace("RUNTIME", "OTHER"), "ci-images.json builds no other"),
        (SERVICE.replace("RUNTIME", "TYPST"), "ci-images.json builds no typst"),
        (SERVICE.replace("${RUNTIME_IMAGE}", "${RUNTIME_IMAGE} AS last"), "has the name last"),
        (SERVICE.replace("FROM ${RUNTIME_IMAGE}", "FROM --platform=linux/amd64 ${RUNTIME_IMAGE}"), "a FROM line that is not"),
        ("", "or none"),
    ],
)
def test_a_dockerfile_it_cannot_follow_is_refused(root: Path, dockerfile: str, refusal: str) -> None:
    (root / "service/Dockerfile").write_text(dockerfile)
    with pytest.raises(SystemExit, match=refusal):
        image_arguments.recipe("service")


def test_an_argument_that_names_no_declared_image_is_refused(root: Path) -> None:
    (root / "service/Dockerfile").write_text("FROM ${OTHER_IMAGE}\n")
    with pytest.raises(SystemExit, match="does not declare one other"):
        image_arguments.references("service", "tag")


def test_a_services_image_is_made_from_the_files_of_the_images_built_once_under_it(root: Path) -> None:
    assert image_arguments.inputs("service") == ["shared/runtime/Dockerfile"]
