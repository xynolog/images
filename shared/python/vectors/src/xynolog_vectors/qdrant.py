"""The Qdrant reader: one knowledge base's index in a Qdrant, searched over Qdrant's HTTP API by requests this module makes itself.

No library of Qdrant's is used. Each call is one request, with a JSON body,
to `http://{host}:{port}`. What holds this module's reading of the API is a
real Qdrant under this package's tests (`tests/qdrant_live.py`).

Every request carries a token, in Qdrant's `api-key` header: the one the
reader was handed, which says what of the Qdrant its holder may read. The
reader makes none. A token is a JSON Web Token signed with the Qdrant's API
key, and `protocol/specs/src/vectors/token-cases.json` states what each
service's says: a reader's need only read its knowledge base's three
collections. A request the token does not allow is a failure as any other
is, and says what Qdrant answered.

A reader is of one knowledge base, named by its DID. Its index is the
collections `protocol/specs/src/vectors/payload-cases.json` states under
`collections`, each named as that table says: the SHA-256 of the DID, a
hyphen and the collection's word. So the indexes of several knowledge bases
share one Qdrant, and a reader searches its own collections and no other's.
The Smelter makes them and writes their points. A reader searches two of
them: the resources' chunks and the annotations. What a point of those two
is (its payload, how a stamp and a search result are read from one) is
`xynolog_vectors.payload`'s to say.

The reader makes nothing: no collection, no index of a payload member, no
point. It is told no width. A search of a collection that is not there
fails, and says the collection is not there: the Smelter makes its
collections when it starts, so a reader that finds none has an index nobody
has started yet, which is no answer to a search.

Searching by a resource's own vectors is cut to its limit in resources, and
not in points. Each chunk of the resource asks Qdrant for the points nearest
it grouped by the resource each is of, one point to a group and as many
groups as the caller's limit: the best point of each of the nearest
resources. A resource with many chunks near the one searched by is then one
group, and takes one place. The answers of the chunks are folded to one for
each resource (`xynolog_vectors.merge`) and cut to the limit. A resource
that belongs in the result is among the nearest resources of the chunk it is
nearest to, so it is in the result, as far as Qdrant's grouping is whole:
Qdrant's documentation calls the number of groups it answers a best effort.
The in-memory store scores every point, and misses none.

A collection of cosine distance keeps each vector at unit length, so a
vector read back is not the one that was written. It points the same way,
and no cosine changes.

What was read of Qdrant's API: in its reference for the 1.19 line
(https://api.qdrant.tech/api-reference), in its documentation
(https://qdrant.tech/documentation), and, for the members of each body and
of each answer, in the types Qdrant's own JavaScript client of 1.19.0
generates from Qdrant's OpenAPI document.

- A success is answered as `{"result": ..., "status": "ok", "time": ...}`,
  with `usage` beside them. A failure is a status of 4XX or 5XX, whose body
  is `{"status": {"error": "what went wrong"}, "time": ...}`.
- A Qdrant run with an API key and its JWT access control on
  (`QDRANT__SERVICE__API_KEY`, `QDRANT__SERVICE__JWT_RBAC`) asks every
  request for the key or a token, in its `api-key` header, and answers
  `/readyz` with neither. A token is signed by HS256 with the key's UTF-8
  bytes. Its claim `access` is `"m"` for a token that may do anything, or
  a list of `{"collection": ..., "access": "r"}`, one for each collection
  it may read. Making, changing and deleting a collection is allowed `"m"`
  alone. A request with no key and
  no token is answered 401, and one whose token another key signed 403,
  each with a body of plain text and no envelope:
  `Must provide an API key or an Authorization bearer token` and
  `InvalidSignature`. A request its token does not allow is answered 403,
  in the envelope: `Forbidden: Access to collection ... is required`,
  `Forbidden: Write access to collection ... is required` or
  `Forbidden: Global access is required`. A token that may read a
  collection that is not there is answered 404, as the key is. Asked
  `GET /collections`, it is answered the collections it may read, and no
  others. What a token is allowed is read from Qdrant's source at 1.19.1
  (`lib/storage/src/rbac/ops_checks.rs`), and what each refusal is
  answered from a Qdrant of 1.19.1. The tests hold both.
- `GET /collections` answers `{"collections": [...]}`, each a `name`. It
  changes nothing.
- A scroll or a query of a collection that is not there is answered 404
  (`Not found: Collection ... doesn't exist!`). The reference says a failure
  is a 4XX, and does not say which: that is read from Qdrant's issues, and
  the tests hold it, since they search a Qdrant that has no collection.
- `POST /collections/{name}/points/scroll` takes a `limit`, a `filter`, an
  `offset`, `with_payload` (true, false, or the members wanted) and
  `with_vector`. It answers `{"points": [...], "next_page_offset": ...}`:
  the points in the order of their ids, each an `id` with its `payload` and
  its `vector` where asked for, and the id the next page begins at, which is
  given as that page's `offset` and is null on the last page.
- `POST /collections/{name}/points/query` takes a `query`, which is a
  vector, a `limit`, a `score_threshold`, a `filter` and `with_payload`. It
  answers `{"points": [...]}`, each an `id`, a `version`, a `score` and,
  only when asked for, its `payload`. The reference's examples answer the
  best first, which the reader rests on and the tests hold. With a threshold
  the points answered score "better than this threshold": by an issue of
  Qdrant's own client, a point that scores exactly the threshold is not
  answered, where the in-memory store answers it.
- `POST /collections/{name}/points/query/groups` takes what a query takes
  and, beside it, `group_by`, the payload member whose value a group is of,
  which is a string or an integer, and `group_size`, the most points
  answered of one group. Its `limit` is the most groups, and
  not the most points. It answers `{"groups": [...]}`, each an `id`, which
  is the member's value, and its `hits`, each what a query answers of a
  point. The documentation says the groups come in the order of each one's
  best point, which the reader does not rest on: it folds and sorts what it
  is answered. There is no call that asks several of these at once.
- A filter is `{"must": [...], "must_not": [...]}`: every condition of
  `must` holds of a point it keeps, and none of `must_not`. The condition
  `{"key": ..., "match": {"value": ...}}` holds where the member is that
  value, or is a list with it among its items.
  `{"key": ..., "match": {"any": [...]}}` holds where the member, or any
  item of the list it is, is one of those listed.
"""

