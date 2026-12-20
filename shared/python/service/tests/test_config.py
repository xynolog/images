"""A service's configuration document, and what its environment holds beside it.

§ Configuration of each service's page of `protocol/contract` states each
refusal, and that service's conformance suite holds the words of each to a
started process. Here is what a suite cannot reach: that the schema is held
as it is written, and that a refusal repeats nothing the document held. The
document read here is the Worker's, as an example: it is read as the shape it
is asked for, and refused in the words of the service it is read for.
"""

import json
from pathlib import Path
from typing import Final

import pytest
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec, rsa
from pydantic import JsonValue
from xynolog import required, service_texts
from xynolog.http import SecretCredential
from xynolog.types import Fault, FrameRefusalReason, WeaverConfig, WorkerConfig

from xynolog_service.config import Refused, config_path_of, key_account_of, read_config, service_account_of, set_in

KNOWLEDGE_BASE: Final[dict[str, JsonValue]] = {
    "domain": "kb.example",
    "gatewayUrl": "http://gateway:4000",
    "identity": {"issuer": "http://issuer:8080/realms/xynolog", "clientId": "xynolog-worker"},
    "engines": [
        {
            "engine": {"provider": "anthropic", "model": "claude-test"},
            "jobs": [{"jobType": "mark", "params": {"motivation": "highlighting"}}, {"jobType": "yield"}],
            "baseUrl": "https://api.anthropic.com",
            "apiKeyEnv": "ANTHROPIC_API_KEY",
        },
        {"engine": {"provider": "ollama", "model": "gemma2:27b"}, "jobs": [{"jobType": "yield"}], "baseUrl": "http://ollama:11434"},
    ],
}

DOCUMENT: Final[dict[str, JsonValue]] = {
    "knowledgeBases": [KNOWLEDGE_BASE],
    "modelCatalogue": "/usr/share/xynolog/model-catalogue.json",
    "port": 24100,
    "logLevel": "info",
    "logFormat": "json",
}


DOCUMENT_ENGINE: Final[dict[str, JsonValue]] = {
    "engine": {"provider": "ollama", "model": "m"},
    "jobs": [{"jobType": "yield"}],
    "baseUrl": "http://ollama",
}


def written(tmp_path: Path, document: object) -> str:
    """The path of a file holding `document`: as JSON, or as it is where it is text."""
    path = tmp_path / "worker.json"
    path.write_text(document if isinstance(document, str) else json.dumps(document), encoding="utf-8")
    return str(path)


def changed(**members: JsonValue) -> dict[str, JsonValue]:
    return {**DOCUMENT, **members}


def changed_at_the_knowledge_base(**members: JsonValue) -> dict[str, JsonValue]:
    """The document, with these members of its one knowledge base changed."""
    return changed(knowledgeBases=[{**KNOWLEDGE_BASE, **members}])


def without_at_the_knowledge_base(member: str) -> dict[str, JsonValue]:
    """The document, with its one knowledge base lacking `member`."""
    return changed(knowledgeBases=[{name: value for name, value in KNOWLEDGE_BASE.items() if name != member}])


def read(path: str) -> WorkerConfig:
    return read_config("worker", WorkerConfig, path)


def refusal_of(tmp_path: Path, document: object) -> str:
    with pytest.raises(Refused) as refused:
        read(written(tmp_path, document))
    return str(refused.value)


def refused_for(tmp_path: Path, member: str, reason: FrameRefusalReason) -> str:
    """The whole of what the worker's document is refused with, where its first fault is `reason` at `member`."""
    fault = required.said(Fault(member=member, reason=reason))
    return service_texts.service_environment_boot_refusals_refusals_invalid(
        path=str(tmp_path / "worker.json"), service="worker", schema="WorkerConfig", fault=fault
    )


def why_unread(path: str) -> str:
    """The system's reason for not reading `path`, which names no file."""
    try:
        Path(path).read_bytes()
    except OSError as unread:
        return str(unread)
    pytest.fail(f"{path} names a file")


# ── where the document is ───────────────────────────────────────────────


