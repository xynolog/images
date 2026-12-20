"""The Anthropic driver: a Claude model, asked through Anthropic's own library.

The library is not a dependency of this package. It comes with the extra
`xynolog-inference[anthropic]`, and this module is the one place it is
imported: whoever does not ask for this driver does not need it.

What this driver leans on in the library (`anthropic`, read at 2.4.0), so
that a new release of it is read for the same:

- It speaks API version 2026-10-21, in an `anthropic-version` header on
  every request. Under that version the provider refuses, with 400, a
  request that sends `temperature`, `top_p` or `top_k`, on every model and
  at any value, and the library has no parameter for any of them. So no
  request here sends one, and `limits().accepts_temperature` is false.
- It sends its key as `Authorization: Bearer`.
- It refuses to wait for a whole answer it reckons could take over ten
  minutes, at 128,000 tokens an hour (`_calculate_nonstreaming_timeout`).
  `_OUTPUT_TOKENS_PER_HOUR` below is that rate, and `tests/test_anthropic.py`
  asks the library where its refusal begins.
- It tries a request again, `max_retries` times, when the connection fails
  or the provider answers 408, 409, 429 or 500 and above. It waits as long
  as the refusal says, by `retry-after-ms`, or by `retry-after` in seconds
  or as a date, and has no ceiling of its own on that short of weeks.
- It obeys an `x-should-retry` header on a refusal before any of that
  (`_should_retry`): marked `false`, the refusal is raised at once, with no
  wait and no second asking. That is how this driver stops it at a wait of
  over two minutes (`_LONGEST_STATED_WAIT`), and `tests/test_anthropic.py`
  fails when a release stops obeying the header, or stops waiting as long as
  a refusal says.
- It takes the HTTP client its requests go through, which is `httpx2`'s, and
  that client calls a response hook with each answer before the library
  reads it. The client it is handed here is its own default
  (`DefaultAsyncHttpxClient`), with one hook.
- It builds a reply into typed models without checking it, so a member its
  types promise can be absent, and one that is no JSON object is built into
  nothing it promises. A reply given whole, and what is learned of the
  model, are read here as the JSON the provider wrote. A stream is put
  together by the library, which calls what it has a whole message even
  where the stream ended before its message did, so the message's end is
  looked for here.
- It traces its own calls, wherever the process has a tracer, and sends
  each call's trace context to the provider in a `traceparent` header: both
  by default. A service exports the spans its row of
  `protocol/specs/src/service-telemetry/telemetry.json` lists and no others, and a
  provider is no party to its traces, so the client is made with both off
  (`open_telemetry`). `False` alone would turn off the spans and leave the
  header.
- Its failures: `APIStatusError` carries the status the provider refused
  with, or the 200 a stream opened with, where the provider reported a
  failure inside it; `APIConnectionError` carries none. It has no failure of
  its own for a call that was cancelled, and catches no cancellation.
"""

import email.utils
import time
from collections.abc import Mapping, MutableMapping
from dataclasses import dataclass
from typing import Final, Literal, Protocol, final

from pydantic import JsonValue, TypeAdapter
from xynolog import service_texts
from xynolog.model import json_value

from xynolog_inference import _failures
from xynolog_inference._log import LOG
from xynolog_inference._once import Once
from xynolog_inference._structured import read_array
from xynolog_inference._telemetry import record
from xynolog_inference._tokens import Counts, as_usage, count, read_counts
from xynolog_inference.interface import (
    ElementSchema,
    InferenceLimits,
    InferenceResponse,
    ProviderStatusError,
    StructuredReadError,
    StructuredResponse,
    StructuredUnsupportedError,
)

try:
    from anthropic import APIStatusError, AsyncAnthropic, DefaultAsyncHttpxClient, Omit, omit
    from anthropic.types import OutputConfigParam
except ModuleNotFoundError as missing:
    # A module the library itself lacks is another failure, and is left as it is.
    if missing.name != "anthropic":
        raise
    raise ModuleNotFoundError(
        "The Anthropic driver needs Anthropic's `anthropic` library, which is not installed. "
        "It comes with the extra: install `xynolog-inference[anthropic]`.",
        name="anthropic",
    ) from missing

__all__ = ["AnthropicInferenceClient"]

