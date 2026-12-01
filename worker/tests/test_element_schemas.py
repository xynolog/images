"""What a detection asks to be answered in, held to the elements Protocol's `worker/answer-formats.json` states.

A provider that holds a reply to a schema writes an element's members in the
order the schema states its properties, so that order is part of what is
asked, and is compared here.
"""

import json
from typing import Final

from pydantic import JsonValue
from xynolog.service_tables import WORKER_ANSWER_FORMATS
from xynolog_inference.interface import ElementSchema

from xynolog_worker.detection.entity_extractor import COUNT_ELEMENT_SCHEMA, ENTITY_ELEMENT_SCHEMA
from xynolog_worker.detection.parsers import (
    ASSESSMENT_ELEMENT_SCHEMA,
    COMMENT_ELEMENT_SCHEMA,
    HIGHLIGHT_ELEMENT_SCHEMA,
    TAG_ELEMENT_SCHEMA,
)

ASKED: Final[dict[str, ElementSchema]] = {
    "highlighting": HIGHLIGHT_ELEMENT_SCHEMA,
    "commenting": COMMENT_ELEMENT_SCHEMA,
    "assessing": ASSESSMENT_ELEMENT_SCHEMA,
    "tagging": TAG_ELEMENT_SCHEMA,
    "linking": ENTITY_ELEMENT_SCHEMA,
}


def written(value: JsonValue | ElementSchema) -> str:
    """`value` as JSON, its members in the order they are in."""
    return json.dumps(value)


def elements_of_protocol() -> dict[str, JsonValue]:
    """What the table states one element of each answer is, by the name of what asks for it."""
    return {row.name: row.element for row in WORKER_ANSWER_FORMATS.formats}


def test_a_count_asks_for_the_element_protocol_holds_it_to() -> None:
    # As written: the members of the schema, and of its properties, in the table's order.
    assert written(COUNT_ELEMENT_SCHEMA) == written(elements_of_protocol()["count"])


def test_every_kind_of_detection_asks_for_the_element_protocol_holds_it_to() -> None:
    elements = elements_of_protocol()
    assert sorted(elements) == sorted([*ASKED, "count"])
    for kind, schema in ASKED.items():
        # As written: the members of the schema, and of its properties, in the table's order.
        assert written(schema) == written(elements[kind]), kind
