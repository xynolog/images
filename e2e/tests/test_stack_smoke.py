"""What tests/stack/smoke-stack.sh writes by hand of a knowledge base's folder, held to Protocol's layout."""

from pathlib import Path
from typing import Final

from xynolog.service_tables import ARCHIVIST_LAYOUT

SCRIPT: Final = Path(__file__).parents[2] / "tests/stack/smoke-stack.sh"


def test_the_smoke_looks_for_the_stack_documents_where_the_launcher_writes_them() -> None:
    directory = ARCHIVIST_LAYOUT.stack_directory
    knowledge_base = ARCHIVIST_LAYOUT.files.knowledge_base.path
    lines = SCRIPT.read_text().splitlines()

    assert f"STACK={directory}" in lines
    assert f"KNOWLEDGE_BASE={knowledge_base.replace(directory, '$STACK')}" in lines
