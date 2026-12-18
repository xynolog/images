"""The Weaver's rules, held over histories nobody wrote.

`test_fold_cases.py` holds each rule of the fold to a history someone thought
to write. These hold what is to be so of every history, and of every way the
bus can deliver one: Hypothesis makes the histories, and shrinks one that
fails to the least that still does.

A history here is well formed, as a record is: a resource's first event is
its `yield:created`, its sequence numbers rise by one, and an annotation is
on one resource for good. A delivery of it keeps each resource's events in
their order and mixes the resources' in any, and delivers some events a
second time, at once or after later ones, as a stream that is resumed does.

The graph is held to two things. The first is the record's views, which the
rig folds from the record in the order it was recorded: a delivery in another
order, with events delivered twice, must leave the same graph. The second is
a fold written here, which shares nothing with the Weaver's and reads less of
each event: which resources there are, whether each is archived, its entity
types, which annotations are on it, and the one link each holds, the last one
added. A fold that agrees with itself and is wrong is caught by the second.
"""

import itertools
from collections.abc import Iterator, Sequence
from dataclasses import dataclass
from typing import Final, Literal, final

from aio import run
from hypothesis import example, given, settings
from hypothesis import strategies as st
from pydantic import JsonValue
from rig import Rig, added, archived, body_updated, created, event, link, removed, tag, tagged
from spec import JsonObject
from xynolog.types import SpecificResource
from xynolog_graph.interface import GraphDatabase, ResourceQuery

RESOURCES: Final = ("res-a", "res-b", "res-c")
ENTITY_TYPES: Final = ("Place", "County", "River")

type Kind = Literal["created", "archived", "unarchived", "tagged", "untagged", "added", "removed", "body-updated"]

_OF_A_NEW_RESOURCE: Final[tuple[Kind, ...]] = ("archived", "unarchived", "tagged", "untagged", "added")
_OF_AN_ANNOTATED_RESOURCE: Final[tuple[Kind, ...]] = (*_OF_A_NEW_RESOURCE, "removed", "body-updated")

# Every example runs a Weaver to rest several times over, so none is held to a time; and nothing is kept between
# runs, so a run reads no file a run before it wrote.
PROPERTY: Final = settings(max_examples=50, deadline=None, database=None)


@final
@dataclass(frozen=True, slots=True)
class Step:
    """One recorded event, and what the reference fold reads of it."""

    kind: Kind
    resource: str
    """The resource it is of."""
    sequence: int
    subject: str
    """The entity type or the annotation it names. Empty where it names neither."""
    starts_with: tuple[str, ...]
    """The entity types a created resource has from its first event."""
    links: tuple[tuple[str, str], ...]
    """What it does to its annotation's link, in order: `add` of the link a `mark:added` holds or a `mark:body-updated`
    adds, and `remove` of one a `mark:body-updated` removes, each with the resource the link is to."""
    recorded: JsonObject
    """The event, as the record holds it and the bus carries it."""


@final
@dataclass(frozen=True, slots=True)
class History:
    recorded: tuple[Step, ...]
    """Every event, with each resource's in the order they were recorded."""
    delivered: tuple[Step, ...]
    """What the bus delivers of them: each resource's in their order, the resources' mixed, and some delivered again."""

    def last(self) -> dict[str, int]:
        """The sequence number of each resource's last event."""
        return {step.resource: step.sequence for step in self.recorded}

    def as_recorded(self) -> Iterator[JsonObject]:
        return (step.recorded for step in self.recorded)

    def as_delivered(self) -> Iterator[JsonObject]:
        return (step.recorded for step in self.delivered)


def _tagging(value: str) -> tuple[JsonObject, str | None]:
    return tag(value), None


def _linking(to: str) -> tuple[JsonObject, str | None]:
    return link(to), to


_ITEMS: Final = st.one_of(st.sampled_from(ENTITY_TYPES).map(_tagging), st.sampled_from(RESOURCES).map(_linking))
"""A body item, and the resource it links to where it is a link."""
_OPERATIONS: Final = st.tuples(st.sampled_from(("add", "remove")), _ITEMS)


