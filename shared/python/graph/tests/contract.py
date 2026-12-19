"""What every store does that Protocol's graph store table cannot state: it is connected from `connect` to `disconnect`.

What a store answers after a history of writes is the table's, which
`store_cases.py` runs. Both are run against the in-memory store
(`test_memory.py`).
"""

from aio import run

from xynolog_graph.interface import GraphDatabase


class GraphContract:
    """The cases. A store's own test module subclasses this and says how its store is made."""

    def make(self) -> GraphDatabase:
        raise NotImplementedError

    def test_a_store_is_connected_from_connect_to_disconnect(self) -> None:
        async def whole() -> None:
            db = self.make()
            assert not db.is_connected()
            await db.connect()
            assert db.is_connected()
            await db.disconnect()
            assert not db.is_connected()

        run(whole())
