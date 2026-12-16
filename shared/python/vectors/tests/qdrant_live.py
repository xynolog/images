"""The Qdrant reader, held against a real Qdrant whose index this module puts there itself, as the payload table states it.

Not collected with the package's tests, which need no database: run as
`uv run pytest tests/qdrant_live.py`, told where a Qdrant is by `QDRANT_HOST`,
whose HTTP API is asked on port 6333, and the API key it was run with by
`QDRANT_API_KEY`. It is a Qdrant run as the launcher runs one, with that key
and its JWT access control on (`QDRANT__SERVICE__API_KEY`,
`QDRANT__SERVICE__JWT_RBAC=true`). A run without either variable fails and
says why. It is not skipped: a reader nothing ran against a database is a
reader nothing is known of.

Every collection of the Qdrant is deleted before each case. Point it at no
Qdrant that holds anything to keep.

The Smelter writes the index, in Rust. So the index a reader is asked of
here is put in the Qdrant by this module's own requests, as
`protocol/specs/src/vectors/payload-cases.json` states it: each knowledge
base's collections made as its `collections` states them and named as its
`collectionsNamed` cases name them, and each point its stored cases state
kept under its `qdrantId`, with its vector and exactly its `payload`. Those
requests present the Smelter's token, as the Smelter's own do. What the
reader then answers is held to what the same table states: each point's
result by a search with its own vector, a resource's stamp, an annotation's
motivation by a search that filters on it, and the resources most like one.

The rest is what only a Qdrant shows of a reader: that connecting it makes
no collection, by the collections the Qdrant then says it has; that a search
of a collection that is not there fails, says so, and makes none; that a
reader of one knowledge base finds none of another's points on the same
Qdrant; and that a search which fails for another reason is raised as
Qdrant answered it.

Every request a reader makes presents its knowledge base's Librarian's
token, which this module mints from the key, as the launcher mints each
service's: what each case of `protocol/specs/src/vectors/token-cases.json`
states is what is minted for its knowledge base, or the case fails. What
Qdrant allows the Librarian's token is held here: it reads its knowledge
base's collections, and is refused every request of another's and every
write; asked which collections there are, it is answered its own alone. A
request with no token is refused, and so is every request of a reader whose
token another key signed. Whether the Qdrant is ready is answered with no
token. This module's own requests that read and clear the Qdrant present
the key.
"""

import base64
import hashlib
import hmac
import json
import os
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Final, Literal, final

import httpx
import pytest
from aio import run
from pydantic import JsonValue, TypeAdapter
from spec import SPEC, JsonObject, objects, read, text, thing
from store_contract import (
    ANNOTATION_STORED,
    PAYLOAD_CASES,
    POINT,
    RESOURCE_STORED,
    only,
    part,
    resource,
    same_results,
    vector,
    width_of,
    written_stamp,
)
from xynolog.identifiers import KbDid, ResourceId

from xynolog_vectors.qdrant import QdrantVectorReader
from xynolog_vectors.store import CollectionAbsent, SearchFilter, SearchOptions

PORT: Final = 6333

FIVE: Final = SearchOptions(limit=5)

TABLE: Final = read(SPEC / "vectors/payload-cases.json")
COLLECTIONS: Final = {role: thing(stated, role) for role, stated in thing(TABLE["collections"], "collections").items()}
"""What the table states of each collection: of resources' chunks, of annotations, and of what is remembered of each declined resource."""

NAMED: Final = [
    thing(case["collectionsNamed"], "collectionsNamed") for case in objects(TABLE["cases"], "cases") if "collectionsNamed" in case
]
"""Each knowledge base the table names the collections of, with their names. The first two are the knowledge bases of these cases."""

KB: Final = KbDid(text(NAMED[0]["kb"], "kb"))
OTHER_KB: Final = KbDid(text(NAMED[1]["kb"], "kb"))
"""The knowledge base most cases here are of, and another, on the same Qdrant."""

RESOURCES_STORED: Final = [thing(case["resourceStored"], "resourceStored") for case in PAYLOAD_CASES if "resourceStored" in case]
"""Each resource the table states the points of, in the table's order."""