def _step(draw: st.DrawFn, kind: Kind, resource: str, sequence: int, made: list[str], minted: Iterator[int]) -> Step:
    """One event of `kind` for a resource. `made` is every annotation added to the resource so far, and is added to."""

    def of(subject: str, recorded: JsonObject, links: tuple[tuple[str, str], ...] = ()) -> Step:
        return Step(kind=kind, resource=resource, sequence=sequence, subject=subject, starts_with=(), links=links, recorded=recorded)

    match kind:
        case "archived":
            return of("", archived(resource, sequence))
        case "unarchived":
            return of("", event("mark:unarchived", resource, sequence, {}))
        case "tagged":
            entity_type = draw(st.sampled_from(ENTITY_TYPES))
            return of(entity_type, tagged(resource, sequence, entity_type))
        case "untagged":
            entity_type = draw(st.sampled_from(ENTITY_TYPES))
            return of(entity_type, event("mark:entity-tag-removed", resource, sequence, {"entityType": entity_type}))
        case "added":
            # One made before, which is added again, or a new one. An annotation is on one resource for good.
            again = draw(st.booleans()) if made else False
            annotation = draw(st.sampled_from(made)) if again else f"ann-{next(minted)}"
            if annotation not in made:
                made.append(annotation)
            tags = draw(st.lists(st.sampled_from(ENTITY_TYPES), unique=True, max_size=2))
            links = draw(st.lists(st.sampled_from(RESOURCES), max_size=1))
            return of(
                annotation,
                added(resource, sequence, annotation, *(tag(value) for value in tags), *(link(to) for to in links)),
                tuple(("add", to) for to in links),
            )
        case "removed":
            annotation = draw(st.sampled_from(made))
            return of(annotation, removed(resource, sequence, annotation))
        case "body-updated":
            annotation = draw(st.sampled_from(made))
            drawn = draw(st.lists(_OPERATIONS, min_size=1, max_size=3))
            operations: list[JsonValue] = [{"op": op, "item": item} for op, (item, _) in drawn]
            return of(
                annotation,
                body_updated(resource, sequence, annotation, *operations, at=f"2020-03-05T00:00:{sequence:02d}.000Z"),
                tuple((op, to) for op, (_, to) in drawn if to is not None),
            )
        case "created":
            raise AssertionError(f"{kind} is not an event of a resource that has been created")


@st.composite
def histories(draw: st.DrawFn) -> History:
    streams: list[list[Step]] = []
    minted = itertools.count(1)
    for resource in draw(st.lists(st.sampled_from(RESOURCES), min_size=1, max_size=len(RESOURCES), unique=True)):
        starts_with = tuple(draw(st.lists(st.sampled_from(ENTITY_TYPES), unique=True, max_size=len(ENTITY_TYPES))))
        entity_types: list[JsonValue] = [*starts_with]
        stream = [
            Step(
                kind="created",
                resource=resource,
                sequence=1,
                subject="",
                starts_with=starts_with,
                links=(),
                recorded=created(resource, entityTypes=entity_types),
            )
        ]
        made: list[str] = []
        for sequence in range(2, 2 + draw(st.integers(min_value=0, max_value=8))):
            kind = draw(st.sampled_from(_OF_AN_ANNOTATED_RESOURCE if made else _OF_A_NEW_RESOURCE))
            stream.append(_step(draw, kind, resource, sequence, made, minted))
        streams.append(stream)

    # Which stream each delivery is taken from: every stream's events in their order, and the streams' in any.
    turns = draw(st.permutations([index for index, stream in enumerate(streams) for _ in stream]))
    waiting = [iter(stream) for stream in streams]
    delivered = [next(waiting[index]) for index in turns]
    for _ in range(draw(st.integers(min_value=0, max_value=4))):
        # An event already delivered is delivered again: next, or after any number of later ones.
        again = draw(st.integers(min_value=0, max_value=len(delivered) - 1))
        delivered.insert(draw(st.integers(min_value=again + 1, max_value=len(delivered))), delivered[again])
    return History(recorded=tuple(step for stream in streams for step in stream), delivered=tuple(delivered))


def _rebound() -> History:
    """A reference bound to res-a, then bound again to res-b, whose earlier link is then removed: nothing is left to remove,
    and the reference keeps res-b. A Weaver that keeps no cursors applies it all a second time over the graph it left."""

    def of(kind: Kind, sequence: int, subject: str, recorded: JsonObject, links: tuple[tuple[str, str], ...] = ()) -> Step:
        return Step(kind=kind, resource="res-a", sequence=sequence, subject=subject, starts_with=(), links=links, recorded=recorded)

    def relinked(sequence: int, op: str, to: str) -> Step:
        updated = body_updated("res-a", sequence, "ann-1", {"op": op, "item": link(to)}, at=f"2020-03-05T00:00:{sequence:02d}.000Z")
        return of("body-updated", sequence, "ann-1", updated, ((op, to),))

    steps = (
        of("created", 1, "", created("res-a", entityTypes=[])),
        of("added", 2, "ann-1", added("res-a", 2, "ann-1", link("res-a")), (("add", "res-a"),)),
        of("archived", 3, "", archived("res-a", 3)),
        of("archived", 4, "", archived("res-a", 4)),
        relinked(5, "add", "res-b"),
        relinked(6, "remove", "res-a"),
    )
    return History(recorded=steps, delivered=steps)


