"""The Librarian's document: what it refuses that no schema can state, and the secrets it reads by the names the document gives.

`protocol/contract/LIBRARIAN.md` § Settings states each refusal but that of a
JanusGraph, whose words are this Librarian's. A refusal names the member as the
document spells it, and what was expected of it.
"""

import json
from pathlib import Path
from typing import Final

import pytest
from pydantic import JsonValue
from xynolog import required, service_texts
from xynolog.timing import HELD_JOB_STALL_MS
from xynolog.types import Fault, FrameRefusalReason, KbIdentity, LibrarianConfig
from xynolog_service.config import Refused

from xynolog_librarian.config import (
    SERVICE,
    api_key_of,
    embedding_key_of,
    graph_of,
    graph_password_of,
    read_librarian_config,
    vectors_token_of,
)

NEO4J: Final[dict[str, JsonValue]] = {
    "type": "neo4j",
    "uri": "bolt://127.0.0.1:1",
    "username": "neo4j",
    "passwordEnv": "NEO4J_PASSWORD",
    "database": "neo4j",
}
JANUSGRAPH: Final[dict[str, JsonValue]] = {"type": "janusgraph", "host": "127.0.0.1", "port": 1}
QDRANT: Final[dict[str, JsonValue]] = {"type": "qdrant", "host": "127.0.0.1", "port": 1, "tokenEnv": "QDRANT_TOKEN"}
OLLAMA: Final[dict[str, JsonValue]] = {"type": "ollama", "model": "nomic-embed-text", "baseUrl": "http://127.0.0.1:1"}
VOYAGE: Final[dict[str, JsonValue]] = {
    "type": "voyage",
    "model": "voyage-3",
    "endpoint": "http://127.0.0.1:1/v1/embeddings",
    "apiKeyEnv": "VOYAGE_API_KEY",
}
ENGINE: Final[dict[str, JsonValue]] = {"engine": {"provider": "ollama", "model": "a-model"}, "baseUrl": "http://127.0.0.1:1"}

DOCUMENT: Final[dict[str, JsonValue]] = {
    "kb": {"name": "example-kb", "domain": "example.github.io:example-kb"},
    "gatewayUrl": "http://127.0.0.1:1",
    "identity": {"issuer": "http://127.0.0.1:1/realms/xynolog"},
    "archivist": {"host": "127.0.0.1", "port": 1},
    "graph": NEO4J,
    "vectors": QDRANT,
    "embedding": OLLAMA,
    "matcher": ENGINE,
    "gatherer": ENGINE,
    "modelCatalogue": "/usr/share/xynolog/model-catalogue.json",
    "gather": {"settleTimeoutMs": 15000},
    "search": {"semanticFloor": 0.6},
    "port": 24104,
    "logLevel": "warn",
    "logFormat": "simple",
}

GRAPH_WAIT_MS: Final = 875
"""The longest a gather waits for the graph, in milliseconds, as the page states it."""


def written(tmp_path: Path, document: object = DOCUMENT) -> str:
    path = tmp_path / "librarian.json"
    path.write_text(json.dumps(document), encoding="utf-8")
    return str(path)


def stating(**members: JsonValue) -> LibrarianConfig:
    """The document, with these members in place of its own."""
    return LibrarianConfig.model_validate({**DOCUMENT, **members})


def refused(tmp_path: Path, **members: JsonValue) -> str:
    """What the document is refused with, where these members are in place of its own."""
    with pytest.raises(Refused) as refusal:
        read_librarian_config(written(tmp_path, {**DOCUMENT, **members}))
    return str(refusal.value)


def faulty(path: str, member: str, reason: FrameRefusalReason) -> str:
    """The whole of what the document at `path` is refused with, where its first fault is `reason` at `member`."""
    fault = required.said(Fault(member=member, reason=reason))
    return service_texts.service_environment_boot_refusals_refusals_invalid(
        path=path, service="librarian", schema="LibrarianConfig", fault=fault
    )


def test_the_service_is_called_the_librarian() -> None:
    assert SERVICE == "librarian"


def test_a_document_that_states_everything_is_read_as_it_is(tmp_path: Path) -> None:
    config = read_librarian_config(written(tmp_path))
    assert config.kb == KbIdentity(name="example-kb", domain="example.github.io:example-kb")
    assert config.gateway_url == "http://127.0.0.1:1"
    assert config.gather.settle_timeout_ms == 15000
    assert config.search.semantic_floor == 0.6
    assert config.port == 24104


def test_a_graph_held_in_the_librarians_own_memory_is_refused(tmp_path: Path) -> None:
    assert refused(tmp_path, graph={"type": "memory"}) == service_texts.librarian_messages_boot_graph_in_memory()


def test_a_graph_in_a_janusgraph_is_refused_by_its_member_and_its_kind(tmp_path: Path) -> None:
    said = "graph.type is janusgraph: the librarian has no reader of a JanusGraph, and reads the graph the Weaver keeps in a Neo4j"
    assert refused(tmp_path, graph=JANUSGRAPH) == said


