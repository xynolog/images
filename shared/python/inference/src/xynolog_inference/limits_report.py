"""The limits report: how a service that holds inference clients tells everyone else what its engines can take.

A service with a provider's key is the only one that can ask the provider
about a model. It answers a request for limits with the discovered limits of
its own engines, and a client reads them beside the knowledge base's
engines.

Nothing is kept here. A client keeps the limits it learned, shares one asking
among the callers that ask at once, and forgets a failure, so a provider that
was down for a moment is asked again at the next report. A report never fails
and never waits on a provider: an engine whose limits could not be learned,
or were not learned in time, is left out of it.

The request is one of the bus's limits operations, one for each service that
holds a key: the Worker answers `job:limits-requested`, and the Librarian
`gather:limits-requested` and `match:limits-requested`.
"""

import asyncio
from collections.abc import Sequence

from xynolog.bus import Bus, Heard
from xynolog.channel import Operation
from xynolog.errors import XynologError
from xynolog.model import stated
from xynolog.service_texts import worker_messages_logged_limits_late_fields_budget_ms
from xynolog.timing import INFERENCE_LIMITS_TIMEOUT_MS
from xynolog.types import (
    CommandError,
    Delivered,
    Engine,
    EngineLimits,
    InferenceLimits,
    InferenceLimitsRequest,
    InferenceLimitsResult,
    InferenceLimitsResultResponse,
)

from xynolog_inference._log import LOG
from xynolog_inference.interface import InferenceClient

__all__ = ["answer_limits_requests", "report_limits"]


async def _consult(client: InferenceClient) -> InferenceLimits | None:
    """One client's limits as the wire carries them (the SDK's `InferenceLimits`), or None where they were not learned in time."""
    engine = f"{client.provider} {client.model_id}"
    # A discovery states no bound of its own that is as short as Protocol's, and without one a
    # provider that hangs would hold every report. Nothing is lost by not waiting: the client's
    # asking goes on, and the next report has what it learned.
    budget = asyncio.timeout(INFERENCE_LIMITS_TIMEOUT_MS / 1000)
    try:
        async with budget:
            discovered = await client.limits()
    except Exception as failed:
        if budget.expired():
            waited = worker_messages_logged_limits_late_fields_budget_ms(budget_ms=str(INFERENCE_LIMITS_TIMEOUT_MS))
            LOG.debug("Limits report: consult exceeded budget — engine left out", extra={"engine": engine, "budgetMs": waited})
        else:
            LOG.debug("Limits report: consult failed — engine left out", extra={"engine": engine, "reason": str(failed)})
        return None
    # What the wire's schema declares, and no more: a driver's limits also carry the provider's
    # rate, which is for a worker's own budget and has no reader on the wire. Whether the model
    # takes a temperature may be left out on the wire, and is when the driver makes no claim.
    return stated(
        InferenceLimits(
            context_tokens=discovered.context_tokens,
            max_output_tokens=discovered.max_output_tokens,
            accepts_temperature=discovered.accepts_temperature,
        )
    )


async def report_limits(clients: Sequence[InferenceClient]) -> list[EngineLimits]:
    """The discovered limits of each distinct engine among `clients`, in the order given.

    An engine whose limits could not be learned, or were not learned in time, is left out.
    """
    distinct: dict[Engine, InferenceClient] = {}
    for client in clients:
        distinct.setdefault(Engine(provider=client.provider, model=client.model_id), client)
    consulted = await asyncio.gather(*(_consult(client) for client in distinct.values()))
    return [EngineLimits(engine=engine, limits=limits) for engine, limits in zip(distinct, consulted, strict=True) if limits is not None]


async def _answer(
    bus: Bus,
    operation: Operation[InferenceLimitsRequest, InferenceLimitsResult, CommandError],
    clients: Sequence[InferenceClient],
    request: Heard[InferenceLimitsRequest],
) -> None:
    """Answer one request with a report, as `Bus.answer` answers one; an answer that cannot be sent is said in the log."""

    async def report(_: Delivered[InferenceLimitsRequest]) -> InferenceLimitsResult:
        return InferenceLimitsResult(response=InferenceLimitsResultResponse(limits=await report_limits(clients)))

    try:
        await bus.answer(operation, request, report)
    except XynologError as failed:
        LOG.error("Limits report could not be sent", extra={"operation": operation.request.name, "error": str(failed)})


async def answer_limits_requests(
    bus: Bus, operation: Operation[InferenceLimitsRequest, InferenceLimitsResult, CommandError], clients: Sequence[InferenceClient]
) -> None:
    """Answer every request of `operation` that `bus` delivers with the limits of `clients`, for as long as this is awaited.

    Each request is answered once, as `Bus.answer` answers one: on the
    operation's result channel, with the request's correlation id, in the
    trace it was sent under. Each is
    answered as its own report is made, so a provider that is slow to one
    request holds up no other. The bus's stream must name the operation's
    request channel.

    It returns when the bus's frames end, once the answers under way are
    sent. Cancelled, it stops listening and ends the reports it was making.
    """
    async with bus.frames(operation.request) as requests, asyncio.TaskGroup() as answering:
        async for request in requests:
            answering.create_task(_answer(bus, operation, clients, request))