import asyncio
import hashlib
from collections.abc import AsyncIterator, Sequence
from dataclasses import dataclass, replace
from typing import Final, final, override

import httpx
from pydantic import BaseModel, JsonValue, TypeAdapter
from xynolog.identifiers import KbDid, ResourceId
from xynolog.model import json_value

from xynolog_vectors.merge import merge_by_resource
from xynolog_vectors.payload import STAMP_MEMBERS, Payload, result_of, stamp_of
from xynolog_vectors.store import (
    CollectionAbsent,
    ResourceStamp,
    SearchFilter,
    SearchOptions,
    VectorReader,
    VectorSearchResult,
)

__all__ = ["QdrantVectorReader"]

type _Body = dict[str, JsonValue]
"""The JSON object a request carries."""


@final
@dataclass(frozen=True, slots=True, kw_only=True)
class _Collection:
    """One of a knowledge base's collections, under the name Qdrant keeps it by."""

    name: str

    def at(self, call: str = "") -> str:
        """The path of the collection, or of one of its calls."""
        return f"/collections/{self.name}{call}"


@final
@dataclass(frozen=True, slots=True, kw_only=True)
class _Index:
    """The collections of one knowledge base's index that a reader searches."""

    resources: _Collection
    annotations: _Collection


def _index_of(kb: KbDid) -> _Index:
    """The collections of the knowledge base whose DID is `kb`.

    Each is named by the SHA-256 of the DID's UTF-8 bytes, in lower-case hex, a hyphen and its word.
    """
    hashed = hashlib.sha256(kb.encode("utf-8")).hexdigest()
    return _Index(resources=_Collection(name=f"{hashed}-resources"), annotations=_Collection(name=f"{hashed}-annotations"))


# How long a request may take: an answer five minutes, and reaching the server ten seconds. They are the times
# of the Smelter's Qdrant store (`xynolog-vectors-drivers`' `qdrant::ANSWER_WITHIN` and `REACH_WITHIN`), whose
# census holds them equal to these.
_TIMEOUT: Final = httpx.Timeout(300.0, connect=10.0)

# The status Qdrant answers when asked to read a collection it does not have.
_NOT_THERE: Final = 404

# How many chunks of a resource ask at once for the resources nearest them: each is a request of its own.
_ALIKE_AT_ONCE: Final = 8

# How many points one page of a scroll of vectors asks for.
_VECTOR_PAGE: Final = 256

_OBJECT: Final = TypeAdapter[dict[str, JsonValue]](dict[str, JsonValue])


class _Point(BaseModel, frozen=True):
    """A point as a scroll answers one: its payload and its vector, each where it was asked for."""

    payload: Payload | None = None
    vector: list[float] | None = None


