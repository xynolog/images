"""Making a reader from what a service's configuration names: the kind of graph database, and what it needs to be reached."""

from typing import assert_never

from xynolog.types import MemoryGraphConfig, Neo4jGraphConfig

from xynolog_graph.interface import GraphReader

__all__ = ["create_graph_reader"]


def create_graph_reader(config: MemoryGraphConfig | Neo4jGraphConfig, *, password: str | None) -> GraphReader:
    """The reader of the graph database `config` names. Nothing is dialled: a reader reaches its database when it is connected.

    `config` is one of the kinds of the protocol's `GraphConfig` there is a
    reader of, as a service's configuration document states it. There is none
    of a JanusGraph: a service refuses a document that names one. A password
    is never in it: the document names the environment variable that holds
    one, and whoever reads the environment hands the password here. It is
    `None` for a database that takes none.
    Neo4j takes one, and is refused without it.

    A reader's module is imported when its database is asked for, and not
    before: Neo4j's client is needed only by whoever asks for a Neo4j. Where
    it is not installed, this raises a `ModuleNotFoundError` that names the
    extra to install.

    A reader makes nothing in its database. A reader in memory is a graph of
    its own, held in the process, that nothing has written to: it answers
    every read with nothing.
    """
    match config:
        case Neo4jGraphConfig():
            if password is None or password == "":
                raise ValueError("password is required for the neo4j reader")
            from xynolog_graph.neo4j import Neo4jGraphReader

            return Neo4jGraphReader(uri=config.uri, username=config.username, password=password, database=config.database)
        case MemoryGraphConfig():
            from xynolog_graph.memory import MemoryGraphDatabase

            return MemoryGraphDatabase()
        case _:
            assert_never(config)
