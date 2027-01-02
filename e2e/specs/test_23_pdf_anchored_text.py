"""A rectangle drawn on a scanned page quotes the text a worker read there.

An app reads no PDF's text itself: it draws the pages, and takes the words
under a rectangle from the anchored text, which a worker makes of the file once
it is there. Of a scan, whose characters are only pixels, it does so by OCR.
The text is one of the resource's files. The job that makes it, the upload that
adds it and the description that names it meet only here: what a worker really
read becomes a quote, and the quote is stored.

The document is a scan made to be read. One that can't be is
`test_22_pdf_scanned_decline`'s.
"""

from typing import Final

import pytest
from xynolog.annotations import annotation_exact_text
from xynolog.resources import primary_representation
from xynolog.types import AnnotationTarget, MarkAnnotationRequest, PdfCoordinate

from suite.anchored_text import extracted_text, rectangles_of, selectors_at
from suite.documents import LEGIBLE_SCAN, upload_copy
from suite.sign_in import Client

WORDS: Final = ("RECOVERED", "PIXELS")
"""Two words of the scan that OCR is sure of. Where it puts a line's end or a full stop is the engine's own matter."""

DRAWN: Final = PdfCoordinate(page=1, x=40, y=536, width=430, height=112)
"""Over both lines, with some room: their words are at x 58 to 450 and y 543 to 642, measured from the text the worker adds."""


@pytest.mark.limit(120)
async def test_the_text_is_a_file_of_the_resource_and_a_rectangle_quotes_it(client: Client, other_client: Client) -> None:
    resource_id = await upload_copy(client, LEGIBLE_SCAN)
    anchored = await extracted_text(client, resource_id)
    assert anchored.method == "ocr", "the text is there only as pixels"

    # Another session's description names the text as a file of the resource, read from the bytes its display has.
    described = await other_client.browse.resource(resource_id).fresh()
    display = primary_representation(described)
    assert display is not None
    held = described.representations if isinstance(described.representations, list) else [described.representations]
    (text,) = [each for each in held if each.rel == "anchored-text"]
    assert text.media_type == "application/vnd.xynolog.anchored-text+json"
    assert text.content_checksum == display.checksum

    made = await client.mark.annotation(
        MarkAnnotationRequest(
            motivation="highlighting", target=AnnotationTarget(source=resource_id, selector=selectors_at(anchored, DRAWN))
        )
    )

    # What is stored, read as any client would, over another session.
    stored = await other_client.browse.annotation(resource_id, made.annotation_id).fresh()
    quoted = annotation_exact_text(stored).upper()
    for word in WORDS:
        assert word in quoted, "the quote has what only OCR could read"
    assert rectangles_of(stored) == [DRAWN]