def test_the_path_is_what_follows_the_flag_or_is_joined_to_it() -> None:
    assert config_path_of("worker", ["--config", "/etc/xynolog/worker.json"]) == "/etc/xynolog/worker.json"
    assert config_path_of("worker", ["--config=/etc/xynolog/worker.json"]) == "/etc/xynolog/worker.json"
    assert config_path_of("worker", ["--verbose", "--config", "worker.json", "--more"]) == "worker.json"


@pytest.mark.parametrize("arguments", [[], ["--config"], ["--config="], ["--config", ""], ["--config", "--other"], ["worker.json"]])
def test_a_path_that_is_not_named_is_refused_and_never_guessed(arguments: list[str]) -> None:
    with pytest.raises(Refused) as refused:
        config_path_of("worker", arguments)
    assert str(refused.value) == service_texts.service_environment_boot_refusals_refusals_unnamed(service="worker")


def test_a_flag_with_no_path_does_not_hide_one_named_after_it() -> None:
    assert config_path_of("worker", ["--config=", "--config", "worker.json"]) == "worker.json"


# ── reading the document ────────────────────────────────────────────────


def test_the_document_is_read_as_the_protocol_s_shape(tmp_path: Path) -> None:
    config = read(written(tmp_path, DOCUMENT))
    assert config == WorkerConfig.model_validate(DOCUMENT)
    assert (config.port, config.log_level, config.log_format) == (24100, "info", "json")
    (knowledge_base,) = config.knowledge_bases
    assert (knowledge_base.domain, knowledge_base.gateway_url) == ("kb.example", "http://gateway:4000")
    assert (knowledge_base.identity.issuer, knowledge_base.identity.client_id) == ("http://issuer:8080/realms/xynolog", "xynolog-worker")
    assert [(entry.engine.provider, entry.engine.model, entry.api_key_env) for entry in knowledge_base.engines] == [
        ("anthropic", "claude-test", "ANTHROPIC_API_KEY"),
        ("ollama", "gemma2:27b", None),
    ]


def test_a_path_that_names_no_file_is_refused_saying_where_it_looked_and_who_writes_the_document(tmp_path: Path) -> None:
    absent = str(tmp_path / "absent.json")
    with pytest.raises(Refused) as refused:
        read(absent)
    assert str(refused.value) == service_texts.service_environment_boot_refusals_refusals_unreadable(
        service="worker", path=absent, reason=why_unread(absent), schema="WorkerConfig"
    )


def test_what_is_not_json_is_refused_as_that_naming_the_file(tmp_path: Path) -> None:
    # A knowledge base's own config is TOML, and is not the worker's document.
    said = refusal_of(tmp_path, '[workers]\ndefault = "ollama"\n')
    path = str(tmp_path / "worker.json")
    unexplained = service_texts.service_environment_boot_refusals_refusals_not_json(path=path, reason="")
    assert said.startswith(unexplained)
    assert len(said) > len(unexplained)
    assert "ollama" not in said


def test_bytes_that_are_no_text_are_refused_as_not_json(tmp_path: Path) -> None:
    path = tmp_path / "worker.json"
    path.write_bytes(b"\xff\xfe\x00{")
    with pytest.raises(Refused) as refused:
        read(str(path))
    assert str(refused.value).startswith(service_texts.service_environment_boot_refusals_refusals_not_json(path=str(path), reason=""))


@pytest.mark.parametrize(
    ("member", "document"),
    [
        ("knowledgeBases", {name: value for name, value in DOCUMENT.items() if name != "knowledgeBases"}),
        ("port", {name: value for name, value in DOCUMENT.items() if name != "port"}),
        ("knowledgeBases.domain", without_at_the_knowledge_base("domain")),
        ("knowledgeBases.gatewayUrl", without_at_the_knowledge_base("gatewayUrl")),
        ("knowledgeBases.identity.issuer", changed_at_the_knowledge_base(identity={"clientId": "xynolog-worker"})),
        ("knowledgeBases.identity.clientId", changed_at_the_knowledge_base(identity={"issuer": "http://issuer:8080/realms/xynolog"})),
        (
            "knowledgeBases.engines.jobs",
            changed_at_the_knowledge_base(engines=[{"engine": {"provider": "ollama", "model": "m"}, "baseUrl": "http://ollama"}]),
        ),
        (
            "knowledgeBases.engines.engine.model",
            changed_at_the_knowledge_base(
                engines=[{"engine": {"provider": "ollama"}, "jobs": [{"jobType": "yield"}], "baseUrl": "http://ollama"}]
            ),
        ),
    ],
)
def test_a_member_the_document_lacks_is_named_by_the_way_to_it(tmp_path: Path, member: str, document: dict[str, JsonValue]) -> None:
    assert refusal_of(tmp_path, document) == refused_for(tmp_path, member, "lacks")