class _Page(BaseModel, frozen=True):
    """One page of a scroll, and the id the next page begins at, which is `None` on the last."""

    points: list[_Point]
    next_page_offset: int | str | None = None


class _Scored(BaseModel, frozen=True):
    """A point as a query answers one that was asked for its payload."""

    score: float
    payload: Payload


class _Found(BaseModel, frozen=True):
    """What one query answers."""

    points: list[_Scored]


class _Group(BaseModel, frozen=True):
    """One group of a grouped query: the points of one resource that it answers, the best first."""

    hits: list[_Scored]


class _Grouped(BaseModel, frozen=True):
    """What a grouped query answers."""

    groups: list[_Group]


def _result(response: httpx.Response) -> JsonValue:
    """What Qdrant answered, out of the envelope every answer comes in.

    Raises for an answer that is no success, with its status and its body.
    """
    asked = f"{response.request.method} {response.request.url.path}"
    if not response.is_success:
        raise RuntimeError(f"Qdrant answered {response.status_code} to {asked}: {response.text}")
    answered = _OBJECT.validate_python(json_value(response.content))
    if "result" not in answered:
        raise RuntimeError(f"Qdrant's answer to {asked} has no result: {response.text}")
    return answered["result"]


async def _read(client: httpx.AsyncClient, path: str, body: _Body) -> JsonValue:
    """What Qdrant answers a scroll or a query of one collection.

    Where Qdrant answers that the collection is not there, the failure says
    so in words: no store has made it yet.
    """
    response = await client.post(path, json=body)
    if response.status_code == _NOT_THERE:
        answered = f"it answered {response.status_code} to POST {path}"
        raise CollectionAbsent(f"Qdrant has no such collection ({answered}): no store has made it yet")
    return _result(response)


async def _pages(client: httpx.AsyncClient, collection: _Collection, asked: _Body) -> AsyncIterator[list[_Point]]:
    """The pages of a scroll, in order, each asked for once the one before it has been read."""
    body: _Body = {**asked}
    while True:
        page = _Page.model_validate(await _read(client, collection.at("/points/scroll"), body))
        yield page.points
        if page.next_page_offset is None:
            return
        body["offset"] = page.next_page_offset


def _said(point: _Point) -> Payload:
    """What a point says of itself. A point answered with no payload says nothing."""
    return {} if point.payload is None else point.payload


def _equal(member: str, value: str) -> JsonValue:
    """The condition that a payload's member is `value`, or is a list with `value` in it."""
    return {"key": member, "match": {"value": value}}


def _any_of(member: str, values: Sequence[str]) -> JsonValue:
    """The condition that a payload's member, or an item of the list it is, is one of `values`."""
    listed: list[JsonValue] = [*values]
    return {"key": member, "match": {"any": listed}}


def _points_of(resource_id: ResourceId) -> _Body:
    """The filter that holds of the points that name a resource, and of no others."""
    return {"must": [_equal("resourceId", str(resource_id))]}


def _conditions(stated: SearchFilter | None) -> _Body | None:
    """A search's filter, as Qdrant takes one. `None` where it filters nothing."""
    if stated is None:
        return None
    must: list[JsonValue] = []
    if stated.entity_types:
        must.append(_any_of("entityTypes", stated.entity_types))
    if stated.resource_id is not None:
        must.append(_equal("resourceId", str(stated.resource_id)))
    if stated.motivation is not None:
        must.append(_equal("motivation", stated.motivation))
    must_not: list[JsonValue] = []
    if stated.exclude_resource_id is not None:
        must_not.append(_equal("resourceId", str(stated.exclude_resource_id)))
    if stated.exclude_entity_types:
        must_not.append(_any_of("entityTypes", stated.exclude_entity_types))
    conditions: _Body = {}
    if must:
        conditions["must"] = must
    if must_not:
        conditions["must_not"] = must_not
    return conditions or None


def _query(embedding: Sequence[float], limit: int, options: SearchOptions, conditions: _Body | None) -> _Body:
    """One query's body: the points nearest `embedding`, at most `limit` of them, each with its payload."""
    vector: list[JsonValue] = [*embedding]
    body: _Body = {"query": vector, "limit": limit, "with_payload": True}
    if options.score_threshold is not None:
        body["score_threshold"] = options.score_threshold
    if conditions is not None:
        body["filter"] = conditions
    return body


async def _search(
    client: httpx.AsyncClient, collection: _Collection, embedding: Sequence[float], options: SearchOptions
) -> list[VectorSearchResult]:
    """The points of one collection nearest `embedding`, best first."""
    body = _query(embedding, options.limit, options, _conditions(options.filter))
    found = _Found.model_validate(await _read(client, collection.at("/points/query"), body))
    return [result_of(point.payload, point.score) for point in found.points]


