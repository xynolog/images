"""What of the Librarian's configuration is the Librarian's own: its name, what it refuses, and the secrets its document names.

The document is the protocol's `LibrarianConfig`. It is found, read and
refused as every Python service's is (`xynolog_service.config`), and so is
the service's account. A secret is never in the document. The document names
the variable that holds the graph database's password, the one that holds an
embedding provider's key, the one that holds the token the Librarian presents
to its vector index and the one that holds each actor's key, and the
environment is read for each here. A refusal of a secret names the member of
the document that names its variable, and never the variable.
`protocol/contract/LIBRARIAN.md` § Settings states each refusal but one: that of a
JanusGraph, which the page lets a document name and this Librarian cannot read.
"""

from collections.abc import Mapping
from typing import Final, assert_never

from xynolog import service_texts
from xynolog.timing import HELD_JOB_STALL_MS
from xynolog.types import (
    JanusGraphConfig,
    LibrarianConfig,
    LibrarianEngineConfig,
    LibrarianHealthActorsItem,
    MemoryGraphConfig,
    MemoryVectorsConfig,
    Neo4jGraphConfig,
    QdrantVectorsConfig,
    VoyageEmbeddingConfig,
)
from xynolog_service.config import Refused, read_config, set_in

from xynolog_librarian.knowledge_graph import GRAPH_WAIT_BUDGET

__all__ = ["SERVICE", "api_key_of", "embedding_key_of", "graph_of", "graph_password_of", "read_librarian_config", "vectors_token_of"]

SERVICE: Final = "librarian"
"""What the service is called among a knowledge base's services, as its image and its container are named."""

_GRAPH_WAIT_MS: Final = round(GRAPH_WAIT_BUDGET * 1000)
"""The longest a gather waits for the graph, in milliseconds, as the document states a bound."""


def read_librarian_config(path: str) -> LibrarianConfig:
    """The document at `path`: read, and held to its schema before it is believed.

    A graph and a vector index held in one process's memory are kinds the
    schema has, and a Librarian refuses each: it reads what another service
    writes, and neither could be shared with that service. A graph in a
    JanusGraph is a kind the schema has too, and this Librarian cannot read
    one.

    The settle bound is refused where a gather that waited it out, after the
    longest wait for the graph, would not have answered before a held job is
    called stalled (`heldJobStallMs` of the client timing table): whoever
    holds a job and asks for a gather would be ended in place of being
    answered with less.
    """
    config = read_config(SERVICE, LibrarianConfig, path)
    graph_of(config)
    if isinstance(config.vectors, MemoryVectorsConfig):
        raise Refused(service_texts.librarian_messages_boot_vectors_in_memory())
    if config.gather.settle_timeout_ms + _GRAPH_WAIT_MS >= HELD_JOB_STALL_MS:
        raise Refused(
            service_texts.librarian_messages_boot_settle_too_long(
                bound=str(HELD_JOB_STALL_MS - _GRAPH_WAIT_MS), graph_wait_ms=str(_GRAPH_WAIT_MS), held_job_stall_ms=str(HELD_JOB_STALL_MS)
            )
        )
    return config


def graph_of(config: LibrarianConfig) -> Neo4jGraphConfig:
    """The graph database the document names, where it is a Neo4j: the one kind this Librarian reads. Every other is refused."""
    match config.graph:
        case Neo4jGraphConfig() as graph:
            return graph
        case JanusGraphConfig():
            raise Refused(
                "graph.type is janusgraph: the librarian has no reader of a JanusGraph, and reads the graph the Weaver keeps in a Neo4j"
            )
        case MemoryGraphConfig():
            raise Refused(service_texts.librarian_messages_boot_graph_in_memory())
        case _ as unknown:
            assert_never(unknown)


def graph_password_of(graph: Neo4jGraphConfig, environment: Mapping[str, str]) -> str:
    """The graph database's password, read from the variable the document names for it."""
    password = set_in(environment, graph.password_env)
    if password is None:
        raise Refused(service_texts.librarian_messages_boot_secret_unset(member="graph.passwordEnv"))
    return password


def embedding_key_of(config: LibrarianConfig, environment: Mapping[str, str]) -> str | None:
    """The embedding provider's key, read from the variable the document names for it. Nothing for a provider that takes none."""
    embedding = config.embedding
    if not isinstance(embedding, VoyageEmbeddingConfig):
        return None
    key = set_in(environment, embedding.api_key_env)
    if key is None:
        raise Refused(service_texts.librarian_messages_boot_secret_unset(member="embedding.apiKeyEnv"))
    return key


def vectors_token_of(config: LibrarianConfig, environment: Mapping[str, str]) -> str | None:
    """The token the Librarian presents to its vector index, read from the variable the document names. Nothing for one that takes none."""
    vectors = config.vectors
    if not isinstance(vectors, QdrantVectorsConfig):
        return None
    token = set_in(environment, vectors.token_env)
    if token is None:
        raise Refused(service_texts.librarian_messages_boot_secret_unset(member="vectors.tokenEnv"))
    return token


def api_key_of(actor: LibrarianHealthActorsItem, entry: LibrarianEngineConfig, environment: Mapping[str, str]) -> str | None:
    """The key of an actor's engine, read from the variable the document names for it. `entry` is the actor's part of the document.

    An actor whose provider takes no key names no variable and has none.
    """
    name = entry.api_key_env
    if name is None:
        return None
    key = set_in(environment, name)
    if key is None:
        raise Refused(service_texts.librarian_messages_boot_secret_unset(member=f"{actor}.apiKeyEnv"))
    return key
