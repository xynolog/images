"""What the tests give a graph: a resource and an annotation as the Weaver hands each over."""

from pydantic import JsonValue
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.types import Annotation, ResourceDescriptor

ADA: dict[str, JsonValue] = {"@type": "Person", "@id": "did:web:example.org:users:ada"}
AUTHORED = "2020-03-04T05:06:07.000Z"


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
