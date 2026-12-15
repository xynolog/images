"""Every JSON text images' own Python reads, received or stored, is read by the SDK's `xynolog.model.json_value`.

`json_value` refuses a bare `NaN`, `Infinity` or `-Infinity`, which are no
JSON (RFC 8259 § 6), as it refuses any other text that is no JSON. The
standard library's `json` and pydantic's own JSON readers take them. A
decoder of JSON text called anywhere else is one `JSON_READERS` states, with
why; one a source no longer calls fails as one it newly calls does.

The sources are every Python file of the repository's own, outside its
submodules (`.gitmodules`) and the Protocol checkout the builds place at
`protocol/`.
"""

import ast
import configparser
from collections import Counter
from pathlib import Path
from typing import Final

ROOT: Final = Path(__file__).resolve().parents[1]

JSON_DECODERS: Final = frozenset({"json.load", "json.loads", "json.JSONDecoder", "pydantic_core.from_json"})
# A model's and an adapter's readers of JSON text, whatever the model or adapter is.
JSON_DECODING_METHODS: Final = frozenset({"validate_json", "model_validate_json"})
# What writes JSON text: a decoder handed what one of these just wrote reads back text the source wrote.
JSON_ENCODERS: Final = frozenset({"dump_json", "model_dump_json", "json_text", "dumps"})


def json_reads(source: str) -> list[str]:
    """Each line of `source` that reads JSON text other than through `xynolog.model.json_value`.

    That is a decoder of `JSON_DECODERS`, however it was imported, or a
    method of `JSON_DECODING_METHODS`, handed anything but a literal or what an
    encoder of `JSON_ENCODERS` just wrote: text the source itself holds.
    """
    tree = ast.parse(source)
    bound = {alias.asname or alias.name: alias.name for node in ast.walk(tree) if isinstance(node, ast.Import) for alias in node.names}
    bound |= {
        alias.asname or alias.name: f"{node.module}.{alias.name}"
        for node in ast.walk(tree)
        if isinstance(node, ast.ImportFrom) and node.module is not None
        for alias in node.names
    }

    def decoder(call: ast.Call) -> str | None:
        """What `call` reads JSON text with, if it reads any."""
        match call.func:
            case ast.Name(id=name) if bound.get(name) in JSON_DECODERS:
                return bound[name]
            case ast.Attribute(value=ast.Name(id=owner), attr=attribute) if f"{bound.get(owner)}.{attribute}" in JSON_DECODERS:
                return f"{bound[owner]}.{attribute}"
            case ast.Attribute(attr=attribute) if attribute in JSON_DECODING_METHODS:
                return attribute
            case _:
                return None

    def own(text: ast.expr) -> bool:
        """Whether `text` is text the source holds: a literal, or what an encoder just wrote."""
        match text:
            case ast.Constant(value=str() | bytes()):
                return True
            case ast.Call(func=ast.Name(id=name) | ast.Attribute(attr=name)):
                return name in JSON_ENCODERS
            case _:
                return False

    found = [
        (node.lineno, name)
        for node in ast.walk(tree)
        if isinstance(node, ast.Call) and (name := decoder(node)) is not None and not (node.args and own(node.args[0]))
    ]
    return [f"{line}: {name}" for line, name in sorted(found)]


def submodules() -> frozenset[str]:
    """The paths `.gitmodules` names: repositories of their own, whose Python is theirs."""
    modules = configparser.ConfigParser()
    modules.read(ROOT / ".gitmodules", encoding="utf-8")
    return frozenset(modules[section]["path"] for section in modules.sections())


def sources() -> list[Path]:
    """Every Python file of the repository's own."""
    theirs = submodules() | {"protocol"}
    return sorted(
        path
        for path in ROOT.rglob("*.py")
        if path.relative_to(ROOT).parts[0] not in theirs
        and not any(part.startswith(".") or part == "node_modules" for part in path.relative_to(ROOT).parts)
    )


def test_the_json_gate_reads_what_it_is_shown() -> None:
    sample = (
        "import json\nimport json as text\nfrom pydantic_core import from_json as parse\nfrom json import loads\n"
        "json.loads(body)\ntext.load(file)\nparse(line)\nloads(stored)\nModel.model_validate_json(body)\n"
        "TypeAdapter(int).validate_json(body)\nADAPTER.validate_json(body)\njson.JSONDecoder().raw_decode(body)\n"
        "Model.model_validate_json('{}')\nADAPTER.validate_json(OTHER.dump_json(value))\njson.loads(json.dumps(value))\n"
        "parse(json_text(value))\njson.dumps(value)\ntomllib.loads(body)\nother.loads(body)\njson_value(body)\n"
    )
    assert json_reads(sample) == [
        "5: json.loads",
        "6: json.load",
        "7: pydantic_core.from_json",
        "8: json.loads",
        "9: model_validate_json",
        "10: validate_json",
        "11: validate_json",
        "12: json.JSONDecoder",
    ]


