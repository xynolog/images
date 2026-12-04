"""Each knowledge base the service serves, apart from every other: started, confirmed, worked at, and started again or left refused.

`protocol/contract/WORKER-SERVICE.md` § Knowledge bases states it. What happens at
one knowledge base happens there alone. The service starts every one at once,
and each is, at any moment, `starting` (signing in, opening its stream,
confirming it, or waiting to start again), `working` (confirmed, its engines
claiming), or `refused`.

The agent at a knowledge base (`xynolog_worker.agent`) says what ended its
work there. A refusal is said once in the log, at `error`, and the knowledge
base stays refused until the service is started again. Trouble is said at
`warning`, with the wait before the knowledge base is started again, signed
in afresh: the SDK's `reconnectMs`, twice the wait before it each further
time, up to `maxReconnectMs`, and `reconnectMs` again once it has been
confirmed again. Every other knowledge base keeps its stream and its jobs
throughout. A service every knowledge base of which has refused it has
nothing left to do, and ends.
"""

import asyncio
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from typing import Final, Literal, final

from xynolog import service_texts
from xynolog.http import KeyCredential, ServiceToken
from xynolog.timing import MAX_RECONNECT_MS, ClientTiming, TransportTiming
from xynolog.types import WorkerHealth, WorkerKnowledgeBaseConfig, WorkerKnowledgeBaseHealth, WorkerKnowledgeBaseHealthState
from xynolog_inference.interface import InferenceClient
from xynolog_service.config import Refused
from xynolog_service.knowledge_base import log_confirmed

from xynolog_worker.agent import AgentWorker, KnowledgeBaseRefused, KnowledgeBaseTrouble, engine_of
from xynolog_worker.log import LOG


@final
@dataclass(frozen=True, slots=True)
class Served:
    """A knowledge base of the document, as the service is started for it.

    Its entry; the account the service signs in as there; and a client of
    each of its engines' providers and models, in its entry's order.
    """

    entry: WorkerKnowledgeBaseConfig
    credential: KeyCredential
    clients: tuple[InferenceClient, ...]


@final
class KnowledgeBase:
    """One knowledge base the service serves, supervised: its state, what it says of itself, and its work, life after life.

    `confirmed` is told each time the knowledge base is confirmed.
    `client_timing` and `transport_timing` are how long its agent's requests
    wait; the wait before it is started again begins at the transports'
    `reconnect_ms`.
    """

    def __init__(
        self, served: Served, *, confirmed: Callable[[], None], client_timing: ClientTiming, transport_timing: TransportTiming
    ) -> None:
        self._served: Final = served
        self._confirmed: Final = confirmed
        self._client_timing: Final = client_timing
        self._transport_timing: Final = transport_timing
        self._state: WorkerKnowledgeBaseHealthState = "starting"
        self._agent: AgentWorker | None = None
        """The agent at work there, once it is confirmed and for as long as it works."""

    @property
    def state(self) -> WorkerKnowledgeBaseHealthState:
        return self._state

    def health(self) -> WorkerKnowledgeBaseHealth:
        """What the health endpoint says of it: its domain and state, and, while it is working, the agent's DID there and its engines."""
        if self._agent is not None:
            return self._agent.health()
        return WorkerKnowledgeBaseHealth(domain=self._served.entry.domain, state=self._state)

    async def run(self, told_to_stop: asyncio.Event) -> None:
        """Work at the knowledge base until it refuses the service, or is stopped: trouble ends a life, and another begins after a wait.

        Told to stop while it is being confirmed, it returns. A failure nothing
        classifies is raised.
        """
        entry = self._served.entry
        reconnect_ms = self._transport_timing.reconnect_ms
        wait_ms = reconnect_ms
        while True:
            LOG.info(
                "Starting the agent",
                extra={"domain": entry.domain, "baseUrl": entry.gateway_url, "engines": [engine_of(engine) for engine in entry.engines]},
            )
            # Each life signs in afresh: nothing of the last one's account is kept.
            agent = AgentWorker(
                entry,
                self._served.clients,
                service=ServiceToken(self._served.credential, timing=self._transport_timing),
                client_timing=self._client_timing,
                transport_timing=self._transport_timing,
            )
            try:
                async with agent:
                    if not await agent.open(told_to_stop):
                        return
                    log_confirmed(LOG, entry.domain, agent.did)
                    self._agent, self._state = agent, "working"
                    wait_ms = reconnect_ms
                    self._confirmed()
                    await agent.work()
                # Its work returns only when it was stopped.
                return
            except KnowledgeBaseRefused as refused:
                self._agent, self._state = None, "refused"
                LOG.error(
                    "Knowledge base refused the worker",
                    extra={
                        "domain": service_texts.worker_messages_logged_refused_fields_domain(domain=entry.domain),
                        "reason": str(refused),
                    },
                )
                return
            except KnowledgeBaseTrouble as trouble:
                self._agent, self._state = None, "starting"
                LOG.warning(
                    "Knowledge base in trouble \N{EM DASH} starting it again",
                    extra={
                        "domain": service_texts.worker_messages_logged_trouble_fields_domain(domain=entry.domain),
                        "error": str(trouble),
                        "waitMs": wait_ms,
                    },
                )
            await asyncio.sleep(wait_ms / 1000)
            wait_ms = min(wait_ms * 2, MAX_RECONNECT_MS)

    async def stop(self) -> None:
        """Stop its engines' claiming: a job held there is failed first, and no other claimed. Its `run` returns, or ends where it waits."""
        agent = self._agent
        if agent is not None:
            await agent.stop()