TOKEN_CASES: Final = objects(read(SPEC / "vectors/token-cases.json")["cases"], "cases")
"""Each knowledge base the token table states, with the claims of the two tokens minted for it."""

type Service = Literal["smelter", "librarian"]
SERVICES: Final[tuple[Service, ...]] = ("smelter", "librarian")
"""The services a token is minted for: each case states the claims of one for each."""

HEADER: Final[JsonObject] = {"alg": "HS256", "typ": "JWT"}
"""What a token says it is: a JSON Web Token, signed by HMAC with SHA-256."""

WAIT: Final = {"wait": "true"}
"""Said with each write here: Qdrant answers once the change is made, so the reads that follow see it."""

_OBJECT: Final = TypeAdapter[JsonObject](JsonObject)
_JSON: Final = TypeAdapter[JsonValue](JsonValue)


def host() -> str:
    """Where the Qdrant is. A run that was not told fails here, and says why."""
    stated = os.environ.get("QDRANT_HOST")
    assert stated, "QDRANT_HOST is not set: these cases run against a real Qdrant, and are told where it is"
    return stated


def key() -> str:
    """The API key the Qdrant was run with. A run that was not told fails here, and says why."""
    stated = os.environ.get("QDRANT_API_KEY")
    assert stated, "QDRANT_API_KEY is not set: these cases run against a Qdrant run with an API key, and are told the key"
    return stated


def names_of(kb: KbDid) -> dict[str, str]:
    """The name of each collection of the knowledge base whose DID is `kb`, by its word, in the order the table states them.

    The SHA-256 of the DID's UTF-8 bytes, in lower-case hex, a hyphen and the word.
    """
    hashed = hashlib.sha256(kb.encode("utf-8")).hexdigest()
    return {word: f"{hashed}-{word}" for word in COLLECTIONS}


# ── Tokens ─────────────────────────────────────────────────────────────


def claims_for(kb: KbDid) -> JsonObject:
    """The claims of the token each service presents for the knowledge base whose DID is `kb`, by the service.

    The Smelter's may do anything: it makes and deletes collections, which
    Qdrant allows nothing less. The Librarian's may read each of the
    knowledge base's collections, named as the payload table names them, in
    the order that table states them, and nothing else.
    """
    readable: list[JsonValue] = [{"collection": name, "access": "r"} for name in names_of(kb).values()]
    return {"smelter": {"access": "m"}, "librarian": {"access": readable}}


