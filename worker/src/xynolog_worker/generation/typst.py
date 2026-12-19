"""Compiling Typst to a PDF.

For a PDF the model writes Typst source, and not Markdown converted to it.
This turns the source into the PDF's bytes with the `typst` binary the
worker's image ships, found on `PATH`. A source that does not compile answers
what the compiler said of it. Typst's diagnostics name the line and the
column and point at the fault, and they are what the model is handed to
repair its source by.

A PDF that cites is compiled with the end of each cited claim marked, and the
compiler is asked where each mark landed: the worker wrote the claim, so the
compiler can say where it is, and nothing need search the PDF's text for it.
A claim's words in the PDF are its source's with their escapes read.

The source is a model's, written from whatever it read, so the compiler is
held to two things: it has `COMPILE_TIMEOUT_SECONDS` for each run, and it is
run where a source reaches nothing but itself (`_typst`).

The compile is not awaited: it holds its caller until the compiler exits, and
a caller with anything else to do calls it on a thread of its own.
"""

import re
import shutil
import string
import subprocess
import tempfile
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Final, final

from pydantic import BaseModel, TypeAdapter
from xynolog.model import json_value

PINNED_CREATION_TIMESTAMP: Final = 1_700_000_000
"""The creation time every compile states, in seconds since the start of 1970.

Left to the clock, two compiles of one source differ in their bytes. The
content's checksum then moves, and the document is embedded again though
nothing in it changed. Which instant this is does not matter. That it is
always the same one does.
"""

MAX_COMPILE_REPAIRS: Final = 2
"""How many times a source that does not compile is handed back to the model, with what the compiler said.

Each is a whole generation, paid for, and a generation is not the same
twice: so it is a bounded repair, and no retry. After the last, the job fails
with the compiler's diagnostics.
"""

COMPILE_TIMEOUT_SECONDS: Final = 30
"""How long one run of the compiler may take before it is ended.

Typst is a language with loops, and a model can write one that runs for days.
A source of 64000 tokens of prose compiles in under a fifth of a second, so
one that reaches this is at fault, and is not only long.
"""

_TIMED_OUT: Final = "error: the source was still compiling after {seconds} seconds and was stopped. Look for a loop that runs too long"
"""What is said of a source whose compile was ended, in the place of what the compiler says of one it refuses."""

_CLOSED_PROXY: Final = "http://127.0.0.1:0"
"""The proxy the compiler is told to fetch packages through: no program can listen there, so every fetch is refused at once."""


@final
@dataclass(frozen=True, slots=True)
class Compiled:
    """A source that compiled."""

    pdf: bytes


@final
@dataclass(frozen=True, slots=True)
class NotCompiled:
    """A source the compiler refused, or was still compiling when its time was up."""

    error: str
    """What the compiler said, as it said it, or `_TIMED_OUT`."""


def _typst(*arguments: str) -> bytes | NotCompiled:
    """What the compiler printed, run with `arguments`, or what it said of a source it refused.

    What it said is its standard error, and where it said nothing there, the
    status it exited with. A run still going after `COMPILE_TIMEOUT_SECONDS`
    is ended, and its source is as one refused.

    The compiler is told nothing of the worker's environment, which could
    widen what a source reaches: `TYPST_ROOT` is where it may read files from,
    which is otherwise the source's own directory, and `TYPST_FONT_PATHS`
    changes the PDF. And a source that names a package makes the compiler
    fetch it from packages.typst.org, which it has no option not to: the proxy
    it is given refuses it.
    """
    # Found here, on the worker's own path: the compiler is told of no path to be found on.
    program = shutil.which("typst")
    if program is None:
        raise FileNotFoundError("the `typst` program is not on the path")
    try:
        ran = subprocess.run(
            [program, *arguments],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=False,
            env={"HTTPS_PROXY": _CLOSED_PROXY},
            timeout=COMPILE_TIMEOUT_SECONDS,
        )
    except subprocess.TimeoutExpired:
        return NotCompiled(error=_TIMED_OUT.format(seconds=COMPILE_TIMEOUT_SECONDS))
    if ran.returncode != 0:
        said = ran.stderr.decode("utf-8", errors="replace")
        return NotCompiled(error=said if said else f"typst exited with status {ran.returncode} and said nothing")
    return ran.stdout


def compile_typst(source: str) -> Compiled | NotCompiled:
    """The PDF `source` compiles to, or what the compiler said of a source that does not compile.

    The source is written to a directory made for the one compile, as
    `doc.typ`, compiled to `doc.pdf` beside it with the creation time pinned,
    and the directory is removed whichever way the compile ends.

    Only a source that is at fault is answered as one that does not compile. A compiler that cannot be
    run, and one that exits well and leaves no PDF, raise as they are: the
    source is not at fault, and no repair of it would help.
    """
    with tempfile.TemporaryDirectory(prefix="typst-") as directory:
        in_file = Path(directory, "doc.typ")
        out_file = Path(directory, "doc.pdf")
        # As bytes: written as text, a line end would be made the machine's own.
        in_file.write_bytes(source.encode("utf-8"))
        ran = _typst("compile", "--creation-timestamp", str(PINNED_CREATION_TIMESTAMP), str(in_file), str(out_file))
        if isinstance(ran, NotCompiled):
            return ran
        return Compiled(pdf=out_file.read_bytes())


