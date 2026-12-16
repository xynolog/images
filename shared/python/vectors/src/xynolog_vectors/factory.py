"""Making a reader and a provider from what a service's configuration names: the kind of each, and what it needs to be reached."""

from typing import assert_never

from xynolog.identifiers import KbDid
from xynolog.types import (
    EmbeddingConfig,
    MemoryVectorsConfig,
    OllamaEmbeddingConfig,
    QdrantVectorsConfig,
    VectorsConfig,
    VoyageEmbeddingConfig,
)

from xynolog_vectors.embedding import EmbeddingProvider
from xynolog_vectors.memory import MemoryVectorStore
from xynolog_vectors.ollama import OllamaEmbeddingProvider
from xynolog_vectors.qdrant import QdrantVectorReader
from xynolog_vectors.store import VectorReader
from xynolog_vectors.voyage import VoyageEmbeddingProvider

__all__ = ["create_embedding_provider", "create_vector_reader"]


def create_vector_reader(config: VectorsConfig, *, kb: KbDid, token: str | None) -> VectorReader:
    """The reader of the vector index `config` names, of the knowledge base whose DID is `kb`. Nothing is dialled until it is connected.

    `config` is the protocol's `VectorsConfig`, as a service's configuration
    document states it. A Qdrant reader reads the collections of `kb` alone.

    A token is never in the document: the document names the environment
    variable that holds one, and whoever reads the environment hands the
    token here. It is `None` for an index that takes none. A Qdrant takes
    one, and a reader of one is refused without it. A reader makes nothing
    in its index, so it is told no width. A reader in memory is an index of
    its own, held in the process, that nothing has written to: it answers
    every search with nothing.
    """
    match config:
        case QdrantVectorsConfig():
            if token is None or token == "":
                raise ValueError("a token is required for the qdrant reader")
            return QdrantVectorReader(host=config.host, port=config.port, kb=kb, token=token)
        case MemoryVectorsConfig():
            return MemoryVectorStore()
        case _:
            assert_never(config)


def create_embedding_provider(config: EmbeddingConfig, *, api_key: str | None) -> EmbeddingProvider:
    """The provider `config` names, for the model it names. Nothing is asked of it: a provider is asked when a text is embedded.

    `config` is the protocol's `EmbeddingConfig`, as a service's
    configuration document states it. A key is never in it: the document
    names the environment variable that holds one, and whoever reads the
    environment hands the key here. It is `None` for a provider that takes
    none. Voyage takes one, and is refused without it.
    """
    match config:
        case OllamaEmbeddingConfig():
            return OllamaEmbeddingProvider(model=config.model, base_url=config.base_url)
        case VoyageEmbeddingConfig():
            if api_key is None or api_key == "":
                raise ValueError("an API key is required for the voyage provider")
            return VoyageEmbeddingProvider(model=config.model, api_key=api_key, endpoint=config.endpoint)
        case _:
            assert_never(config)
