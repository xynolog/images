"""The drivers of the providers a model catalogue tells of, held to Protocol's `inference/driver-cases`.

Every case of four of the table's sections runs, each against a stand-in for
its provider: the model no client can be made for (`unmade`), what learning a
model's limits asks and makes of the answer (`limits`), the one request a
generation posts (`requests`), and what is made of an answer (`answers`),
what is logged of it and what is counted. What the table says of a model
reaches its driver as it reaches a service's: in a catalogue file, read by
the factory.

Two sections are not run. `askings` is the rule by which every
implementation is to ask again. A driver of this package asks again by the
rule of its provider's library, which its own tests hold, and two cases of
the sections that run turn on it: each is held here to what the driver does
in its place (`ASKED_ONCE`, `WAIT_UNHEARD`). `counted` is run by name in
`test_telemetry.py` and the drivers' own tests.
"""

import json
import logging
from collections.abc import AsyncGenerator, Coroutine, Sequence
from contextlib import asynccontextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Final, final

import pytest
from aio import hurried, run
from provider import HANG_UP, Answer, OpenAI, Played, saying
from provider_google import Google
from provider_together import Together
from pydantic import JsonValue
from spec import ROOT, JsonObject, thing
from xynolog.protocol_data import (
    InferenceDriverCasesAnswersItem,
    InferenceDriverCasesElements,
    InferenceDriverCasesFailure,
    InferenceDriverCasesLimitsItem,
    InferenceDriverCasesModelsValue,
    InferenceDriverCasesRequestsItem,
    InferenceDriverCasesUnmadeItem,
    inference_driver_cases,
)
from xynolog.service_tables import LIBRARIAN_ANSWER_FORMATS, WORKER_ANSWER_FORMATS, WORKER_MESSAGES

from xynolog_inference.catalogue import CatalogueRequired
from xynolog_inference.factory import create_inference_client
from xynolog_inference.interface import (
    InferenceClient,
    InferenceLimits,
    InferenceResponse,
    ProviderStatusError,
    ProviderWithheldError,
    StructuredReadError,
    StructuredResponse,
    StructuredUnsupportedError,
    TokenUsage,
)

TABLE = inference_driver_cases(ROOT / "protocol")
KEY = "k-played"
# Two of its properties are optional. A provider that takes no optional property is sent each as one that takes null.
LOOSE: JsonObject = {
    "type": "object",
    "properties": {"exact": {"type": "string"}, "prefix": {"type": "string"}, "suffix": {"type": "string"}},
    "required": ["exact"],
    "additionalProperties": False,
}

ASKED_ONCE: Final = "google-never-answers"
"""A case of `limits` whose connection ends unanswered.

Google's library asks again for a connection that was never made, and not for this.
"""

WAIT_UNHEARD: Final = "google-refuses-for-long"
"""A case of `answers` whose refusal states a wait.

Google's library reads none, so the refusal is asked again for, and its failure states no wait.
"""

FAILURES: Final = {
    "ProviderStatusError": ProviderStatusError,
    "ProviderWithheldError": ProviderWithheldError,
    "StructuredReadError": StructuredReadError,
    "StructuredUnsupportedError": StructuredUnsupportedError,
}
OF_A_RECORD: Final = {*vars(logging.makeLogRecord({})), "message"}
LOGGED: Final = {row.name: row for row in WORKER_MESSAGES.logged}


def entry(stated: InferenceDriverCasesModelsValue) -> JsonObject:
    """What the table says of a model, as a catalogue file says it."""
    options: list[JsonValue] = []
    if stated.thinking_off is not None:
        options.append({"type": "toggle"})
    if stated.efforts is not None:
        options.append({"type": "effort", "values": [*stated.efforts]})
    if stated.least_budget is not None:
        options.append({"type": "budget_tokens", "min": stated.least_budget, "max": None})
    return {
        "limit": {"context": stated.context_tokens, "input": None, "output": stated.max_output_tokens},
        "reasoning": bool(options),
        "reasoning_options": options,
        "status": None,
        "structured_output": stated.holds_to_schema,
        "temperature": stated.accepts_temperature,
    }


@pytest.fixture(scope="module")
def catalogue(tmp_path_factory: pytest.TempPathFactory) -> Path:
    """A catalogue file that says of each model what the table says of it."""
    models: dict[str, JsonObject] = {"google": {}, "openai": {}, "together": {}}
    for model, stated in TABLE.models.items():
        models[stated.provider][model] = entry(stated)
    named = {"google": "google", "openai": "openai", "together": "togetherai"}
    written: JsonObject = {
        "package": "played",
        "version": "0.0.0",
        "generatedAt": "2026-01-01T00:00:00.000Z",
        "license": "MIT",
        "providers": {named[provider]: {"models": of_it} for provider, of_it in models.items()},
    }
    path = tmp_path_factory.mktemp("catalogue") / "model-catalogue.json"
    path.write_text(json.dumps(written), encoding="utf-8")
    return path


