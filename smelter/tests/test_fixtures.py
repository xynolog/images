"""The PDFs the tests read, held to the program that writes them.

The directory the extraction table names as its `fixtures` is kept in Protocol's
repository, so that every reader of a fixture reads the same bytes.
`smelter/tools/fixtures/scripts/make-pdf-fixtures.py` writes all of them but one, the
same bytes on every run, into the directory the table names: a fixture changed by hand,
or a program changed without its files written again, fails here. The one is the scan
the table holds beside its cases as `heldBeside.legibleScan`: it needs a typeface and is
another program's (`smelter/tools/fixtures/scripts/make-legible-scan.py`), which nothing
here can run.
"""

import importlib.util
import json
import re
from collections.abc import Callable, Sequence
from pathlib import Path
from types import ModuleType
from typing import Final, Protocol

import pytest
from spec import ENCRYPTED, EXTRACTION_TABLE, EXTRACTION_TABLE_FILE, FIXTURES, LEGIBLE_SCAN, PROTOCOL, ROOT, text

PROGRAM: Final = ROOT / "smelter/tools/fixtures/scripts/make-pdf-fixtures.py"


class _Fixtures(Protocol):
    """The program's one function: every fixture's bytes, by its file's name."""

    def __call__(self) -> dict[str, bytes]: ...


def program() -> ModuleType:
    """The program, loaded and not run."""
    # Its file's name is no module's name, so it is loaded from where it is.
    spec = importlib.util.spec_from_file_location("make_pdf_fixtures", PROGRAM)
    assert spec is not None, f"{PROGRAM} is not a program that can be loaded"
    assert spec.loader is not None, f"{PROGRAM} has nothing to load it"
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def written() -> dict[str, bytes]:
    """What the program writes, asked of it without anything being written."""
    fixtures: _Fixtures = vars(program())["fixtures"]
    return fixtures()


def run(arguments: Sequence[str]) -> None:
    """The program, run with these arguments."""
    main: Callable[[Sequence[str]], None] = vars(program())["main"]
    main(arguments)


def kept() -> dict[str, bytes]:
    """Every file of the fixtures' directory, by its name."""
    return {path.name: path.read_bytes() for path in sorted(FIXTURES.iterdir()) if path.is_file()}


def test_every_fixture_kept_is_the_one_its_program_writes() -> None:
    made, held = written(), kept()
    assert sorted(held) == sorted([*made, LEGIBLE_SCAN])
    for name, content in made.items():
        assert held[name] == content, f"{name} is not what {PROGRAM.name} writes: run the program, and keep what it writes"


def test_the_program_writes_into_the_directory_the_extraction_table_names(tmp_path: Path) -> None:
    # A Protocol checkout whose table's `fixtures` names a directory of its own.
    named = "a/directory/the/table/names"
    table = tmp_path / EXTRACTION_TABLE_FILE.relative_to(PROTOCOL)
    table.parent.mkdir(parents=True)
    table.write_text(json.dumps({**EXTRACTION_TABLE, "fixtures": named}), encoding="utf-8")

    run([str(tmp_path)])

    assert sorted(path.relative_to(tmp_path) for path in tmp_path.rglob("*.pdf")) == sorted(Path(named, name) for name in written())


def test_the_program_refuses_to_run_without_a_protocol_checkout() -> None:
    with pytest.raises(SystemExit, match=re.escape("usage: make-pdf-fixtures.py <Protocol checkout>")):
        run([])


def test_the_program_names_the_extraction_table_it_did_not_find(tmp_path: Path) -> None:
    with pytest.raises(SystemExit, match=re.escape(str(tmp_path / EXTRACTION_TABLE_FILE.relative_to(PROTOCOL)))):
        run([str(tmp_path)])
    assert not any(tmp_path.iterdir())


def test_every_fixture_begins_as_a_pdf_does() -> None:
    for name, content in kept().items():
        assert content.startswith(b"%PDF-"), name


def test_every_fixture_the_extraction_table_names_is_kept() -> None:
    cases = EXTRACTION_TABLE["cases"]
    assert isinstance(cases, list)
    named = {text(case["fixture"], "fixture") for case in cases if isinstance(case, dict) and "fixture" in case}
    assert len(named) >= 12
    named |= {ENCRYPTED, LEGIBLE_SCAN}
    assert named <= set(kept())
