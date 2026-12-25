"""container_names.py: the containers a ``--containers`` list names, on a machine with several workers."""

import subprocess

import container_names
import pytest

RUNNING = """\
ID                                    IMAGE                                  STATE
xynolog-worker-example.org-gateway    ghcr.io/xynolog/xynolog-gateway:local  running
xynolog-worker-local                  ghcr.io/xynolog/xynolog-worker:local   running
xynolog-worker-cloud                  ghcr.io/xynolog/xynolog-worker:local   running
xynolog-kb.example-smelter            ghcr.io/xynolog/xynolog-smelter:local  running
xynolog-kb.other-smelter              ghcr.io/xynolog/xynolog-smelter:local  running
buildkit                              builder                                running
"""


@pytest.fixture(autouse=True)
def running(monkeypatch: pytest.MonkeyPatch) -> None:
    def listed(command: list[str], **_: object) -> subprocess.CompletedProcess[str]:
        assert command == ["container", "list", "--all"]
        return subprocess.CompletedProcess(command, 0, RUNNING, "")

    monkeypatch.setattr(subprocess, "run", listed)


def test_worker_is_every_worker() -> None:
    assert container_names.resolve_containers(["worker"]) == (["xynolog-worker-local", "xynolog-worker-cloud"], [])


def test_a_full_name_is_that_one() -> None:
    assert container_names.resolve_containers(["xynolog-worker-cloud"]) == (["xynolog-worker-cloud"], [])


def test_a_product_of_one_knowledge_base_is_its_container() -> None:
    assert container_names.resolve_containers(["gateway"]) == (["xynolog-worker-example.org-gateway"], [])


def test_a_product_of_several_knowledge_bases_is_skipped() -> None:
    names, skipped = container_names.resolve_containers(["smelter"])
    assert names == []
    assert len(skipped) == 1
    assert "xynolog-kb.example-smelter, xynolog-kb.other-smelter" in skipped[0]