def test_the_first_fault_every_sdk_finds_is_the_one_said(tmp_path: Path) -> None:
    # The members the schema requires, in the order it states them; then what each holds; then a member it does not name.
    lacking = {name: value for name, value in DOCUMENT.items() if name not in ("port", "logLevel")}
    assert refusal_of(tmp_path, {**lacking, "dispatcherUrl": "http://dispatcher"}) == refused_for(tmp_path, "port", "lacks")


def test_a_member_is_known_by_the_name_the_document_gives_it_and_by_no_other(tmp_path: Path) -> None:
    # The SDK's shapes are built in Python by Python's names. A document is held to the wire's.
    renamed = {("knowledge_bases" if name == "knowledgeBases" else name): value for name, value in DOCUMENT.items()}
    assert refusal_of(tmp_path, renamed) == refused_for(tmp_path, "knowledgeBases", "lacks")
    assert refusal_of(tmp_path, {**DOCUMENT, "knowledge_bases": []}) == refused_for(tmp_path, "knowledge_bases", "malformed")


@pytest.mark.parametrize(
    ("document", "member"),
    [
        (changed(port="24100"), "port"),
        (changed(port=24100.5), "port"),
        (changed(port=True), "port"),
        (changed(port=0), "port"),
        (changed(port=70000), "port"),
        (changed(logLevel="verbose"), "logLevel"),
        (changed(logFormat="pretty"), "logFormat"),
        (changed(knowledgeBases=[]), "knowledgeBases"),
        (changed(knowledgeBases={}), "knowledgeBases"),
        (changed_at_the_knowledge_base(domain=""), "knowledgeBases.domain"),
        (changed_at_the_knowledge_base(gatewayUrl=""), "knowledgeBases.gatewayUrl"),
        (changed_at_the_knowledge_base(gatewayUrl=4000), "knowledgeBases.gatewayUrl"),
        (changed_at_the_knowledge_base(engines=[]), "knowledgeBases.engines"),
        (changed_at_the_knowledge_base(engines={}), "knowledgeBases.engines"),
        (changed_at_the_knowledge_base(identity="http://issuer"), "knowledgeBases.identity"),
        (changed_at_the_knowledge_base(identity={"issuer": "http://issuer", "clientId": ""}), "knowledgeBases.identity.clientId"),
    ],
)
def test_a_value_that_is_not_the_kind_the_schema_states_is_refused_naming_its_member(
    tmp_path: Path, document: dict[str, JsonValue], member: str
) -> None:
    assert refusal_of(tmp_path, document) == refused_for(tmp_path, member, "malformed")


def test_a_member_inside_an_engine_is_named_by_the_way_to_it(tmp_path: Path) -> None:
    # The way every SDK names a member: the members it is within, and not which of an array's items.
    second: dict[str, JsonValue] = {**DOCUMENT_ENGINE, "jobs": [], "apiKey": "hunter2-not-a-name"}
    document = changed(knowledgeBases=[KNOWLEDGE_BASE, {**KNOWLEDGE_BASE, "domain": "other.example", "engines": [DOCUMENT_ENGINE, second]}])
    assert refusal_of(tmp_path, document) == refused_for(tmp_path, "knowledgeBases.engines.jobs", "malformed")
    unnamed = changed(knowledgeBases=[KNOWLEDGE_BASE, {**KNOWLEDGE_BASE, "engines": [{**DOCUMENT_ENGINE, "apiKey": "hunter2-not-a-name"}]}])
    assert refusal_of(tmp_path, unnamed) == refused_for(tmp_path, "knowledgeBases.engines.apiKey", "malformed")


SECRET: Final = "sk-conformance-0123456789abcdef"


