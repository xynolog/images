"""How a driver fails, in the words every service's drivers fail in, and the line each failure of a generation is logged in.

The words are Protocol's (`worker/messages`): `errors` states each failure,
and `logged` each line. A function here makes one failure, for its caller to
raise. One of a generation also writes the failure's line, so that a failure
is logged once, whichever driver makes it. What is one provider's own, such
as the line of an answer with no text, is in its driver.
"""

from typing import Final

from pydantic import JsonValue, TypeAdapter
from xynolog import service_texts
from xynolog.model import json_value
from xynolog.service_tables import INFERENCE_PROVIDER_KEYS, WORKER_MESSAGES
from xynolog.types import InferenceProvider

from xynolog_inference._log import LOG
from xynolog_inference.interface import ProviderStatusError, ProviderWithheldError, StructuredReadError, StructuredUnsupportedError

_OBJECT: Final = TypeAdapter[dict[str, JsonValue]](dict[str, JsonValue])
_LINES: Final = {row.name: row.message for row in WORKER_MESSAGES.logged}


def _called(provider: InferenceProvider) -> str:
    """What a provider is called where a person reads of it."""
    return INFERENCE_PROVIDER_KEYS.providers[provider].called


def _causes(failure: BaseException) -> str:
    """A failure's words and those of what caused it, the first first. One with no words of its own is named by its kind."""
    said: list[str] = []
    cause: BaseException | None = failure
    while cause is not None:
        words = str(cause) or type(cause).__name__
        if words not in said:
            said.append(words)
        cause = cause.__cause__ or (None if cause.__suppress_context__ else cause.__context__)
    return ": ".join(said)


def refused_in(body: str) -> str:
    """The provider's own words for a refusal: its body's `error.message`, where that is a text, and otherwise the body as it was sent."""
    try:
        error = _OBJECT.validate_python(json_value(body)).get("error")
    except ValueError:
        return body
    message = error.get("message") if isinstance(error, dict) else None
    return message if isinstance(message, str) else body


def explained(explanation: JsonValue) -> str:
    """What a failure's words end in, where the provider explained itself in a text that is not empty."""
    if not isinstance(explanation, str) or not explanation:
        return ""
    return service_texts.worker_messages_stop_details_explanation(explanation=explanation)


def refused(provider: InferenceProvider, model: str, status: int, body: str) -> ProviderStatusError:
    """A generation the provider refused with `status`, in the answer `body`."""
    said = refused_in(body)
    LOG.error(_LINES["generation-refused"], extra={"provider": provider, "model": model, "status": str(status), "said": said})
    return ProviderStatusError(
        service_texts.worker_messages_errors_refused(called=_called(provider), status=str(status), message=said), status
    )


def unanswered(provider: InferenceProvider, model: str, cause: BaseException) -> RuntimeError:
    """A generation that ended with no status and no whole answer, for `cause`, which its caller raises it from."""
    LOG.error(_LINES["generation-unanswered"], extra={"provider": provider, "model": model, "reason": _causes(cause)})
    return RuntimeError(service_texts.worker_messages_errors_generation_unanswered(model=model, called=_called(provider)))


def failed(provider: InferenceProvider, model: str, code: JsonValue, explanation: JsonValue) -> RuntimeError:
    """A generation the provider answered as failed, by the `code` it states."""
    stated = code if isinstance(code, str) and code else "unknown"
    LOG.error(_LINES["generation-failed"], extra={"provider": provider, "model": model, "code": stated})
    return RuntimeError(
        service_texts.worker_messages_errors_generation_failed(called=_called(provider), code=stated, why=explained(explanation))
    )


def not_an_object(provider: InferenceProvider, model: str) -> StructuredReadError:
    """An answer given whole whose body is not a JSON object."""
    LOG.error(_LINES["not-an-object"], extra={"provider": provider, "model": model})
    return StructuredReadError(service_texts.worker_messages_details_not_an_object(), "unknown")


def several(provider: InferenceProvider, model: str, stop_reason: str, answers: int) -> StructuredReadError:
    """An answer that holds `answers`, where one was asked for. None of them is chosen."""
    LOG.error(_LINES["several"], extra={"provider": provider, "model": model, "stopReason": stop_reason, "answers": str(answers)})
    return StructuredReadError(service_texts.worker_messages_details_several(count=str(answers)), stop_reason)


def withheld(model: str, reason: str, why: str, *, category: str | None = None) -> ProviderWithheldError:
    """An answer the provider withheld, for its own word `reason`. `why` is what it said beside it, as the words end."""
    LOG.error(_LINES["withheld"], extra={"model": model, "stopReason": reason, "category": category})
    return ProviderWithheldError(service_texts.worker_messages_errors_withheld(reason=reason, why=why), reason)


def not_held_to_a_schema(model: str) -> StructuredUnsupportedError:
    """An array asked of a model its catalogue does not say holds a reply to a schema. Nothing was asked of the provider."""
    return StructuredUnsupportedError(service_texts.worker_messages_errors_catalogue_no_structured_outputs(model=model))


def limits_refused(model: str, source: str, status: int, body: str) -> ProviderStatusError:
    """A model's limits asked of `source`, which the provider refused with `status`, in the answer `body`."""
    return ProviderStatusError(
        service_texts.worker_messages_errors_limits_refused(model=model, source=source, status=str(status), message=refused_in(body)),
        status,
    )


def limits_unanswered(model: str, source: str) -> RuntimeError:
    """A model's limits asked of `source`, where no whole answer came. Its caller raises it from what ended the asking."""
    return RuntimeError(service_texts.worker_messages_errors_limits_unanswered(model=model, source=source))


def limits_unstated(model: str, source: str) -> RuntimeError:
    """A model's limits asked of `source`, whose answer states none."""
    return RuntimeError(service_texts.worker_messages_errors_limits_unstated(model=model, source=source))