def made(catalogue: Path, model: str, base_url: str) -> InferenceClient:
    return create_inference_client(provider=TABLE.models[model].provider, model=model, base_url=base_url, api_key=KEY, catalogue=catalogue)


@final
@dataclass(frozen=True, slots=True)
class Playing:
    """A provider, played, that answers every request the same, and a client of it."""

    client: InferenceClient
    played: Played
    under: str
    """The path of the `baseUrl` the client was given, which the table's paths leave out."""

    def asked(self) -> list[str]:
        """Every request, by its method and its path from the `baseUrl`."""
        return [f"{asked.method} {asked.path.removeprefix(self.under)}" for asked in self.played.asked]


@asynccontextmanager
async def playing(catalogue: Path, model: str, answer: Answer) -> AsyncGenerator[Playing, None]:
    """The provider of `model`, which says `answer` to whatever it is asked. Every request it was sent is held to `providers`."""
    provider = TABLE.models[model].provider
    played: Played
    if provider == "google":
        played = google = Google()
        google.model = answer
        google.script(answer, answer, answer)
    elif provider == "openai":
        played = openai = OpenAI()
        openai.script(answer, answer, answer)
    elif provider == "together":
        played = together = Together()
        together.models = answer
        together.script(answer, answer, answer)
    else:
        raise AssertionError(f"the table has a model of {provider}, which nothing here plays")
    under = "" if provider == "google" else "/v1"
    async with played:
        client = made(catalogue, model, f"{played.origin}{under}")
        stated = TABLE.providers[provider]
        assert (client.max_concurrency, client.verify_detection_yield) == (stated.at_once, stated.checks_yield)
        yield Playing(client, played, under)
        for asked in played.asked:
            assert asked.headers[stated.key_header] == stated.key_value.format(key=KEY)


def answer_of(case: InferenceDriverCasesLimitsItem | InferenceDriverCasesAnswersItem) -> Answer:
    """What the provider of a case says: an answer with the status and the body it states, or no answer at all."""
    if case.status is None:
        return HANG_UP
    if case.answer_text is not None:
        return Answer(status=case.status, headers={"content-type": "text/html"}, body=case.answer_text.encode())
    return saying(case.answer, status=case.status)


def fails_as(failure: InferenceDriverCasesFailure, raised: BaseException, says: str) -> None:
    """Hold that `raised` is `failure`, in the words `says`. One the table names no class of is a plain error."""
    assert (type(raised), str(raised)) == (RuntimeError if failure.raises is None else FAILURES[failure.raises], says)
    if isinstance(raised, ProviderStatusError):
        assert raised.status == failure.status
    if isinstance(raised, StructuredReadError):
        assert raised.stop_reason == failure.stop_reason


async def failure_of(asking: Coroutine[None, None, object]) -> Exception:
    """The failure `asking` ends in. One that is answered fails the test."""
    try:
        answered = await asking
    except Exception as failed:
        return failed
    raise AssertionError(f"it was answered: {answered}")


def is_logged(rows: list[str], caplog: pytest.LogCaptureFixture) -> None:
    """Hold that what a driver logged above `debug` is the lines of the table's rows `rows`, each with its row's facts and no others."""
    levels = {"error": "ERROR", "warn": "WARNING", "info": "INFO"}
    records = [record for record in caplog.records if record.name == "xynolog_inference" and record.levelno > logging.DEBUG]
    assert [(record.levelname, record.getMessage()) for record in records] == [
        (levels[LOGGED[row].level], LOGGED[row].message) for row in rows
    ]
    for row, record in zip(rows, records, strict=True):
        assert {*vars(record)} - OF_A_RECORD == {*LOGGED[row].fields, *LOGGED[row].carries}, row


@final
@dataclass(frozen=True, slots=True)
class Counted:
    outcome: str
    input_tokens: int | None
    output_tokens: int | None


@pytest.fixture
def counted(monkeypatch: pytest.MonkeyPatch) -> list[Counted]:
    """Every generation the drivers count, as they count it."""
    kept: list[Counted] = []

    def keep(*, provider: str, model: str, started: float, outcome: str, input_tokens: int | None, output_tokens: int | None) -> None:
        assert TABLE.models[model].provider == provider
        assert started > 0
        kept.append(Counted(outcome, input_tokens, output_tokens))

    for provider in TABLE.providers:
        monkeypatch.setattr(f"xynolog_inference.{provider}.record", keep)
    return kept


def named(
    cases: Sequence[
        InferenceDriverCasesUnmadeItem | InferenceDriverCasesLimitsItem | InferenceDriverCasesRequestsItem | InferenceDriverCasesAnswersItem
    ],
) -> pytest.MarkDecorator:
    """One test for each of `cases`, by its name."""
    assert cases, "a section of the table states no case: this reads nothing"
    return pytest.mark.parametrize("case", [pytest.param(case, id=case.name) for case in cases])