async def _search_alike(
    client: httpx.AsyncClient, resources: _Collection, resource_id: ResourceId, options: SearchOptions
) -> list[VectorSearchResult]:
    """The resources most like one, best first, by the vectors its own chunks have in `resources`."""
    own: _Body = {"limit": _VECTOR_PAGE, "filter": _points_of(resource_id), "with_payload": False, "with_vector": True}
    vectors: list[list[float]] = []
    async for page in _pages(client, resources, own):
        for point in page:
            if point.vector is None:
                raise RuntimeError(f"Qdrant answered a point of {resource_id} without the vector it was asked for")
            vectors.append(point.vector)
    if not vectors:
        return []

    # The resource itself is never answered, whatever the caller's filter says of it.
    stated = SearchFilter() if options.filter is None else options.filter
    conditions = _conditions(replace(stated, exclude_resource_id=resource_id))
    turns = asyncio.Semaphore(_ALIKE_AT_ONCE)

    async def nearest(vector: Sequence[float]) -> list[VectorSearchResult]:
        """The best point of each of the resources nearest one chunk, as many resources as the caller's limit."""
        # Grouped by resource, one point to a group: the limit counts resources, as the caller's does.
        body: _Body = {**_query(vector, options.limit, options, conditions), "group_by": "resourceId", "group_size": 1}
        async with turns:
            answered = _Grouped.model_validate(await _read(client, resources.at("/points/query/groups"), body))
        return [result_of(hit.payload, hit.score) for group in answered.groups for hit in group.hits]

    found = await asyncio.gather(*(nearest(vector) for vector in vectors))
    return merge_by_resource([hit for hits in found for hit in hits])[: options.limit]


@final
class QdrantVectorReader(VectorReader):
    """The index of the knowledge base whose DID is `kb`, in the Qdrant at `host` and `port`, as a service that only searches asks it.

    It makes nothing in the Qdrant: no collection, no index of a payload
    member, no point. Connecting asks the Qdrant which collections it has,
    which changes nothing, and raises where the Qdrant cannot be reached or
    refuses `token`. A reader is told no width, and asks no embedding
    provider anything. Its token need only read the knowledge base's three
    collections.

    A read of a collection that is not there raises `CollectionAbsent`. The
    Smelter makes the collections, and until it has, there is no index to
    ask. Qdrant answers a scroll or a query of such a collection with the
    status 404, and that status alone is read so: every other failure of a
    read is raised as it failed.
    """

    def __init__(self, *, host: str, port: int, kb: KbDid, token: str) -> None:
        self._origin: Final = f"http://{host}:{port}"
        self._index: Final = _index_of(kb)
        self._token: Final = token
        self._client: httpx.AsyncClient | None = None

    @override
    async def connect(self) -> None:
        # The address a caller names is the address asked: no proxy of the environment stands between.
        client = httpx.AsyncClient(base_url=self._origin, headers={"api-key": self._token}, timeout=_TIMEOUT, trust_env=False)
        try:
            _result(await client.get("/collections"))
        except BaseException:
            await client.aclose()
            raise
        previous, self._client = self._client, client
        if previous is not None:
            await previous.aclose()

    @override
    async def disconnect(self) -> None:
        client, self._client = self._client, None
        if client is not None:
            await client.aclose()

    def _reached(self) -> httpx.AsyncClient:
        if self._client is None:
            raise RuntimeError("the Qdrant index is not connected: `connect` it")
        return self._client

    @override
    async def search_resources(self, embedding: Sequence[float], options: SearchOptions) -> list[VectorSearchResult]:
        return await _search(self._reached(), self._index.resources, embedding, options)

    @override
    async def search_annotations(self, embedding: Sequence[float], options: SearchOptions) -> list[VectorSearchResult]:
        return await _search(self._reached(), self._index.annotations, embedding, options)

    @override
    async def search_by_resource(self, resource_id: ResourceId, options: SearchOptions) -> list[VectorSearchResult]:
        return await _search_alike(self._reached(), self._index.resources, resource_id, options)

    @override
    async def get_resource_stamp(self, resource_id: ResourceId) -> ResourceStamp | None:
        wanted: list[JsonValue] = [*STAMP_MEMBERS]
        asked: _Body = {"limit": 1, "with_payload": wanted, "with_vector": False, "filter": _points_of(resource_id)}
        page = _Page.model_validate(await _read(self._reached(), self._index.resources.at("/points/scroll"), asked))
        return stamp_of(_said(page.points[0])) if page.points else None
