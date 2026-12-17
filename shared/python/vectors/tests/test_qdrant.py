"""What the Qdrant reader does with no Qdrant under it, and the token it presents.

Nothing is asked of a reader that is not connected, and a reader that
cannot reach its Qdrant is not connected. Every request it makes carries the
token it was handed, in the `api-key` header and in no other: that is held
of a stand-in that answers every request alike (`qdrant_stand_in.py`), for
every member that asks the index something. Everything else it does is done
by a Qdrant, and is held against a real one by `qdrant_live.py`, which holds
too what a Qdrant allows the Librarian's token and refuses it.
"""

from collections.abc import Awaitable, Callable
from typing import Final

import httpx
import pytest
from aio import run
from qdrant_stand_in import TOKEN, PlayedQdrant
from xynolog.identifiers import ResourceId
from xynolog.identity import kb_did

from xynolog_vectors.qdrant import QdrantVectorReader
from xynolog_vectors.store import SearchOptions, VectorReader

KB: Final = kb_did("example.github.io:plain-kb")
RESOURCE: Final = ResourceId("res-1")
ONE: Final = SearchOptions(limit=1)


def presented_the_token(played: PlayedQdrant) -> None:
    """Fail unless every request the stand-in was asked carried the token in its `api-key` header, and none in `authorization`."""
    assert played.asked, "nothing was asked"
    for asked in played.asked:
        assert asked.headers.get("api-key") == TOKEN, f"{asked.method} {asked.path} carries no token"
        assert "authorization" not in asked.headers, f"{asked.method} {asked.path} carries an authorization header"


def reader() -> QdrantVectorReader:
    """A reader of a Qdrant that is not there: nothing listens on port 1 of this machine."""
    return QdrantVectorReader(host="127.0.0.1", port=1, kb=KB, token=TOKEN)


type Read = Callable[[VectorReader], Awaitable[object]]

READS: Final[dict[str, Read]] = {
    "search_resources": lambda held: held.search_resources([1.0, 0.0], ONE),
    "search_annotations": lambda held: held.search_annotations([1.0, 0.0], ONE),
    "search_by_resource": lambda held: held.search_by_resource(RESOURCE, ONE),
    "get_resource_stamp": lambda held: held.get_resource_stamp(RESOURCE),
}
"""Every member of a reader that asks its index something, each called with what it takes."""


def test_every_member_of_a_reader_that_asks_the_index_something_is_among_those_called_here() -> None:
    # A member the protocol grows is called here too, or this fails: none is left to ask a Qdrant that was never reached.
    members = {name for name in dir(VectorReader) if not name.startswith("_")}
    assert set(READS) == members - {"connect", "disconnect"}


@pytest.mark.parametrize("member", sorted(READS))
def test_a_read_before_connect_says_the_reader_is_not_connected(member: str) -> None:
    async def whole() -> None:
        with pytest.raises(RuntimeError, match="not connected"):
            await READS[member](reader())

    run(whole())


def test_disconnecting_a_reader_that_never_connected_lets_go_of_nothing() -> None:
    async def whole() -> None:
        never = reader()
        await never.disconnect()
        with pytest.raises(RuntimeError, match="not connected"):
            await never.search_resources([1.0, 0.0], ONE)

    run(whole())


def test_a_reader_that_cannot_reach_its_qdrant_raises_and_is_not_connected() -> None:
    async def whole() -> None:
        unreached = reader()
        with pytest.raises(httpx.ConnectError):
            await unreached.connect()
        with pytest.raises(RuntimeError, match="not connected"):
            await unreached.search_resources([1.0, 0.0], ONE)

    run(whole())


@pytest.mark.parametrize("member", sorted(READS))
def test_every_request_of_a_reader_presents_its_token(member: str) -> None:
    async def whole() -> None:
        async with PlayedQdrant() as played:
            held = QdrantVectorReader(host="127.0.0.1", port=played.port, kb=KB, token=TOKEN)
            await held.connect()
            try:
                connecting = len(played.asked)
                await READS[member](held)
                assert len(played.asked) > connecting, f"{member} asked the index nothing"
            finally:
                await held.disconnect()
            presented_the_token(played)

    run(whole())


def test_a_reader_whose_token_the_qdrant_refuses_raises_saying_what_it_answered_and_is_not_connected() -> None:
    async def whole() -> None:
        async with PlayedQdrant() as played:
            refused = QdrantVectorReader(host="127.0.0.1", port=played.port, kb=KB, token="another-token")
            with pytest.raises(RuntimeError, match=r"Qdrant answered 401 to GET /collections: Must provide an API key"):
                await refused.connect()
            with pytest.raises(RuntimeError, match="not connected"):
                await refused.search_resources([1.0, 0.0], ONE)

    run(whole())
