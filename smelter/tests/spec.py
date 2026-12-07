"""Where the repository around this package is, for the tests that hold the package to it."""

from pathlib import Path

from pydantic import JsonValue, TypeAdapter

PACKAGE = Path(__file__).resolve().parents[1]
ROOT = PACKAGE.parent
PROTOCOL = ROOT / "protocol"
SPEC = PROTOCOL / "specs/src"
SDK = ROOT / ".local/sdk-artifacts/current/python/sdk-manifest"

type JsonObject = dict[str, JsonValue]

_OBJECT = TypeAdapter[JsonObject](JsonObject)


def read(path: Path) -> JsonObject:
    """The JSON object a file holds."""
    return _OBJECT.validate_json(path.read_bytes())


def objects(value: JsonValue, what: str) -> list[JsonObject]:
    """`value`, which is a list of objects."""
    assert isinstance(value, list), f"{what} is not a list"
    found: list[JsonObject] = []
    for item in value:
        assert isinstance(item, dict), f"{what} holds something that is not an object"
        found.append(item)
    return found


def strings(value: JsonValue, what: str) -> list[str]:
    """`value`, which is a list of text."""
    assert isinstance(value, list), f"{what} is not a list"
    found: list[str] = []
    for item in value:
        assert isinstance(item, str), f"{what} holds something that is not text"
        found.append(item)
    return found


def text(value: JsonValue, what: str) -> str:
    """`value`, which is text."""
    assert isinstance(value, str), f"{what} is not text"
    return value


def thing(value: JsonValue, what: str) -> JsonObject:
    """`value`, which is an object."""
    assert isinstance(value, dict), f"{what} is not an object"
    return value


EXTRACTION_TABLE_FILE = SPEC / "smelter/extraction-cases.json"
EXTRACTION_TABLE = read(EXTRACTION_TABLE_FILE)
"""What deriving a PDF's text comes to, and where the documents it is held to are."""
FIXTURES = PROTOCOL / text(EXTRACTION_TABLE["fixtures"], "fixtures")
"""The directory of the documents the extraction table's cases are of, and of the two it holds beside them."""
HELD_BESIDE = thing(EXTRACTION_TABLE["heldBeside"], "heldBeside")
"""The two documents the extraction table has no case of, by what each is."""
ENCRYPTED = text(HELD_BESIDE["encrypted"], "heldBeside.encrypted")
"""The document that asks for a password."""
LEGIBLE_SCAN = text(HELD_BESIDE["legibleScan"], "heldBeside.legibleScan")
"""The scan whose pixels are words."""