def test_the_cases_held_to_a_drivers_own_rule_of_asking_again_are_the_tables() -> None:
    assert ASKED_ONCE in {case.name for case in TABLE.limits}
    assert WAIT_UNHEARD in {case.name for case in TABLE.answers}


@named(TABLE.unmade)
def test_no_client_is_made_for_a_model_that_cannot_be_asked_as_the_table_says(
    case: InferenceDriverCasesUnmadeItem, catalogue: Path
) -> None:
    with pytest.raises(CatalogueRequired) as unmade:
        made(catalogue, case.model, "http://127.0.0.1:1")
    assert str(unmade.value) == case.failure.says


@named(TABLE.limits)
def test_a_models_limits_are_learned_as_the_table_says(
    case: InferenceDriverCasesLimitsItem, catalogue: Path, caplog: pytest.LogCaptureFixture
) -> None:
    async def scenario() -> None:
        async with playing(catalogue, case.model, answer_of(case)) as playing_it:
            if case.failure is None:
                learned = await hurried(playing_it.client.limits())
                stated: JsonObject = {"contextTokens": learned.context_tokens, "maxOutputTokens": learned.max_output_tokens}
                if learned.accepts_temperature is not None:
                    stated["acceptsTemperature"] = learned.accepts_temperature
                assert stated == case.limits
                assert learned == InferenceLimits(
                    context_tokens=learned.context_tokens,
                    max_output_tokens=learned.max_output_tokens,
                    output_tokens_per_hour=None,
                    accepts_temperature=learned.accepts_temperature,
                )
            else:
                fails_as(case.failure, await failure_of(hurried(playing_it.client.limits())), case.failure.says)
            assert playing_it.asked() == (case.asked[:1] if case.name == ASKED_ONCE else case.asked)

    caplog.set_level(logging.DEBUG, logger="xynolog_inference")
    run(scenario())
    is_logged(case.logged, caplog)


def element_of(elements: InferenceDriverCasesElements) -> JsonObject:
    """The element an array is asked of, as the service that asks for it states it."""
    formats = WORKER_ANSWER_FORMATS.formats if elements.service == "worker" else LIBRARIAN_ANSWER_FORMATS.formats
    (element,) = [each.element for each in formats if each.name == elements.format]
    return thing(element, "an element")


@named(TABLE.requests)
def test_a_generation_posts_the_request_the_table_says(case: InferenceDriverCasesRequestsItem, catalogue: Path) -> None:
    async def scenario() -> None:
        # Whatever is made of the answer, the request was made: this one refuses it, which no driver asks again for.
        async with playing(catalogue, case.model, saying({"error": {"message": "no"}}, status=400)) as playing_it:
            client = playing_it.client
            refused = await failure_of(
                client.generate_text(case.prompt, case.max_tokens, case.temperature)
                if case.elements is None
                else client.generate_structured(case.prompt, case.max_tokens, case.temperature, element_of(case.elements))
            )
            if case.failure is None:
                assert isinstance(refused, ProviderStatusError)
                assert playing_it.asked() == [f"POST {case.path}"]
                assert playing_it.played.asked[0].json() == case.body
            else:
                fails_as(case.failure, refused, case.failure.says)
                assert playing_it.asked() == []

    run(scenario())


@named(TABLE.answers)
def test_an_answer_is_read_and_logged_and_counted_as_the_table_says(
    case: InferenceDriverCasesAnswersItem, catalogue: Path, caplog: pytest.LogCaptureFixture, counted: list[Counted]
) -> None:
    async def generated(client: InferenceClient) -> InferenceResponse | StructuredResponse:
        if case.structured:
            return await client.generate_structured("p", 100, 0.2, LOOSE)
        return await client.generate_text("p", 100, 0.2)

    async def scenario() -> None:
        async with playing(catalogue, case.model, answer_of(case)) as playing_it:
            if case.failure is None:
                answered = await hurried(generated(playing_it.client))
                assert case.stop_reason is not None
                spent = (
                    None
                    if case.input_tokens is None or case.output_tokens is None
                    else TokenUsage(input_tokens=case.input_tokens, output_tokens=case.output_tokens)
                )
                if case.elements is None:
                    assert case.text is not None
                    assert answered == InferenceResponse(text=case.text, stop_reason=case.stop_reason, usage=spent)
                else:
                    assert answered == StructuredResponse(items=[*case.elements], stop_reason=case.stop_reason, usage=spent)
            else:
                failed = await failure_of(hurried(generated(playing_it.client)))
                says = "Google API error (429): the quota is spent" if case.name == WAIT_UNHEARD else case.failure.says
                fails_as(case.failure, failed, says)

    caplog.set_level(logging.DEBUG, logger="xynolog_inference")
    run(scenario())
    is_logged(case.logged, caplog)
    assert counted == [Counted("success" if case.failure is None else "error", case.input_tokens, case.output_tokens)]