@final
class KnowledgeBases:
    """Every knowledge base of the document, at work at once, in its order, each with `client_timing` and `transport_timing`."""

    def __init__(self, served: Sequence[Served], *, client_timing: ClientTiming, transport_timing: TransportTiming) -> None:
        self._first_confirmed: Final = asyncio.Event()
        self._each: Final = tuple(
            KnowledgeBase(one, confirmed=self._first_confirmed.set, client_timing=client_timing, transport_timing=transport_timing)
            for one in served
        )

    @property
    def each(self) -> tuple[KnowledgeBase, ...]:
        return self._each

    async def confirmed(self) -> None:
        """Return once a knowledge base has been confirmed, the first time any is."""
        await self._first_confirmed.wait()

    def health(self) -> WorkerHealth:
        """What the health endpoint answers: each knowledge base, in the document's order."""
        return WorkerHealth(status="ok", knowledge_bases=[knowledge_base.health() for knowledge_base in self._each])

    async def work(self, told_to_stop: asyncio.Event) -> int:
        """Work at every knowledge base until the service is told to stop, or every one has refused it: the status the process exits with.

        Told to stop, each stops, failing a job still held there first, and
        the status is 0. Every one refused, it is 1, for whatever supervises
        the service to start it again with a document or a grant that has
        changed. Where none was confirmed first, it raises `Refused` instead,
        for the service to say as it says every refusal to start. A failure
        nothing classifies, at any of them, is raised.
        """
        stopping = asyncio.ensure_future(told_to_stop.wait())
        running = [asyncio.ensure_future(knowledge_base.run(told_to_stop)) for knowledge_base in self._each]
        waiting: set[asyncio.Task[None] | asyncio.Task[Literal[True]]] = {stopping, *running}
        try:
            while waiting != {stopping}:
                ended, waiting = await asyncio.wait(waiting, return_when=asyncio.FIRST_COMPLETED)
                if stopping in ended:
                    LOG.info("Shutting down")
                    await asyncio.gather(*(knowledge_base.stop() for knowledge_base in self._each))
                    return 0
                for refused in ended:
                    # A knowledge base whose work returned unstopped refused the service; one whose work raised, raises.
                    refused.result()
        finally:
            for task in (stopping, *running):
                task.cancel()
            await asyncio.gather(stopping, *running, return_exceptions=True)
        if not self._first_confirmed.is_set():
            raise Refused(service_texts.worker_messages_boot_none_admits())
        return 1
