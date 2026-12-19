"""What the tests of the Gremlin reader use: a client that keeps no graph, and what it is given to answer with.

The client stands where the library's own `Client` does. It records each
script it is asked, with what the script binds, and answers what a test says
that script is answered. It filters nothing and follows no edge, so what a
test reads is what the reader asked, and what it made of an answer. No case
here says anything of a server: the reader has never run against one.

The library's client cannot be asked on a thread whose loop is running, and
this one refuses to be. A reader that asked on its loop would pass on a
client that did not mind, and fail on a server.
"""

import asyncio
import importlib
import subprocess
import sys
from collections.abc import Callable, Mapping
from concurrent.futures import Future
from typing import Final, final

import pytest
from given import annotation, link, resource
from xynolog.identifiers import AnnotationId, ResourceId

type Answers = Callable[[str, Mapping[str, object]], list[object]]
"""What a script, with what it binds, is answered."""

ON = ResourceId("res-1")
TO = ResourceId("res-2")

# A reference on a whole resource: its target has a source and no selector.
SOURCE_ONLY = annotation(AnnotationId("ann-source-only"), ON, "linking", target={"source": ON}, body=[link(TO)])

# The storage location is the representation's, and not the resource's.
RESOURCE = resource(
    ON,
    name="Cedar County, Iowa",
    entityTypes=["Place"],
    representations=[{"mediaType": "text/markdown", "checksum": "sha256:abc", "rel": "original", "storageUri": "file:///kb/res-1.md"}],
    dateCreated="2026-08-22T10:00:00.000Z",
)
RESOURCE_WITHOUT_STORAGE = resource(
    ON,
    name="Cedar County, Iowa",
    entityTypes=["Place"],
    representations=[{"mediaType": "text/markdown", "checksum": "sha256:abc", "rel": "original"}],
    dateCreated="2026-08-22T10:00:00.000Z",
)


def nothing(script: str, bindings: Mapping[str, object]) -> list[object]:
    """What a server that holds nothing answers."""
    del script, bindings
    return []


def table(answers: Mapping[str, list[object]]) -> Answers:
    """Each of those scripts answered as stated, whatever it binds, and every other with nothing."""

    def answered(script: str, bindings: Mapping[str, object]) -> list[object]:
        del bindings
        return answers.get(script, [])

    return answered


def _off_the_loop() -> None:
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return
    raise AssertionError("the client was asked on a thread whose loop is running, where the library's cannot be")


@final
class _Answered:
    """What a script was answered, as the library hands it back: every result, by way of a future."""

    def __init__(self, results: list[object]) -> None:
        self._results: Final = results

    def all(self) -> Future[object]:
        future: Future[object] = Future()
        future.set_result(self._results)
        return future


@final
class FakeGremlin:
    """A Gremlin client that keeps no graph. See the module's documentation."""

    def __init__(self) -> None:
        self.answers: Answers = nothing
        self.opened: list[tuple[str, str, int]] = []
        self.asked: list[tuple[str, dict[str, object]]] = []
        self.closed = 0

    def client(self, url: str, traversal_source: str, *, pool_size: int) -> "FakeGremlin":
        """What stands for the library's `Client` class: called as that is, it answers this client."""
        self.opened.append((url, traversal_source, pool_size))
        return self

    def submit(self, message: str, bindings: Mapping[str, object]) -> _Answered:
        _off_the_loop()
        self.asked.append((message, dict(bindings)))
        return _Answered(self.answers(message, bindings))

    def close(self) -> None:
        _off_the_loop()
        self.closed += 1

    def bound(self, script: str) -> list[dict[str, object]]:
        """What that script bound, each time it was asked."""
        return [bindings for asked, bindings in self.asked if asked == script]


def replacing_the_client(monkeypatch: pytest.MonkeyPatch) -> FakeGremlin:
    """A client that keeps no graph, where a reader finds the library's own."""
    fake = FakeGremlin()
    monkeypatch.setattr(importlib.import_module("gremlin_python.driver.client"), "Client", fake.client)
    return fake


def vertex(properties: Mapping[str, object]) -> dict[str, list[object]]:
    """Properties as `valueMap()` answers them: each a list of its values."""
    return {name: [value] for name, value in properties.items()}


def alone(program: str) -> str:
    """What `program` printed, run by an interpreter of its own: what it imports is what it asked for itself."""
    ran = subprocess.run([sys.executable, "-c", program], capture_output=True, text=True, check=False)
    assert ran.returncode == 0, ran.stderr
    return ran.stdout


def without_the_library(database: str) -> str:
    """A program that imports a database's module where the client's library is not installed, and prints how that failed."""
    return f"""
import sys

sys.modules["gremlin_python"] = None  # as an interpreter has it where the library is not installed
from xynolog_graph.memory import MemoryGraphDatabase

try:
    import xynolog_graph.{database}
except ModuleNotFoundError as missing:
    print(type(missing).__name__, "|", missing.name, "|", type(missing.__cause__).__name__, "|", missing)
print(MemoryGraphDatabase().is_connected())
"""