_OBJECT: Final = TypeAdapter[dict[str, JsonValue]](dict[str, JsonValue])

# What a model's limits are asked of.
_LIMITS_FROM: Final = service_texts.worker_messages_said_limits_from_anthropic()

# The library's own worst-case rate: it reckons a call's longest duration as an
# hour for every 128,000 tokens asked for, and refuses to wait for a whole answer
# reckoned at over ten minutes. One number, used twice: for when to ask for a
# stream, below, and as `limits().output_tokens_per_hour`, the one thing this
# provider says of how long a call takes, from which a detection works out how
# much to ask for.
_OUTPUT_TOKENS_PER_HOUR: Final = 128_000

# Ten minutes at that rate: 21,333 tokens. Above it the answer is asked for as a
# stream and put together here: the same request, the same reading of the reply.
_NONSTREAMING_MAX_OUTPUT_TOKENS: Final = _OUTPUT_TOKENS_PER_HOUR // 6

# How many times the library asks again for a request that failed. Chosen, and
# not left to the library: two is its default today, and written here a release
# of the library cannot change it unnoticed.
#
# Two is right on what was measured. A failure that comes quickly (a 429, a 409,
# a quick 5xx) costs seconds, the library waits as long as the refusal says, up
# to the two minutes this driver lets it (`_LONGEST_STATED_WAIT`), and 429 is the
# answer to expect when several entity types are asked about at once. A call that
# hangs never reaches a second try: the worker bounds the whole call, and that
# bound ends it during the first.
#
# What would change it: a call that generates for minutes and then fails, again
# and again. Its tries together can outlast the worker's bound, which the worker
# reads as a text too large and answers by cutting it smaller, and a smaller text
# does not mend a failing server. That has not been seen. If it is, lower this
# number.
_MAX_RETRIES: Final = 2

# The longest wait a refusal may state and still be waited, in seconds. The
# library has no ceiling of its own on that short of weeks, so this is the
# ceiling. A refusal that states a longer wait is not waited and the request is
# not made again: the call fails at once, by the refusal's own status, and its
# failure says the wait the provider stated.
#
# Two minutes, on what a worker does around a call. It bounds a generation, every
# asking of it and the waits between, at ten minutes, and sizes a generation to
# five at the library's worst-case rate: two waits of two minutes and a generation
# of five are nine of the ten. A wait that fits is better waited than refused,
# since a job that fails is retried once at the most. A wait that does not fit
# can only run the call into that bound, which reports a timeout where the
# provider said "not now". And what is learned of a model is one asking that no
# caller's bound ends.
_LONGEST_STATED_WAIT: Final = 120


@final
@dataclass(frozen=True, slots=True)
class _Discovery:
    """What is learned of the model, once: its ceilings and whether it answers in a schema, from one request of the Models API."""

    limits: InferenceLimits
    structured_outputs_supported: bool


class _Answered(Protocol):
    """An answer to one HTTP request, as the library's HTTP client hands it to a response hook: what a hook here reads of it, and writes."""

    @property
    def is_success(self) -> bool: ...

    @property
    def headers(self) -> MutableMapping[str, str]: ...


def _number(text: str) -> float | None:
    """`text` as the number it is, or None."""
    try:
        return float(text)
    except ValueError:
        return None


def _until(date: str) -> float | None:
    """The seconds from now until `date`, which is a date as a header states one. None where it is no date."""
    try:
        when = email.utils.parsedate_tz(date)
        return None if when is None else email.utils.mktime_tz(when) - time.time()
    except (OverflowError, ValueError):
        return None


def _wait_not_waited(headers: Mapping[str, str]) -> str | None:
    """The header by which a refusal states a wait longer than this driver waits, as the provider wrote it.

    None where it states no wait, or one that is waited. The wait is read as
    the library reads it (`_parse_retry_after_header`): `retry-after-ms`
    first, where it is a number, and then `retry-after`, as seconds or as a
    date.
    """
    in_milliseconds = headers.get("retry-after-ms")
    milliseconds = None if in_milliseconds is None else _number(in_milliseconds)
    if in_milliseconds is not None and milliseconds is not None:
        if milliseconds / 1000 > _LONGEST_STATED_WAIT:
            return service_texts.worker_messages_waits_milliseconds(milliseconds=in_milliseconds)
        return None
    stated = headers.get("retry-after")
    if stated is None:
        return None
    seconds = _number(stated)
    if seconds is None:
        seconds = _until(stated)
    if seconds is not None and seconds > _LONGEST_STATED_WAIT:
        return service_texts.worker_messages_waits_seconds(seconds=stated)
    return None


