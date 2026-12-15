"""The two SDK types anchoring.anchor_runs builds, as plain records: the spike reads them back and needs nothing else of the SDK."""

from dataclasses import dataclass


@dataclass(frozen=True, kw_only=True)
class PdfTextItem:
    start: int
    end: int
    page: int
    x: float
    y: float
    width: float
    height: float


@dataclass(frozen=True, kw_only=True)
class AnchoredText:
    text: str
    items: list[PdfTextItem]
