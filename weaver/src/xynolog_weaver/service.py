"""The Weaver service as a process: what it is started with, how it refuses to start, the order it starts in, and how it stops.

It is started with the path of its configuration document (`--config`), its
own account at the issuer (`XYNOLOG_OIDC_CLIENT_ID` and
`XYNOLOG_OIDC_CLIENT_SECRET`), and the variable its document names for the
graph database's password. Beside those it reads the variables that say
where its telemetry goes (`protocol/contract/WEAVER.md` § Environment), and no
other. This is the one module that reads the process's environment and its
arguments: everything else is handed what it needs.

Everything it is started with is read before anything is dialled, so a
service that cannot start says so while an operator is watching it boot: one
line on stderr, the boot refusal's `line`
(`service_texts.service_environment_boot_refusals_line`), and status 1. Once it
has started, everything it writes is its log, on stdout.

It starts in the order `protocol/contract/WEAVER.md` § Boot states: it signs in
as its account, asks the knowledge base which it is on a stream that names
nothing it answers, refusing to start where it is not the one its document
names, connects to the graph database, follows the record, opens its health
port, and once its first sweep of the record is done runs reconcile.
Following, it sweeps the record again each time its stream opens after a drop
(`xynolog_service.follower`). A reconcile that fails is said, in the log and
at the health port, and does not end the service: ending it would make the
graph no fresher, and would take away the one thing still applying what
arrives. Told to stop, it stops applying, closes what it holds open, and
exits with status 0.
"""

import asyncio
import os
import signal
import sys
from collections.abc import Awaitable, Callable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Final, final

from xynolog import service_texts
from xynolog.bus import Bus, reply_channels_for
from xynolog.channels import PERSISTED_EVENT_TYPES, WEAVE_REBUILD
from xynolog.http import AgentToken, Credential, HttpTransport, ServiceToken
from xynolog.identity import kb_did
from xynolog.model import written
from xynolog.timing import ClientTiming, TransportTiming
from xynolog.types import KbDid, WeaverConfig, WeaverHealth, WeaverHealthReconcile, WeaverHealthReconcileSummary
from xynolog_graph.factory import create_graph_database
from xynolog_graph.interface import GraphDatabase
from xynolog_service.archivist import Archivist
from xynolog_service.config import Refused, config_path_of, service_account_of
from xynolog_service.connect import connected
from xynolog_service.follower import Cursors
from xynolog_service.health import Health, bind_health
from xynolog_service.knowledge_base import CONFIRMING_CHANNELS, confirmed, log_confirmed
from xynolog_service.log import configure
from xynolog_service.observability import Exporting, install

from xynolog_weaver.config import SERVICE, graph_password_of, read_weaver_config
from xynolog_weaver.history import READ
from xynolog_weaver.log import LOG
from xynolog_weaver.weaver import Reconciled, Weaver, words_of

CHANNELS: Final[tuple[str, ...]] = (*PERSISTED_EVENT_TYPES, WEAVE_REBUILD.name, *reply_channels_for(*READ))
"""What the Weaver's stream names: every event of the record, the command it answers, and the replies of what it asks."""


@final
@dataclass(frozen=True, slots=True)
class _Started:
    """Everything the service is started with: its document, its account, and the store of its graph database, not yet connected."""

    config: WeaverConfig
    credential: Credential
    graph: GraphDatabase


def boot(arguments: Sequence[str], environment: Mapping[str, str]) -> _Started:
    """Read everything the service is started with, and raise for what it cannot start on. Nothing is dialled."""
    config = read_weaver_config(config_path_of(SERVICE, arguments))
    # What is written from the document's level: the service's own code, the graph stores', the shared package's and the SDK's.
    configure(SERVICE, config.log_level, config.log_format, own=(LOG.name, "xynolog_graph", "xynolog_service", "xynolog"))
    credential = service_account_of(SERVICE, config.identity.issuer, environment)
    graph = create_graph_database(config.graph, password=graph_password_of(config, environment))
    return _Started(config=config, credential=credential, graph=graph)


@final
@dataclass(slots=True)
class _Pass:
    """One pass, as the health endpoint reports its latest run: its `phase`, and its `summary` or its `error`."""

    now: WeaverHealthReconcile


async def _run_pass(name: str, run: Callable[[], Awaitable[WeaverHealthReconcileSummary]], state: _Pass) -> None:
    """Run one pass, and say in `state` how it went: of this run alone. It raises nothing but its being cancelled."""
    state.now = WeaverHealthReconcile(phase="running")
    try:
        summary = await run()
    except Exception as failure:
        state.now = WeaverHealthReconcile(phase="failed", error=words_of(failure))
        # The one alarm that a pass failed: the health endpoint carries the failed phase and answers `ok` all the same.
        LOG.error("Pass failed: continuing with a graph that may be behind", extra={"pass": name, "error": words_of(failure)})
    else:
        state.now = WeaverHealthReconcile(phase="done", summary=summary)