async def _stop_at_a_wait_too_long(answered: _Answered) -> None:
    """Mark a refusal that states a wait longer than this driver waits as not to be asked again.

    The library obeys the mark before any rule of its own: it neither waits
    nor asks again, and raises the refusal at once. The mark replaces one the
    provider set: the wait decides. Every other answer is left as it came.
    """
    if not answered.is_success and _wait_not_waited(answered.headers) is not None:
        answered.headers["x-should-retry"] = "false"


def _stating_the_wait(failure: ProviderStatusError, refused: APIStatusError) -> ProviderStatusError:
    """`failure`, which also says the wait the provider stated in refusing, where this driver does not wait it."""
    said = _wait_not_waited(refused.response.headers)
    if said is None:
        return failure
    return ProviderStatusError(service_texts.worker_messages_errors_wait_stated(failure=str(failure), said=said), failure.status)


def _reported(body: object) -> tuple[JsonValue, JsonValue]:
    """The type and the words of a failure the provider reported inside a stream it had begun, where its event states them."""
    try:
        error = _OBJECT.validate_python(body).get("error")
    except ValueError:
        return None, None
    return (error.get("type"), error.get("message")) if isinstance(error, dict) else (None, None)


def _counts(said: dict[str, JsonValue]) -> Counts:
    """What the provider counted, where a reply states it."""
    return read_counts(said.get("usage"), "input_tokens", "output_tokens")


def _text_of(value: JsonValue) -> str | None:
    """`value`, where it is a text that is not empty."""
    return value if isinstance(value, str) and value else None