@pytest.mark.parametrize(
    "document",
    [
        # A key written where a member the schema does not have was invented for it.
        changed_at_the_knowledge_base(engines=[{**DOCUMENT_ENGINE, "apiKey": SECRET}]),
        changed_at_the_knowledge_base(apiKey=SECRET),
        # A value of every wrong kind, each of them the secret.
        changed(port=SECRET),
        changed(logLevel=SECRET),
        changed(logFormat=SECRET),
        changed(knowledgeBases=SECRET),
        changed(knowledgeBases=[SECRET]),
        changed_at_the_knowledge_base(identity=SECRET),
        changed_at_the_knowledge_base(identity={"issuer": SECRET, "clientId": 7}),
        changed_at_the_knowledge_base(engines=SECRET),
        changed_at_the_knowledge_base(engines=[SECRET]),
        changed_at_the_knowledge_base(
            engines=[{"engine": {"provider": SECRET, "model": "m"}, "jobs": [{"jobType": "yield"}], "baseUrl": "http://ollama"}]
        ),
        changed_at_the_knowledge_base(
            engines=[{"engine": {"provider": "ollama", "model": "m"}, "jobs": [{"jobType": SECRET}], "baseUrl": "http://ollama"}]
        ),
        changed_at_the_knowledge_base(
            engines=[
                {
                    "engine": {"provider": "ollama", "model": "m"},
                    "jobs": [{"jobType": "mark", "params": {"motivation": SECRET}}],
                    "baseUrl": "http://ollama",
                }
            ]
        ),
        {SECRET: SECRET, **DOCUMENT},
    ],
)
def test_no_refusal_repeats_a_value_the_document_held(tmp_path: Path, document: dict[str, JsonValue]) -> None:
    # A member's name is said, and one named by the secret is the one place it may be.
    named = required.said(Fault(member=SECRET, reason="malformed"))
    assert SECRET not in refusal_of(tmp_path, document).removesuffix(named)


def test_a_filter_that_states_no_job_type_the_protocol_has_is_refused_as_the_first_filter_it_could_be(tmp_path: Path) -> None:
    # No filter's job type is the one it states, so it is read as the first filter, which has parameters it lacks.
    engine: dict[str, JsonValue] = {**DOCUMENT_ENGINE, "jobs": [{"jobType": "smelt"}]}
    document = changed_at_the_knowledge_base(engines=[engine])
    assert refusal_of(tmp_path, document) == refused_for(tmp_path, "knowledgeBases.engines.jobs.params", "lacks")


# ── read for another service, and as another shape ──────────────────────


def test_a_refusal_is_worded_for_the_service_and_the_shape_the_document_was_read_as(tmp_path: Path) -> None:
    with pytest.raises(Refused) as unnamed:
        config_path_of("weaver", [])
    assert str(unnamed.value) == service_texts.service_environment_boot_refusals_refusals_unnamed(service="weaver")

    absent = str(tmp_path / "absent.json")
    with pytest.raises(Refused) as unread:
        read_config("weaver", WeaverConfig, absent)
    assert str(unread.value) == service_texts.service_environment_boot_refusals_refusals_unreadable(
        service="weaver", path=absent, reason=why_unread(absent), schema="WeaverConfig"
    )

    # The Worker's document is no Weaver's.
    path = written(tmp_path, DOCUMENT)
    with pytest.raises(Refused) as refused:
        read_config("weaver", WeaverConfig, path)
    assert str(refused.value) == service_texts.service_environment_boot_refusals_refusals_invalid(
        path=path, service="weaver", schema="WeaverConfig", fault=required.said(Fault(member="kb", reason="lacks"))
    )


# ── what the environment holds beside the document ──────────────────────

ISSUER: Final = "http://issuer:8080/realms/xynolog"


def test_the_service_account_is_the_two_variables_every_service_signs_in_with() -> None:
    environment = {"XYNOLOG_OIDC_CLIENT_ID": "xynolog-worker", "XYNOLOG_OIDC_CLIENT_SECRET": "s3cret"}
    assert service_account_of("worker", ISSUER, environment) == SecretCredential(
        issuer="http://issuer:8080/realms/xynolog", client_id="xynolog-worker", client_secret="s3cret"
    )