def test_an_index_held_in_the_librarians_own_memory_is_refused(tmp_path: Path) -> None:
    assert refused(tmp_path, vectors={"type": "memory"}) == service_texts.librarian_messages_boot_vectors_in_memory()


def test_a_settle_bound_that_with_the_wait_for_the_graph_is_not_under_the_held_job_stall_is_refused(tmp_path: Path) -> None:
    least_refused = HELD_JOB_STALL_MS - GRAPH_WAIT_MS
    said = service_texts.librarian_messages_boot_settle_too_long(
        bound=str(least_refused), graph_wait_ms=str(GRAPH_WAIT_MS), held_job_stall_ms=str(HELD_JOB_STALL_MS)
    )
    assert refused(tmp_path, gather={"settleTimeoutMs": least_refused}) == said
    assert refused(tmp_path, gather={"settleTimeoutMs": HELD_JOB_STALL_MS * 2}) == said
    # One millisecond less, and a gather that waited out both has answered before the stall.
    kept = read_librarian_config(written(tmp_path, {**DOCUMENT, "gather": {"settleTimeoutMs": least_refused - 1}}))
    assert kept.gather.settle_timeout_ms == least_refused - 1


def test_a_settle_bound_that_is_no_number_above_zero_is_refused_by_the_schema(tmp_path: Path) -> None:
    path = str(tmp_path / "librarian.json")
    for stated in (0, -1):
        assert refused(tmp_path, gather={"settleTimeoutMs": stated}) == faulty(path, "gather.settleTimeoutMs", "malformed")
    assert refused(tmp_path, gather={}) == faulty(path, "gather.settleTimeoutMs", "lacks")


def test_the_graph_databases_password_is_read_from_the_variable_the_document_names() -> None:
    graph = graph_of(stating())
    assert graph_password_of(graph, {"NEO4J_PASSWORD": "n30"}) == "n30"
    unset: list[dict[str, str]] = [{}, {"NEO4J_PASSWORD": ""}]
    for environment in unset:
        with pytest.raises(Refused) as refusal:
            graph_password_of(graph, environment)
        assert str(refusal.value) == service_texts.librarian_messages_boot_secret_unset(member="graph.passwordEnv")
        assert "NEO4J_PASSWORD" not in str(refusal.value)


def test_the_embedding_providers_key_is_read_from_the_variable_the_document_names() -> None:
    assert embedding_key_of(stating(embedding=VOYAGE), {"VOYAGE_API_KEY": "a-key"}) == "a-key"
    with pytest.raises(Refused) as refusal:
        embedding_key_of(stating(embedding=VOYAGE), {})
    assert str(refusal.value) == service_texts.librarian_messages_boot_secret_unset(member="embedding.apiKeyEnv")
    assert "VOYAGE_API_KEY" not in str(refusal.value)
    # An Ollama's part of the document names no variable, and none is read for it.
    assert embedding_key_of(stating(), {}) is None


def test_the_token_of_the_vector_index_is_read_from_the_variable_the_document_names() -> None:
    assert vectors_token_of(stating(), {"QDRANT_TOKEN": "a-token"}) == "a-token"
    unset: list[dict[str, str]] = [{}, {"QDRANT_TOKEN": ""}]
    for environment in unset:
        with pytest.raises(Refused) as refusal:
            vectors_token_of(stating(), environment)
        assert str(refusal.value) == service_texts.librarian_messages_boot_secret_unset(member="vectors.tokenEnv")
        assert "QDRANT_TOKEN" not in str(refusal.value)
    # An index in memory names no variable, and none is read for it. The Librarian refuses one before anything is read.
    assert vectors_token_of(stating(vectors={"type": "memory"}), {}) is None


def test_each_actors_key_is_read_from_the_variable_its_part_of_the_document_names() -> None:
    keyed = stating(matcher={**ENGINE, "apiKeyEnv": "MATCHER_KEY"}, gatherer={**ENGINE, "apiKeyEnv": "GATHERER_KEY"})
    environment = {"MATCHER_KEY": "m-key", "GATHERER_KEY": "g-key"}
    assert api_key_of("matcher", keyed.matcher, environment) == "m-key"
    assert api_key_of("gatherer", keyed.gatherer, environment) == "g-key"
    with pytest.raises(Refused) as refusal:
        api_key_of("matcher", keyed.matcher, {"GATHERER_KEY": "g-key"})
    assert str(refusal.value) == service_texts.librarian_messages_boot_secret_unset(member="matcher.apiKeyEnv")
    assert "MATCHER_KEY" not in str(refusal.value)
    with pytest.raises(Refused) as refusal:
        api_key_of("gatherer", keyed.gatherer, {"MATCHER_KEY": "m-key", "GATHERER_KEY": ""})
    assert str(refusal.value) == service_texts.librarian_messages_boot_secret_unset(member="gatherer.apiKeyEnv")
    assert "GATHERER_KEY" not in str(refusal.value)
    # An actor whose provider takes no key names no variable, and none is read for it.
    assert api_key_of("matcher", stating().matcher, {}) is None