# Why a source reads JSON text itself: it is no text the services receive or store, or json_value is not where it runs.
_HOST: Final = "a program run by the host's python3 alone, where the SDK is not installed"
_TABLE: Final = "a table of Protocol's, which the test reads as the model it declares"
_STORED: Final = "what the code under test stored or wrote, which the test holds to what it wrote"
_SENT: Final = "what the code under test sent the test's peer, which the test holds to what it sent"
_PRINTED: Final = "what a child run of the code under test printed, which the test holds to what it printed"

# Each source that reads JSON text other than through `json_value`, how many times, and why. Nothing else may.
JSON_READERS: Final[dict[str, tuple[int, str]]] = {
    "e2e/scripts/log-filter.py": (1, _HOST),
    "e2e/scripts/slice-container-logs.py": (2, _HOST),
    "e2e/scripts/snapshot.py": (2, _HOST),
    "librarian/tests/spec.py": (1, _TABLE),
    "librarian/tests/test_census.py": (1, _TABLE),
    "scripts/image-signature.py": (1, _HOST),
    "scripts/prepare-rust-sdk-artifacts.py": (1, _HOST),
    "scripts/smelter-suite-implementations.py": (1, _HOST),
    "shared/python/graph/tests/spec.py": (1, _TABLE),
    "shared/python/graph/tests/test_codec_cases.py": (1, _STORED),
    "shared/python/inference/src/xynolog_inference/catalogue.py": (
        1,
        "the catalogue file the generator wrote, read strictly as JSON, where its arrays are its tuples; it holds no member a bare NaN or "
        "Infinity could be",
    ),
    "shared/python/inference/tests/provider.py": (1, _SENT),
    "shared/python/inference/tests/spec.py": (1, _TABLE),
    "shared/python/inference/tests/test_chat_completions.py": (1, _PRINTED),
    "shared/python/inference/tests/test_google.py": (1, _PRINTED),
    "shared/python/inference/tests/test_together.py": (2, _PRINTED),
    "shared/python/service/tests/test_follow_cases.py": (1, _TABLE),
    "shared/python/service/tests/test_follower.py": (1, _STORED),
    "shared/python/service/tests/test_health.py": (4, _SENT),
    "shared/python/service/tests/test_log.py": (11, _STORED),
    "shared/python/vectors/tests/provider.py": (1, _SENT),
    "shared/python/vectors/tests/qdrant_live.py": (
        3,
        "a live run's reads of the token it signed and of what Qdrant answered, beside the client under test",
    ),
    "shared/python/vectors/tests/spec.py": (1, _TABLE),
    "smelter/tests/rig.py": (1, _STORED),
    "smelter/tests/spec.py": (1, _TABLE),
    "smelter/tests/test_anchored_text_store.py": (4, _SENT),
    "smelter/tests/test_chunk_cases.py": (1, _TABLE),
    "smelter/tests/test_reconcile_cases.py": (1, _TABLE),
    "smelter/tools/fixtures/scripts/make-pdf-fixtures.py": (
        1,
        "a program that runs on the standard library alone, and reads Protocol's extraction table",
    ),
    "tests/stack/test_smoke_stack.py": (3, "what the stack's launcher wrote, read by the repository's own tooling, which has no SDK"),
    "weaver/tests/spec.py": (1, _TABLE),
    "weaver/tests/test_weaver.py": (3, _STORED),
    "worker/tests/spec.py": (1, _TABLE),
    "worker/tests/test_chunk_cases.py": (1, _TABLE),
    "worker/tests/test_chunk_plan_cases.py": (1, _TABLE),
    "worker/tests/test_citation_cases.py": (1, _TABLE),
    "worker/tests/test_claim_cases.py": (1, _TABLE),
    "worker/tests/test_derive_views_cases.py": (1, _TABLE),
    "worker/tests/test_failure_class_cases.py": (1, _TABLE),
    "worker/tests/test_locales.py": (1, _TABLE),
    "worker/tests/test_media_types.py": (1, _TABLE),
    "worker/tests/test_parser_cases.py": (1, _TABLE),
    "worker/tests/test_processors_generation.py": (1, _TABLE),
    "worker/tests/test_service.py": (6, "the health the service answered, the lines it logged, and the document the test wrote"),
}


def test_every_json_text_is_read_by_the_one_reader_or_is_stated() -> None:
    walked = sources()
    assert ROOT / "shared/python/graph/src/xynolog_graph/codec.py" in walked, (
        "the walk found no source of the graph's codec: this gate reads nothing"
    )
    found = Counter(str(path.relative_to(ROOT)) for path in walked for _ in json_reads(path.read_text(encoding="utf-8")))
    stated = {path: count for path, (count, _) in JSON_READERS.items()}
    assert dict(found) == stated, f"JSON text read past json_value, against what JSON_READERS states: {dict(found)}"
