"""The in-memory store, held to the contract every store is and to every case of Protocol's graph store table."""

from typing import final, override

from store_cases import GraphStoreCases

from xynolog_graph.interface import GraphDatabase, GraphReader
from xynolog_graph.memory import MemoryGraphDatabase


@final
class TestMemoryGraph(GraphStoreCases):
    @override
    def make(self) -> GraphDatabase:
        return MemoryGraphDatabase()

    @override
    def readers(self) -> list[GraphReader]:
        # A reader in memory is a graph of its own: it reads nothing a store wrote.
        return []


def test_two_stores_hold_two_graphs() -> None:
    # It is why no deployment is configured with it: a graph in one process is no other's.
    assert MemoryGraphDatabase() is not MemoryGraphDatabase()
