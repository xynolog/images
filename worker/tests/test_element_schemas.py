"""What a detection asks to be answered in: an element
`protocol/specs/src/worker/answer-formats.json` states, and every one it states
is asked for."""

from typing import Final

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
    "count": COUNT_ELEMENT_SCHEMA,
}


def test_each_detection_asks_for_the_element_the_table_states_for_it_and_the_table_states_no_other() -> None:
    elements = {row.name: row.element for row in WORKER_ANSWER_FORMATS.formats}
    assert sorted(elements) == sorted(ASKED)
    for name, asked in ASKED.items():
        assert asked is elements[name], name