def encoded(raw: bytes) -> str:
    """`raw` in base64url, without the padding: as each part of a token is written."""
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def decoded(part: str) -> JsonValue:
    """The JSON a part of a token holds."""
    return _JSON.validate_json(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


def compact(value: JsonValue) -> bytes:
    """`value` as JSON, with no space between its parts."""
    return json.dumps(value, separators=(",", ":")).encode("utf-8")


def minted(claims: JsonValue, signer: str) -> str:
    """A token that says `claims` and no more, signed with the key `signer`."""
    signed = f"{encoded(compact(HEADER))}.{encoded(compact(claims))}"
    signature = hmac.new(signer.encode("utf-8"), signed.encode("ascii"), hashlib.sha256).digest()
    return f"{signed}.{encoded(signature)}"


def token(service: Service, kb: KbDid) -> str:
    """The token `service` presents for the knowledge base whose DID is `kb`, signed with the Qdrant's key."""
    return minted(claims_for(kb)[service], key())


def readable_by(case: JsonObject) -> list[str]:
    """The collections a case's Librarian may read, as its claims name them."""
    claims = thing(thing(case["claims"], "claims")["librarian"], "librarian")
    return [text(each["collection"], "collection") for each in objects(claims["access"], "access")]


# ── Asking the Qdrant ──────────────────────────────────────────────────


def presenting(headers: dict[str, str]) -> httpx.AsyncClient:
    """A way to the Qdrant of this module's own, whose every request carries `headers`."""
    return httpx.AsyncClient(base_url=f"http://{host()}:{PORT}", headers=headers, timeout=30.0, trust_env=False)


def qdrant() -> httpx.AsyncClient:
    """This module's own way to the Qdrant, presenting the key: what it reads there is not read through the reader."""
    return presenting({"api-key": key()})


def refusal(response: httpx.Response) -> str:
    """What the Qdrant said went wrong, in a refusal of 403 in its envelope."""
    assert response.status_code == 403, f"{response.request.url.path} answered {response.status_code}: {response.text}"
    return text(thing(_OBJECT.validate_json(response.content)["status"], "status")["error"], "error")


def answered(response: httpx.Response) -> JsonObject:
    """The `result` of an answer of the Qdrant's, which is a success and an object."""
    assert response.is_success, f"{response.request.url.path} answered {response.status_code}: {response.text}"
    return thing(_OBJECT.validate_json(response.content)["result"], "result")


def done(response: httpx.Response) -> None:
    """Fail unless the Qdrant answered a success."""
    assert response.is_success, f"{response.request.method} {response.request.url.path} answered {response.status_code}: {response.text}"


async def collections() -> list[str]:
    """The name of every collection the Qdrant itself says it has."""
    async with qdrant() as http:
        listed = answered(await http.get("/collections"))
    return sorted(text(each["name"], "name") for each in objects(listed["collections"], "collections"))


async def cleared() -> None:
    """Delete every collection, of every knowledge base, by this module's own requests: as a Qdrant whose volume was wiped is."""
    async with qdrant() as http:
        for name in await collections():
            response = await http.delete(f"/collections/{name}")
            assert response.is_success, f"deleting {name} answered {response.status_code}: {response.text}"
    assert await collections() == []


async def points(collection: str) -> dict[str, JsonValue]:
    """Every point of a collection as the Qdrant itself answers it: its payload, by its id."""
    asked = {"limit": 100, "with_payload": True, "with_vector": False}
    async with qdrant() as http:
        page = answered(await http.post(f"/collections/{collection}/points/scroll", json=asked))
    assert page.get("next_page_offset") is None, f"{collection} holds more points than one case puts there"
    return {text(point["id"], "id"): point["payload"] for point in objects(page["points"], "points")}


# ── Putting the index there, as the payload table states it ────────────


@final
@dataclass(frozen=True, slots=True, kw_only=True)
class Stored:
    """One point the payload table states: the id it is kept under, its vector, its payload, and what a search with its vector answers."""

    id: str
    vector: list[float]
    payload: JsonObject
    result: JsonValue


def of_a_resource(given: JsonObject) -> list[Stored]:
    """The points of a resource the table states, one for each chunk, in the chunks' order: each with its chunk's vector."""
    only(given, RESOURCE_STORED, "resourceStored")
    stored: list[Stored] = []
    for chunk, point in zip(objects(given["chunks"], "chunks"), objects(given["points"], "points"), strict=True):
        only(point, POINT, "a point")
        stored.append(
            Stored(
                id=text(point["qdrantId"], "qdrantId"),
                vector=vector(chunk["embedding"], "embedding"),
                payload=thing(point["payload"], "payload"),
                result=point["result"],
            )
        )
    return stored


def of_an_annotation(given: JsonObject) -> Stored:
    """The point of an annotation the table states, with the vector of the text it quotes."""
    only(given, ANNOTATION_STORED, "annotationStored")
    point = thing(given["point"], "point")
    only(point, POINT, "the point")
    return Stored(
        id=text(point["qdrantId"], "qdrantId"),
        vector=vector(given["embedding"], "embedding"),
        payload=thing(point["payload"], "payload"),
        result=point["result"],
    )


async def made(kb: KbDid, width: int) -> None:
    """Make the collections of `kb` as the table states them, presenting the Smelter's token, as the Smelter makes them.

    Each is as wide as the table states, and `width` where it states none:
    as wide as the embedding provider's vectors. Each payload member the
    table states an index of is indexed.
    """
    async with presenting({"api-key": token("smelter", kb)}) as smelter:
        for word, name in names_of(kb).items():
            stated = COLLECTIONS[word]
            size = stated.get("size", width)
            done(await smelter.put(f"/collections/{name}", json={"vectors": {"size": size, "distance": stated["distance"]}}))
            for member, kind in thing(stated["indexes"], "indexes").items():
                index: JsonObject = {"field_name": member, "field_schema": kind}
                done(await smelter.put(f"/collections/{name}/index", json=index, params=WAIT))


async def put(kb: KbDid, word: str, stored: Sequence[Stored]) -> None:
    """Put points in a collection of `kb`, each under its id, with its vector and its payload, presenting the Smelter's token."""
    listed: list[JsonValue] = []
    for point in stored:
        numbers: list[JsonValue] = [*point.vector]
        listed.append({"id": point.id, "vector": numbers, "payload": point.payload})
    async with presenting({"api-key": token("smelter", kb)}) as smelter:
        done(await smelter.put(f"/collections/{names_of(kb)[word]}/points", json={"points": listed}, params=WAIT))


def reader(kb: KbDid = KB) -> QdrantVectorReader:
    """A reader of a knowledge base's index in the Qdrant, presenting its Librarian's token, not yet connected."""
    return QdrantVectorReader(host=host(), port=PORT, kb=kb, token=token("librarian", kb))


# ── What a reader finds ────────────────────────────────────────────────


@pytest.mark.parametrize("given", part("resourceStored"))
def test_each_chunk_of_a_resource_is_found_and_its_stamp_read_as_the_table_states(given: JsonObject) -> None:
    stored = of_a_resource(given)

    async def whole() -> None:
        await cleared()
        await made(KB, width_of(given, "resourceStored"))
        await put(KB, "resources", stored)
        reading = reader()
        await reading.connect()
        try:
            # Each point is found by a search with its own vector, and scores 1.
            for point in stored:
                same_results(await reading.search_resources(point.vector, SearchOptions(limit=1)), [point.result], f"the point {point.id}")
            stamp = await reading.get_resource_stamp(resource(given))
            assert stamp is not None
            assert written_stamp(stamp) == given["stamp"]
            assert await reading.get_resource_stamp(ResourceId("res-none")) is None
            assert await reading.search_annotations(stored[0].vector, FIVE) == []
        finally:
            await reading.disconnect()

    run(whole())


@pytest.mark.parametrize("given", part("annotationStored"))
def test_an_annotation_is_found_by_its_motivation_as_the_table_states(given: JsonObject) -> None:
    stored = of_an_annotation(given)

    async def whole() -> None:
        await cleared()
        await made(KB, width_of(given, "annotationStored"))
        await put(KB, "annotations", [stored])
        reading = reader()
        await reading.connect()
        try:
            # A result does not say an annotation's motivation: a search that filters on it shows it is read.
            of_its_motivation = SearchOptions(limit=1, filter=SearchFilter(motivation=text(given["motivation"], "motivation")))
            same_results(await reading.search_annotations(stored.vector, of_its_motivation), [stored.result], "the annotation's point")
            assert await reading.search_resources(stored.vector, FIVE) == []
        finally:
            await reading.disconnect()

    run(whole())


def test_a_search_by_a_resources_own_vectors_finds_each_other_resource_once_by_its_nearest_chunk() -> None:
    # Searched by a resource of one chunk: each other resource has one chunk of that vector, which is its nearest.
    (searched,) = [given for given in RESOURCES_STORED if len(objects(given["chunks"], "chunks")) == 1][:1]
    (by,) = of_a_resource(searched)
    others = [given for given in RESOURCES_STORED if given is not searched]
    expected: list[JsonValue] = []
    for given in others:
        (nearest,) = [point for point in of_a_resource(given) if point.vector == by.vector]
        expected.append(nearest.result)
    widths = {width_of(given, "resourceStored") for given in RESOURCES_STORED}

    async def whole() -> None:
        await cleared()
        (width,) = widths
        await made(KB, width)
        await put(KB, "resources", [point for given in RESOURCES_STORED for point in of_a_resource(given)])
        reading = reader()
        await reading.connect()
        try:
            # The limit counts resources: one place for each, however many of its chunks are near.
            found = await reading.search_by_resource(resource(searched), SearchOptions(limit=len(others)))
            # They score the same, and the order of a tie is no reader's to state.
            in_order = sorted(found, key=lambda each: str(each.resource_id))
            same_results(in_order, sorted(expected, key=lambda each: text(thing(each, "result")["resourceId"], "resourceId")), "alike")
        finally:
            await reading.disconnect()

    run(whole())


@pytest.mark.parametrize("given", part("collectionsNamed"))
def test_a_reader_searches_the_collections_named_for_its_knowledge_base_as_the_table_states(given: JsonObject) -> None:
    kb = KbDid(text(given["kb"], "kb"))
    names = thing(given["names"], "names")
    # The names this module makes and mints a token for are the table's.
    assert names_of(kb) == names
    first = of_a_resource(RESOURCES_STORED[0])

    async def whole() -> None:
        await cleared()
        await made(kb, width_of(RESOURCES_STORED[0], "resourceStored"))
        await put(kb, "resources", first)
        assert await collections() == sorted(names_of(kb).values())
        reading = reader(kb)
        await reading.connect()
        try:
            same_results(await reading.search_resources(first[0].vector, SearchOptions(limit=1)), [first[0].result], "its point")
        finally:
            await reading.disconnect()

    run(whole())


def test_a_reader_of_one_knowledge_base_finds_none_of_anothers_points_on_the_same_qdrant() -> None:
    ones, others = RESOURCES_STORED[0], RESOURCES_STORED[1]

    async def whole() -> None:
        await cleared()
        for kb, given in ((KB, ones), (OTHER_KB, others)):
            await made(kb, width_of(given, "resourceStored"))
            await put(kb, "resources", of_a_resource(given))
        assert await collections() == sorted([*names_of(KB).values(), *names_of(OTHER_KB).values()])
        for kb, own, not_own in ((KB, ones, others), (OTHER_KB, others, ones)):
            reading = reader(kb)
            await reading.connect()
            try:
                found = await reading.search_resources(of_a_resource(own)[0].vector, FIVE)
                assert {each.resource_id for each in found} == {resource(own)}
                assert await reading.get_resource_stamp(resource(not_own)) is None
                stamp = await reading.get_resource_stamp(resource(own))
                assert stamp is not None
                assert written_stamp(stamp) == own["stamp"]
            finally:
                await reading.disconnect()

    run(whole())


def test_a_reader_that_connects_makes_no_collection() -> None:
    async def whole() -> None:
        await cleared()
        reading = reader()
        await reading.connect()
        try:
            assert await collections() == []
        finally:
            await reading.disconnect()

    run(whole())


def test_a_search_of_a_collection_that_is_not_there_fails_saying_so_and_makes_none() -> None:
    async def whole() -> None:
        await cleared()
        reading = reader()
        await reading.connect()
        try:
            with pytest.raises(CollectionAbsent, match=r"no such collection"):
                await reading.search_resources([1.0, 0.0], FIVE)
            with pytest.raises(CollectionAbsent, match=r"no such collection"):
                await reading.search_annotations([1.0, 0.0], FIVE)
            with pytest.raises(CollectionAbsent, match=r"no such collection"):
                await reading.search_by_resource(ResourceId("res-a"), FIVE)
            with pytest.raises(CollectionAbsent, match=r"no such collection"):
                await reading.get_resource_stamp(ResourceId("res-a"))
            assert await collections() == []
        finally:
            await reading.disconnect()

    run(whole())


def test_a_search_that_fails_for_another_reason_is_raised_as_qdrant_answered_it() -> None:
    # The collections are there, as wide as two numbers. A vector of three is one the Qdrant refuses, and
    # that is no answer of a collection that is not there.
    async def whole() -> None:
        await cleared()
        await made(KB, 2)
        reading = reader()
        await reading.connect()
        try:
            resources = names_of(KB)["resources"]
            with pytest.raises(RuntimeError, match=rf"Qdrant answered \d+ to POST /collections/{resources}/points/query"):
                await reading.search_resources([1.0, 0.0, 0.0], FIVE)
        finally:
            await reading.disconnect()

    run(whole())


# ── Tokens ─────────────────────────────────────────────────────────────

CASE: Final = ("why", "kb", "claims")
"""Every member a case of the token table may have. A member that is none of these is one nothing here would read."""


def token_cases() -> list[object]:
    """Each case of the token table, named in a test's id by why the case is there."""
    return [pytest.param(case, id=text(case["why"], "why")) for case in TOKEN_CASES]


def neighbours() -> list[object]:
    """Each case of the token table, with the case after it, the last with the first: two knowledge bases on one Qdrant."""
    return [
        pytest.param(case, TOKEN_CASES[(at + 1) % len(TOKEN_CASES)], id=text(case["why"], "why")) for at, case in enumerate(TOKEN_CASES)
    ]


@pytest.mark.parametrize("case", token_cases())
def test_the_tokens_minted_for_a_knowledge_base_state_what_the_table_states(case: JsonObject) -> None:
    only(case, CASE, "a case of the token table")
    stated = thing(case["claims"], "claims")
    assert sorted(stated) == sorted(SERVICES), "a case states the claims of a token for each service, and of no other"
    assert claims_for(KbDid(text(case["kb"], "kb"))) == stated
    # A token says what it is and its claims, and nothing beside them, as Qdrant reads it.
    for service in SERVICES:
        header, claims, _ = token(service, KbDid(text(case["kb"], "kb"))).split(".")
        assert decoded(header) == HEADER
        assert decoded(claims) == stated[service]


@pytest.mark.parametrize(("case", "other"), neighbours())
def test_a_librarians_token_reads_its_own_collections_and_is_refused_every_other(case: JsonObject, other: JsonObject) -> None:
    kb, other_kb = KbDid(text(case["kb"], "kb")), KbDid(text(other["kb"], "kb"))
    own, others = readable_by(case), readable_by(other)
    first = of_a_resource(RESOURCES_STORED[0])
    query: list[JsonValue] = [*first[0].vector]

    async def whole() -> None:
        await cleared()
        for each in (kb, other_kb):
            await made(each, width_of(RESOURCES_STORED[0], "resourceStored"))
            await put(each, "resources", first)
        assert await collections() == sorted([*own, *others])
        async with presenting({"api-key": token("librarian", kb)}) as librarian:
            # Asked which collections there are, it is answered those it may read, and no others.
            listed = objects(answered(await librarian.get("/collections"))["collections"], "collections")
            assert sorted(text(each["name"], "name") for each in listed) == sorted(own)
            for name in own:
                answered(await librarian.get(f"/collections/{name}"))
                answered(await librarian.post(f"/collections/{name}/points/count", json={"exact": True}))
                answered(await librarian.post(f"/collections/{name}/points/scroll", json={"limit": 1}))
            for name in others:
                said = f"Forbidden: Access to collection {name} is required"
                assert refusal(await librarian.get(f"/collections/{name}")) == said
                assert refusal(await librarian.post(f"/collections/{name}/points/count", json={"exact": True})) == said
                assert refusal(await librarian.post(f"/collections/{name}/points/scroll", json={"limit": 1})) == said
                assert refusal(await librarian.post(f"/collections/{name}/points/query", json={"query": query, "limit": 1})) == said

        # Through the package: a reader of its own index finds what is there, and one of another's is refused.
        own_reader = QdrantVectorReader(host=host(), port=PORT, kb=kb, token=token("librarian", kb))
        astray = QdrantVectorReader(host=host(), port=PORT, kb=other_kb, token=token("librarian", kb))
        await own_reader.connect()
        await astray.connect()
        try:
            same_results(await own_reader.search_resources(first[0].vector, SearchOptions(limit=1)), [first[0].result], "its own")
            refused = rf"Qdrant answered 403 to POST /collections/{others[0]}/points/query: .*Forbidden: Access to collection"
            with pytest.raises(RuntimeError, match=refused):
                await astray.search_resources(first[0].vector, FIVE)
        finally:
            await astray.disconnect()
            await own_reader.disconnect()

    run(whole())


@pytest.mark.parametrize("case", token_cases())
def test_a_librarians_token_is_refused_every_write_and_every_change_of_a_collection(case: JsonObject) -> None:
    kb = KbDid(text(case["kb"], "kb"))
    own = readable_by(case)

    def writes(width: int) -> list[tuple[str, str, JsonObject]]:
        """Each write of a collection `width` numbers wide: a point put, taken and set, and a payload index asked for."""
        # As wide as the collection: Qdrant refuses a point of another width, with 400, before it asks who puts it.
        numbers: list[JsonValue] = [1.0 for _ in range(width)]
        return [
            ("PUT", "/points", {"points": [{"id": 1, "vector": numbers, "payload": {}}]}),
            ("POST", "/points/delete", {"points": [1]}),
            ("POST", "/points/payload", {"payload": {"entityTypes": []}, "filter": {"must": []}}),
            ("PUT", "/index", {"field_name": "resourceId", "field_schema": "keyword"}),
        ]

    async def whole() -> None:
        await cleared()
        await made(kb, 2)
        async with presenting({"api-key": token("librarian", kb)}) as librarian:
            # The Librarian's claims name the collections in the payload table's order, as `claims_for` does.
            for word, name in zip(COLLECTIONS, own, strict=True):
                # The width the table states, where it is fixed, and otherwise the one made here, two.
                fixed = COLLECTIONS[word].get("size")
                for method, call, body in writes(fixed if isinstance(fixed, int) else 2):
                    response = await librarian.request(method, f"/collections/{name}{call}", json=body, params=WAIT)
                    assert refusal(response) == f"Forbidden: Write access to collection {name} is required", f"{method} {call}"
                # Making, changing and deleting a collection is allowed a token that may do anything, and no other.
                changes: tuple[tuple[str, JsonObject | None], ...] = (
                    ("PATCH", {"metadata": {"stamp": {"model": "a-model"}}}),
                    ("DELETE", None),
                    ("PUT", {"vectors": {"size": 1, "distance": "Dot"}}),
                )
                for method, change in changes:
                    response = await librarian.request(method, f"/collections/{name}", json=change)
                    assert refusal(response) == "Forbidden: Global access is required", method
        assert await collections() == sorted(own)
        for name in own:
            assert await points(name) == {}

    run(whole())


def test_a_request_with_no_token_is_refused() -> None:
    async def whole() -> None:
        await cleared()
        await made(KB, 2)
        resources = names_of(KB)["resources"]
        async with presenting({}) as bare:
            for response in (
                await bare.get("/collections"),
                await bare.get(f"/collections/{resources}"),
                await bare.post(f"/collections/{resources}/points/query", json={"query": [1.0, 0.0], "limit": 1}),
                await bare.put(f"/collections/{resources}/points", json={"points": []}, params=WAIT),
            ):
                # In plain text, and in no envelope.
                assert (response.status_code, response.text) == (401, "Must provide an API key or an Authorization bearer token")

    run(whole())


def test_a_reader_whose_token_another_key_signed_is_refused_and_not_connected() -> None:
    async def whole() -> None:
        forged = minted(claims_for(KB)["librarian"], f"not-{key()}")
        reading = QdrantVectorReader(host=host(), port=PORT, kb=KB, token=forged)
        with pytest.raises(RuntimeError, match=r"Qdrant answered 403 to GET /collections: InvalidSignature$"):
            await reading.connect()
        with pytest.raises(RuntimeError, match="not connected"):
            await reading.search_resources([1.0, 0.0], FIVE)

    run(whole())


def test_whether_the_qdrant_is_ready_is_answered_with_no_token() -> None:
    async def whole() -> None:
        async with presenting({}) as bare:
            ready = await bare.get("/readyz")
        assert ready.status_code == 200, f"/readyz answered {ready.status_code}: {ready.text}"

    run(whole())