type Held = dict[str, tuple[bool, list[str], dict[str, tuple[str, ...]]]]
"""What a graph holds, as far as the reference reads it: for each resource whether it is archived, its entity types and
the annotations on it, each with the resources its links are to."""


def folded(steps: Sequence[Step]) -> Held:
    """What a graph is to hold after these events. It shares nothing with the Weaver's fold."""
    is_archived: dict[str, bool] = {}
    entity_types: dict[str, set[str]] = {}
    annotations: dict[str, set[str]] = {}
    linked: dict[str, str | None] = {}
    """The resource each annotation's one link is to, if it holds one."""
    for step in steps:
        resource = step.resource
        match step.kind:
            case "created":
                is_archived[resource] = False
                entity_types[resource] = set(step.starts_with)
                annotations[resource] = set()
            case "archived":
                is_archived[resource] = True
            case "unarchived":
                is_archived[resource] = False
            case "tagged":
                entity_types[resource].add(step.subject)
            case "untagged":
                entity_types[resource].discard(step.subject)
            case "added":
                # An annotation added again while it is on the resource keeps the body it has.
                if step.subject not in annotations[resource]:
                    annotations[resource].add(step.subject)
                    linked[step.subject] = next((to for _, to in step.links), None)
            case "removed":
                annotations[resource].discard(step.subject)
            case "body-updated":
                # An update of an annotation that is not on the resource is passed by.
                if step.subject in annotations[resource]:
                    for op, to in step.links:
                        if op == "add":
                            linked[step.subject] = to
                        elif linked[step.subject] == to:
                            linked[step.subject] = None
    return {
        name: (
            is_archived[name],
            sorted(entity_types[name]),
            {annotation: tuple(filter(None, (linked[annotation],))) for annotation in annotations[name]},
        )
        for name in is_archived
    }


async def held(graph: GraphDatabase) -> Held:
    """What a graph holds, read as the reference states it."""
    resources: Held = {}
    for resource in (await graph.list_resources(ResourceQuery(limit=1_000))).resources:
        on_it: dict[str, tuple[str, ...]] = {}
        for annotation in await graph.get_resource_annotations(resource.id):
            body = annotation.body
            items = [] if body is None else body if isinstance(body, list) else [body]
            on_it[str(annotation.id)] = tuple(str(item.source) for item in items if isinstance(item, SpecificResource))
        resources[str(resource.id)] = (resource.archived is True, sorted(resource.entity_types or ()), on_it)
    return resources


async def as_the_record_says(rig: Rig, history: History) -> None:
    """The Weaver took every event, to the last of each resource, and refused none; and its graph is the views' and the reference's."""
    assert rig.weaver.follower.refused == 0
    assert rig.weaver.follower.stopped == frozenset()
    assert rig.applied() == history.last()
    await rig.same_as_the_views()
    assert await held(rig.graph) == folded(history.recorded)


@PROPERTY
@given(histories())
def test_however_a_history_is_delivered_the_graph_is_what_the_record_says(history: History) -> None:
    async def scenario() -> None:
        async with Rig() as rig:
            await rig.recorded(*history.as_recorded())
            rig.deliver(*history.as_delivered())
            await rig.settled()

            await as_the_record_says(rig, history)
            # How far each resource's log was taken was signalled as it rose, to its last event and never back.
            signalled = rig.signalled()
            assert {resource: max(taken) for resource, taken in signalled.items()} == history.last()
            assert all(taken == sorted(set(taken)) for taken in signalled.values())
            # And the Weaver's own check of the graph against the record finds nothing to repair in it.
            assert (await rig.weaver.reconcile()).divergent == 0

    run(scenario())


@PROPERTY
@given(histories())
def test_a_rebuild_of_everything_leaves_the_graph_the_history_left(history: History) -> None:
    async def scenario() -> None:
        async with Rig() as rig:
            await rig.recorded(*history.as_recorded())
            rig.deliver(*history.as_delivered())
            await rig.settled()

            rebuilt = await rig.weaver.rebuild_all()
            await rig.settled()

            assert not rebuilt.stopped
            await as_the_record_says(rig, history)

    run(scenario())


@PROPERTY
@given(histories())
@example(_rebound())
def test_a_weaver_that_kept_nothing_applies_the_record_again_and_ends_with_the_same_graph(history: History) -> None:
    async def scenario() -> None:
        async with Rig() as first:
            await first.recorded(*history.as_recorded())
            first.deliver(*history.as_delivered())
            await first.settled()

        # A second life of it, over the same graph, with no cursors from the first: as a new container has. Its start
        # sweeps the record, and takes every log from its first event again.
        async with Rig(after=first) as second:
            await as_the_record_says(second, history)

    run(scenario())