@final
class AnthropicInferenceClient:
    """The model `model` of the Anthropic API at `base_url`, asked with `api_key`."""

    def __init__(self, *, api_key: str, model: str, base_url: str) -> None:
        self.provider: Final = "anthropic"
        self.model_id: Final = model
        # A hosted API: one detection job uses a sliver of an account's rate limit (about a
        # request every 72 seconds, and no 429 with four types at once), so independent calls
        # are faster together. Nothing above four at once has been measured.
        self.max_concurrency: Final = 4
        # True of every real provider. That no lost yield has been seen here is not having
        # looked, and reading the text twice is the price of looking.
        self.verify_detection_yield: Final = True
        self._api_key: Final = api_key
        self._base_url: Final = base_url
        self._discovery: Final = Once(self._discover)

    async def limits(self) -> InferenceLimits:
        return (await self._discovery.get()).limits

    async def generate_text(self, prompt: str, max_tokens: int, temperature: float) -> InferenceResponse:
        LOG.debug(
            "Generating text with inference client",
            extra={"model": self.model_id, "promptLength": len(prompt), "maxTokens": max_tokens, "temperature": temperature},
        )
        # The temperature a caller states is not sent: the provider refuses one on every model.
        started = time.perf_counter()
        said, request_id = await self._recorded(started, prompt, max_tokens, omit)

        counts = _counts(said)
        text, stop_reason = self._answer(started, said, counts)
        self._record(started, "success", counts)
        LOG.info(
            "Text generation completed",
            extra={"model": self.model_id, "textLength": len(text), "stopReason": stop_reason, "providerRequestId": request_id},
        )
        return InferenceResponse(text=text, stop_reason=stop_reason, usage=as_usage(counts))

    async def generate_structured(
        self, prompt: str, max_tokens: int, temperature: float, element_schema: ElementSchema
    ) -> StructuredResponse:
        # Which model is asked is a matter of config, so the provider is asked whether this one
        # holds a reply to a schema, and one that does not say so is refused. A generation held
        # to nothing can come back unreadable, and an unreadable reply taken for an empty one
        # completes a job that found nothing. It is the same discovery `limits()` makes.
        discovery = await self._discovery.get()
        if not discovery.structured_outputs_supported:
            raise StructuredUnsupportedError(service_texts.worker_messages_errors_no_structured_outputs(model=self.model_id))

        LOG.debug(
            "Generating structured output with inference client",
            extra={"model": self.model_id, "promptLength": len(prompt), "maxTokens": max_tokens, "temperature": temperature},
        )
        # The schema is asked for at the level of the reply, with an array at its root: the
        # reply's text is the JSON. There is no tool, whose input would need a wrapper taken off,
        # and no assistant turn to begin the answer.
        output_config: OutputConfigParam = {"format": {"type": "json_schema", "schema": {"type": "array", "items": dict(element_schema)}}}
        started = time.perf_counter()
        said, request_id = await self._recorded(started, prompt, max_tokens, output_config)

        counts = _counts(said)
        text, stop_reason = self._answer(started, said, counts)
        try:
            items = read_array(text, stop_reason)
        except StructuredReadError as unread:
            self._record(started, "error", counts)
            LOG.error(
                "Structured response could not be read",
                extra={"model": self.model_id, "textLength": len(text), "stopReason": stop_reason, "reason": str(unread)},
            )
            raise

        self._record(started, "success", counts)
        LOG.info(
            "Structured generation completed",
            extra={"model": self.model_id, "items": len(items), "stopReason": stop_reason, "providerRequestId": request_id},
        )
        return StructuredResponse(items=items, stop_reason=stop_reason, usage=as_usage(counts))

    def _answer(self, started: float, said: dict[str, JsonValue], counts: Counts) -> tuple[str, str]:
        """The text of the reply's first text block, and why the model stopped.

        A reply the provider withheld, and one with no text or an empty one,
        is a failure.

        A refusal is asked about first: what a refused reply carries is not
        an answer, however much of one it looks like.

        A model that reasons before it answers can spend the whole budget
        first: the reply then holds no text block, or an empty one. Cut off
        before its first character is still cut off, so the stop reason goes
        with the failure, and `max_tokens` is read as a budget too small.
        """
        stop_reason = _text_of(said.get("stop_reason")) or "unknown"
        if stop_reason == "refusal":
            self._record(started, "error", counts)
            details = said.get("stop_details")
            category = _text_of(details.get("category")) if isinstance(details, dict) else None
            explanation = details.get("explanation") if isinstance(details, dict) else None
            why = "" if category is None else service_texts.worker_messages_stop_details_category(category=category)
            raise _failures.withheld(self.model_id, stop_reason, why + _failures.explained(explanation), category=category)
        content = said.get("content")
        blocks = [block for block in content if isinstance(block, dict)] if isinstance(content, list) else []
        text = next((block.get("text") for block in blocks if block.get("type") == "text"), None)
        if not isinstance(text, str) or not text:
            self._record(started, "error", counts)
            LOG.error(
                "Empty response from Anthropic",
                extra={"model": self.model_id, "stopReason": stop_reason, "contentTypes": [block.get("type") for block in blocks]},
            )
            raise StructuredReadError(service_texts.worker_messages_details_empty(), stop_reason)
        return text, stop_reason

    def _library(self) -> AsyncAnthropic:
        """The library's client, for one call. It is closed when the call ends, so a driver holds nothing open and has nothing to close.

        Its timeout is left as the library has it (five seconds to connect,
        ten minutes for each of the rest): the library refuses to wait for a
        whole answer only while that is so. Its HTTP client is the library's
        own default, made here so that it carries the hook that stops the
        library at a wait too long. Its tracing is off, and so is the trace
        context it would send the provider.
        """
        return AsyncAnthropic(
            api_key=self._api_key,
            base_url=self._base_url,
            max_retries=_MAX_RETRIES,
            http_client=DefaultAsyncHttpxClient(event_hooks={"response": [_stop_at_a_wait_too_long]}),
            open_telemetry={"traces": False, "propagation": False},
        )

    async def _discover(self) -> _Discovery:
        async with self._library() as library:
            # The Models API states each model's ceilings and what it can do, so there is no
            # table here to go stale when a model is released.
            try:
                response = await library.models.with_raw_response.retrieve(self.model_id)
                answer = await response.text()
            except APIStatusError as refused:
                refusal = _failures.limits_refused(self.model_id, _LIMITS_FROM, refused.status_code, refused.response.text)
                raise _stating_the_wait(refusal, refused) from refused
            except Exception as unlearned:
                raise _failures.limits_unanswered(self.model_id, _LIMITS_FROM) from unlearned
        try:
            stated = _OBJECT.validate_python(json_value(answer))
        except ValueError as not_an_object:
            raise _failures.limits_unstated(self.model_id, _LIMITS_FROM) from not_an_object
        context_tokens, max_output_tokens = count(stated.get("max_input_tokens")), count(stated.get("max_tokens"))
        if context_tokens is None or max_output_tokens is None:
            raise _failures.limits_unstated(self.model_id, _LIMITS_FROM)
        # A model the provider says nothing of here is read as one that does not answer in
        # a schema: a structured generation is then refused, and nothing is guessed.
        capabilities = stated.get("capabilities")
        structured_outputs = capabilities.get("structured_outputs") if isinstance(capabilities, dict) else None
        return _Discovery(
            limits=InferenceLimits(
                context_tokens=context_tokens,
                max_output_tokens=max_output_tokens,
                output_tokens_per_hour=_OUTPUT_TOKENS_PER_HOUR,
                accepts_temperature=False,
            ),
            structured_outputs_supported=isinstance(structured_outputs, dict) and structured_outputs.get("supported") is True,
        )

    async def _recorded(
        self, started: float, prompt: str, max_tokens: int, output_config: OutputConfigParam | Omit
    ) -> tuple[dict[str, JsonValue], str | None]:
        """Ask for one generation. A request that fails is counted, and is raised as the interface states a generation's failures."""
        try:
            return await self._request(prompt, max_tokens, output_config)
        except APIStatusError as refused:
            self._record(started, "error", (None, None))
            if refused.response.is_success:
                # A failure the provider reported inside a stream it had begun: the library builds
                # it from the response the stream opened with. No status refused this generation.
                raise _failures.failed(self.provider, self.model_id, *_reported(refused.body)) from refused
            refusal = _failures.refused(self.provider, self.model_id, refused.status_code, refused.response.text)
            raise _stating_the_wait(refusal, refused) from refused
        except StructuredReadError:
            self._record(started, "error", (None, None))
            raise
        except Exception as unanswered:
            # A connection that ended, and a stream that told no whole message.
            self._record(started, "error", (None, None))
            raise _failures.unanswered(self.provider, self.model_id, unanswered) from unanswered
        except BaseException:
            # A caller that cancelled. The library has no failure of its own for a cancelled call
            # and catches no cancellation, so that reaches the caller as it is.
            self._record(started, "error", (None, None))
            raise

    async def _request(
        self, prompt: str, max_tokens: int, output_config: OutputConfigParam | Omit
    ) -> tuple[dict[str, JsonValue], str | None]:
        """The provider's reply to one generation, as the JSON it was, and the id the provider gave the request.

        The request is made in the caller's own task: cancelling the caller
        ends the attempt under way, and with it the library's waiting to try
        again.
        """
        async with self._library() as library:
            if max_tokens > _NONSTREAMING_MAX_OUTPUT_TOKENS:
                async with library.messages.stream(
                    model=self.model_id,
                    max_tokens=max_tokens,
                    messages=[{"role": "user", "content": prompt}],
                    output_config=output_config,
                ) as stream:
                    ended = False
                    async for event in stream:
                        ended = ended or event.type == "message_stop"
                    if not ended:
                        raise EOFError("the stream ended before its message did")
                    message = await stream.get_final_message()
                    return _OBJECT.validate_python(message.to_dict(mode="json")), stream.request_id
            # Asked for with its headers, which is where the provider states the request's id, and as the
            # provider wrote it: the library's typed reply is built without being checked.
            response = await library.messages.with_raw_response.create(
                model=self.model_id,
                max_tokens=max_tokens,
                messages=[{"role": "user", "content": prompt}],
                output_config=output_config,
            )
            answer = await response.text()
        try:
            return _OBJECT.validate_python(json_value(answer)), response.request_id
        except ValueError as not_an_object:
            raise _failures.not_an_object(self.provider, self.model_id) from not_an_object

    def _record(self, started: float, outcome: Literal["success", "error"], counts: Counts) -> None:
        input_tokens, output_tokens = counts
        record(
            provider=self.provider,
            model=self.model_id,
            started=started,
            outcome=outcome,
            input_tokens=input_tokens,
            output_tokens=output_tokens,
        )