@final
@dataclass(frozen=True, slots=True)
class Landed:
    """Where the compiler says a cited claim ended: on which page, and the point on the baseline just after its last character.

    In PDF points, measured as the PDF's text is: from the bottom-left corner
    of the page, `y` growing upward.
    """

    page: int
    """The page, the first being 1."""
    x: float
    y: float


@final
@dataclass(frozen=True, slots=True)
class LandedCompile:
    """A marked source that compiled: its PDF, and where each mark landed."""

    pdf: bytes
    landed: list[Landed | None]
    """One for each end marked, in the order they were given. None where the compiler gave no point a page's text is measured by."""


_LABEL: Final = "xynolog-citation"
"""The label every mark carries, and the one the compiler is asked about."""


def _mark(citation: int) -> str:
    """The mark of the `citation`th end: a point the compiler records where it lays it out, and draws nothing of.

    The point is read in context, where the compiler knows it. The page's
    height is read with it, since the compiler measures from the top of the
    page and a PDF's text from the bottom. The `;` closes the mark, so that
    what follows it in the model's prose is never read as more of it.
    """
    return (
        f"#context [#metadata((citation: {citation}, page: here().position().page, x: here().position().x.pt(), "
        "y: here().position().y.pt(), height: if type(page.height) == length { page.height.pt() } else { none }))"
        f"<{_LABEL}>];"
    )


def mark_ends(source: str, ends: Sequence[int]) -> str:
    """`source` with a mark at each of `ends`, the `i`th numbered `i`. An end counts code points, as an offset does."""
    marked = source
    # From the last end back, so that a mark put in moves no end still to be marked. Of marks at one end, the later-numbered
    # goes in first: each put in at an end stands before those already there.
    for citation, end in sorted(enumerate(ends), key=lambda numbered: (numbered[1], numbered[0]), reverse=True):
        marked = marked[:end] + _mark(citation) + marked[end:]
    return marked


_ESCAPE: Final = re.compile(f"\\\\([{re.escape(string.punctuation)}])")
"""A backslash and the ASCII punctuation character after it: an escape, which the compiler renders as that character."""


def read_escapes(source: str) -> str:
    """Words of Typst markup with each escape of an ASCII punctuation character read: the backslash dropped, and the character kept.

    These are the escapes the worker writes in a name it puts in a PDF's
    source, and the ones a model writes most. Typst's other escapes, a code
    point written `\\u{…}` and a backslash before white space, which breaks
    the line, the worker never writes, and they are left as they are.
    """
    return _ESCAPE.sub(r"\1", source)


class _Point(BaseModel, frozen=True, extra="forbid", strict=True):
    """A mark's point, as the compiler reports it."""

    citation: int
    page: int
    x: float
    y: float
    height: float | None
    """The page's height, or None where it is `auto`, which is no length."""


_POINTS: Final = TypeAdapter[list[_Point]](list[_Point])


def compile_typst_landing(source: str, ends: Sequence[int]) -> LandedCompile | NotCompiled:
    """The PDF `source` compiles to with each of `ends` marked, and where each mark landed; or what the compiler said.

    The marked source is compiled as `compile_typst` compiles one, with the
    creation time pinned, and the compiler is then asked about the same file,
    with the same time, where each mark landed. The PDF and the points are so
    of one layout: a mark nudges the letters beside it by a fraction of a
    point, so a point from any other compile would be off.

    Where the compile or the asking is refused, what the compiler said is
    answered, as `compile_typst` answers it.
    """
    with tempfile.TemporaryDirectory(prefix="typst-") as directory:
        in_file = Path(directory, "doc.typ")
        out_file = Path(directory, "doc.pdf")
        in_file.write_bytes(mark_ends(source, ends).encode("utf-8"))
        pinned = str(PINNED_CREATION_TIMESTAMP)
        compiled = _typst("compile", "--creation-timestamp", pinned, str(in_file), str(out_file))
        if isinstance(compiled, NotCompiled):
            return compiled
        asked = _typst(
            "eval",
            f"query(<{_LABEL}>).map(it => it.value)",
            "--in",
            str(in_file),
            "--format",
            "json",
            "--creation-timestamp",
            pinned,
        )
        if isinstance(asked, NotCompiled):
            return asked
        points = {point.citation: point for point in _POINTS.validate_python(json_value(asked))}
        return LandedCompile(pdf=out_file.read_bytes(), landed=[_turned_over(points.get(citation)) for citation in range(len(ends))])


def _turned_over(point: _Point | None) -> Landed | None:
    """A point the compiler measured from the top of its page, measured from the bottom: None where it has no page height to turn it by."""
    if point is None or point.height is None:
        return None
    return Landed(page=point.page, x=point.x, y=point.height - point.y)