@pytest.mark.parametrize("variable", ["XYNOLOG_OIDC_CLIENT_ID", "XYNOLOG_OIDC_CLIENT_SECRET"])
@pytest.mark.parametrize("left", ["unset", "empty"])
def test_either_variable_of_the_account_unset_or_empty_is_refused_by_name_and_the_secret_is_not_said(variable: str, left: str) -> None:
    environment = {"XYNOLOG_OIDC_CLIENT_ID": "xynolog-worker", "XYNOLOG_OIDC_CLIENT_SECRET": "s3cret"}
    if left == "unset":
        del environment[variable]
    else:
        environment[variable] = ""
    with pytest.raises(Refused) as refused:
        service_account_of("worker", ISSUER, environment)
    assert str(refused.value) == f"{variable} is not set in the worker's environment: a worker signs in as a service account"
    assert "s3cret" not in str(refused.value)


def _pem(key: rsa.RSAPrivateKey | ec.EllipticCurvePrivateKey, encryption: serialization.KeySerializationEncryption | None = None) -> str:
    return key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, encryption or serialization.NoEncryption()
    ).decode()


_KEY: Final = rsa.generate_private_key(public_exponent=65537, key_size=2048)
_PKCS1: Final = _KEY.private_bytes(
    serialization.Encoding.PEM, serialization.PrivateFormat.TraditionalOpenSSL, serialization.NoEncryption()
).decode()


def test_a_key_account_is_the_documents_client_proven_by_the_rsa_key_its_variable_holds_and_no_client_id_is_read() -> None:
    # Which client holds the key's public half is each knowledge base's to say, in the document.
    account = key_account_of("https://auth.example.org/realms/kb", "xynolog-worker-alice", {"XYNOLOG_OIDC_CLIENT_KEY": _pem(_KEY)})
    assert (account.issuer, account.client_id) == ("https://auth.example.org/realms/kb", "xynolog-worker-alice")
    assert account.private_key.private_numbers() == _KEY.private_numbers()


@pytest.mark.parametrize("left", ["unset", "empty"])
def test_the_key_unset_or_empty_is_refused_by_name(left: str) -> None:
    environment = {"XYNOLOG_OIDC_CLIENT_ID": "xynolog-worker"} if left == "unset" else {"XYNOLOG_OIDC_CLIENT_KEY": ""}
    with pytest.raises(Refused) as refused:
        key_account_of(ISSUER, "xynolog-worker", environment)
    assert str(refused.value) == service_texts.worker_messages_boot_key_unset()


def test_a_secret_is_no_key() -> None:
    with pytest.raises(Refused) as refused:
        key_account_of(ISSUER, "xynolog-worker", {"XYNOLOG_OIDC_CLIENT_ID": "xynolog-worker", "XYNOLOG_OIDC_CLIENT_SECRET": "s3cret"})
    assert str(refused.value) == service_texts.worker_messages_boot_key_unset()


@pytest.mark.parametrize(
    ("held", "saying"),
    [
        ("not a key at all", service_texts.worker_messages_boot_key_unreadable()),
        (_pem(_KEY, serialization.BestAvailableEncryption(b"a passphrase")), service_texts.worker_messages_boot_key_unreadable()),
        (_PKCS1, service_texts.worker_messages_boot_key_unreadable()),
        (_pem(ec.generate_private_key(ec.SECP256R1())), service_texts.worker_messages_boot_key_not_rsa()),
    ],
    ids=["not PEM", "encrypted", "PKCS#1", "not RSA"],
)
def test_a_key_that_is_not_an_unencrypted_rsa_key_is_refused_and_never_said(held: str, saying: str) -> None:
    with pytest.raises(Refused) as refused:
        key_account_of(ISSUER, "xynolog-worker", {"XYNOLOG_OIDC_CLIENT_KEY": held})
    assert str(refused.value) == saying
    assert held not in str(refused.value)
    assert refused.value.__cause__ is None


def test_a_variable_set_to_nothing_is_one_that_is_not_set() -> None:
    assert set_in({"A": "", "B": "b"}, "A") is None
    assert set_in({"A": "", "B": "b"}, "B") == "b"
    assert set_in({}, "A") is None
