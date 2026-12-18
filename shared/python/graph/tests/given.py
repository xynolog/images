"""What the tests give a store: a resource and an annotation as the Weaver hands each over, each under an id of its own."""

import itertools

from pydantic import JsonValue
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.types import Annotation, ResourceDescriptor

ADA: dict[str, JsonValue] = {"@type": "Person", "@id": "did:web:example.org:users:ada"}
AUTHORED = "2020-03-04T05:06:07.000Z"

_NEXT = itertools.count(1)


def rid(name: str) -> ResourceId:
    """A resource id no other case of this run has."""
    return ResourceId(f"{name}-{next(_NEXT)}")


def aid(name: str) -> AnnotationId:
    """An annotation id no other case of this run has."""
    return AnnotationId(f"{name}-{next(_NEXT)}")


def resource(resource_id: ResourceId, **fields: JsonValue) -> ResourceDescriptor:
    """A resource as the Weaver gives one to the graph: what its fold builds from a `yield:created`, and no more."""
    stated: dict[str, JsonValue] = {
        "@context": "https://schema.org/",
        "@id": resource_id,
        "name": "Test Resource",
        "entityTypes": ["Person"],
        "representations": [{"mediaType": "text/plain", "checksum": "sha256:test-content", "rel": "original"}],
        "archived": False,
        "dateCreated": AUTHORED,
        "wasAttributedTo": ADA,
    }
    return ResourceDescriptor.model_validate({**stated, **fields})


def annotation(annotation_id: AnnotationId, on: ResourceId, motivation: str, **fields: JsonValue) -> Annotation:
    stated: dict[str, JsonValue] = {
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": annotation_id,
        "motivation": motivation,
        "target": {"source": on, "selector": {"type": "TextQuoteSelector", "exact": "some words"}},
        "creator": ADA,
        "created": AUTHORED,
    }
    return Annotation.model_validate({**stated, **fields})


def tag(value: str) -> JsonValue:
    return {"type": "TextualBody", "value": value, "purpose": "tagging"}


def link(to: ResourceId) -> JsonValue:
    return {"type": "SpecificResource", "source": to, "purpose": "linking"}


def reference(on: ResourceId, to: ResourceId | None, *tags: str, **fields: JsonValue) -> Annotation:
    """A reference on a resource: its entity tags, and its link when it is bound."""
    body: list[JsonValue] = [*(tag(value) for value in tags), *(() if to is None else (link(to),))]
    return annotation(aid("reference"), on, "linking", **({"body": body} if body else {}), **fields)
