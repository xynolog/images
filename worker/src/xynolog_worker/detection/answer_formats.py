"""What a detection asks a model to answer in: the element `protocol/specs/src/worker/answer-formats.json` states for it.

A provider that holds a reply to a schema writes an element's members in the
order the schema states its properties, so each element is the table's as it
is written, in its order.
"""

from xynolog.service_tables import WORKER_ANSWER_FORMATS
from xynolog_inference.interface import ElementSchema


def element_of(name: str) -> ElementSchema:
    """The element the table states for `name`: a motivation a `mark` job takes, or `count`.

    Raises `LookupError` for a name the table has no row of, and `TypeError`
    for a row whose element is no schema object.
    """
    for row in WORKER_ANSWER_FORMATS.formats:
        if row.name == name:
            if not isinstance(row.element, dict):
                raise TypeError(f"worker/answer-formats.json states {name}'s element as no schema object")
            return row.element
    raise LookupError(f"worker/answer-formats.json states no element for {name}")