async def _listening(port: int, health: Health) -> asyncio.Server:
    """The health endpoint, holding its port and answering nothing yet. Refused where the port cannot be taken."""
    try:
        return await bind_health(port, health)
    except OSError as unheard:
        raise Refused(f"Cannot listen on port {port}: {unheard}") from unheard


async def _serve(started: _Started, exporting: Exporting | None) -> None:
    """Follow the record until the process is told to stop. `exporting` is the process's telemetry, where it exports any."""
    config = started.config
    loop = asyncio.get_running_loop()
    told_to_stop = asyncio.Event()
    for told in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(told, told_to_stop.set)

    reconcile = _Pass(WeaverHealthReconcile(phase="pending"))
    # The document sets no timing: the protocol's table bounds every request.
    client_timing = ClientTiming()
    transport_timing = TransportTiming()
    account = ServiceToken(started.credential, timing=transport_timing)

    async with AgentToken(config.gateway_url, service=account, timing=transport_timing) as agent:
        LOG.info("Agent ready", extra={"did": agent.did})
        # The graph is not reached before the knowledge base says it is the one the document names.
        kb = kb_did(config.kb.domain)
        async with HttpTransport(
            config.gateway_url, token=agent.token, refresher=agent.refresh, channels=CONFIRMING_CHANNELS, timing=transport_timing
        ) as asking:
            if not await confirmed(Bus(asking, client_timing), config.kb.domain, told_to_stop):
                LOG.info("Shutting down")
                return
        log_confirmed(LOG, config.kb.domain, agent.did)
        await connected("graph database", started.graph.connect())
        LOG.info("Graph database ready", extra={"type": config.graph.type})
        try:
            async with (
                Archivist(SERVICE, host=config.archivist.host, port=config.archivist.port, account=account) as archivist,
                HttpTransport(
                    config.gateway_url, token=agent.token, refresher=agent.refresh, channels=CHANNELS, timing=transport_timing
                ) as transport,
                Weaver(
                    started.graph,
                    transport,
                    timing=client_timing,
                    record=archivist,
                    annotations=archivist,
                    cursors=Cursors(Path(config.cursors_path)),
                ) as weaver,
            ):
                LOG.info("Following the record")
                health = await _listening(
                    config.port,
                    lambda: written(WeaverHealth(status="ok", kb=KbDid(kb), following=weaver.follower.said(), reconcile=reconcile.now)),
                )
                try:
                    await health.start_serving()
                    LOG.info("Health endpoint ready", extra={"port": config.port})

                    async def passes() -> None:
                        # Once the first sweep has brought the graph in step with the record: what the graph lost that no
                        # event will touch again.
                        await weaver.follower.swept()
                        await _run_pass("reconcile", lambda: _said(weaver.reconcile()), reconcile)

                    passing = asyncio.ensure_future(passes())
                    sampling = None if exporting is None else asyncio.ensure_future(exporting.sample_the_loop())
                    running = (passing, *(() if sampling is None else (sampling,)))
                    try:
                        await told_to_stop.wait()
                        LOG.info("Shutting down")
                    finally:
                        for task in running:
                            task.cancel()
                        await asyncio.gather(*running, return_exceptions=True)
                except Exception:
                    # A failure nothing caught, in a service that had started: it is counted, and the process exits for it.
                    if exporting is not None:
                        exporting.died()
                    raise
                finally:
                    health.close()
                    await health.wait_closed()
        finally:
            await started.graph.disconnect()


async def _said(passing: Awaitable[Reconciled]) -> WeaverHealthReconcileSummary:
    """What a pass did, as the health endpoint reports it."""
    return (await passing).said()


def main() -> int:
    """Run the service, and answer the status the process exits with."""
    exporting: Exporting | None = None
    try:
        started = boot(sys.argv[1:], os.environ)
        exporting = install(SERVICE, os.environ, kb=kb_did(started.config.kb.domain))
        asyncio.run(_serve(started, exporting))
    except Exception as failure:
        # Whatever ends the service that was not its being told to stop is said once, as every service says it.
        said = str(failure) if isinstance(failure, Refused) else words_of(failure)
        sys.stderr.write(f"{service_texts.service_environment_boot_refusals_line(refusal=said)}\n")
        return 1
    finally:
        if exporting is not None:
            exporting.shutdown()
    return 0
