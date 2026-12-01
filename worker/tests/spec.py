"""Where the repository around this project is, for the tests that hold the project to it."""

from pathlib import Path
from typing import Final

from pydantic import JsonValue, TypeAdapter

PROJECT = Path(__file__).resolve().parents[1]
ROOT = PROJECT.parent
SPEC = ROOT / "protocol/specs/src"
SDK = ROOT / ".local/sdk-artifacts/current/python/sdk-manifest"

type JsonObject = dict[str, JsonValue]

_OBJECT: Final = TypeAdapter[JsonObject](JsonObject)


def prompt_cases() -> dict[str, JsonObject]:
    """Each case of Protocol's `worker/prompt-cases.json`, by its name: a job, the piece of text it asks about, and its model's prompt."""
    cases = _OBJECT.validate_json((SPEC / "worker/prompt-cases.json").read_bytes())["cases"]
    assert isinstance(cases, list), "the prompt cases are not a list"
    named: dict[str, JsonObject] = {}
    for case in cases:
        assert isinstance(case, dict), "a prompt case is not an object"
        assert isinstance(case["name"], str), "a prompt case has no name"
        named[case["name"]] = case
    return named


def prompt_of(name: str) -> str:
    """The prompt the prompt case `name` sends its model, word for word."""
    prompt = prompt_cases()[name]["prompt"]
    assert isinstance(prompt, str), f"the prompt of {name} is not text"
    return prompt
