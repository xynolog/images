"""The Librarian: what takes each request of the bus that needs the graph, the index or a model, and answers it.

`protocol/contract/LIBRARIAN.md` states what it does, rule by rule. Held with
`async with`: it takes frames from the way in to the way out. It reads
through what it is handed and through nothing else: it knows no address, no
directory and no database. What it reads of the record and of the profiles of
the knowledge base's principals is asked of the Archivist, on the bus, by what
it is handed to read them by.

**One stream.** Every frame the transport delivers is taken as it is
delivered, whatever its channel, in the order of delivery (§ What it
answers). A signal, `weave:applied` or `smelt:settled`, is noted in its fold
at once, in that order, and never waits behind a request: a gather that is
waiting for one is in hand when it comes.

**The order it works in** (§ Order). A gather around an annotation takes its
turn in a lane of its resource's, and a gather around a resource in another
lane of its resource's (`xynolog_service.lanes`): gathers of one kind for one
resource are handled one at a time, in the order they arrived, and the lanes
work beside each other. Reference searches take their turn in one lane, so
one is made at a time. A text search, a request for what refers to a
resource and a summary are each handled as they arrive, beside whatever else
is in hand. The two limits requests are answered as they arrive too, by what
every service that holds a model answers them with
(`xynolog_inference.limits_report`), which listens for them itself.

**A request is answered once**, under its correlation id: on its result
channel, or on its failure channel where what handles it raises. A request
that fails ends nothing: the next is handled. A frame that is not its
channel's is logged, and answered as a failure where it states enough to be.

**Who is named.** The replies to a text search and to a reference search have
their persons named, each by what handles it (§ Names). The reply to what
refers to a resource names no person, and no one is named in it.

**Stopping** (§ Stopping). On the way out no frame is taken any more, what is
in hand is given up, and the two folds are closed, which lets go of every
wait. Nothing else it was handed is closed: each is whoever made it's to
close.
"""

import asyncio
from collections.abc import Awaitable, Callable, Coroutine
from datetime import datetime
from functools import partial
from types import TracebackType
from typing import Final, Self, final, override

from xynolog.bus import Bus, Heard, heard
from xynolog.channel import Channel, Operation
from xynolog.channels import SMELT_SETTLED, WEAVE_APPLIED
from xynolog.model import Response, WireModel
from xynolog.operations import (
    GATHER_LIMITS_REQUESTED,
    GATHER_REFERENCED_BY_REQUESTED,
    GATHER_REQUESTED,
    GATHER_RESOURCE_REQUESTED,
    GATHER_SUMMARY_REQUESTED,
    MATCH_LIMITS_REQUESTED,
    MATCH_RESOURCES_REQUESTED,
    MATCH_SEARCH_REQUESTED,
)
from xynolog.required import said
from xynolog.timing import ClientTiming
from xynolog.transport import Frame, FrameSink, Transport
from xynolog.types import (
    ContextualSummaryResponse,
    Delivered,
    Fault,
    FrameRefusal,
    GatherAnnotationComplete,
    GatherAnnotationRequest,
    GatherReferencedByRequest,
    GatherReferencedByResult,
    GatherResourceComplete,
    GatherResourceRequest,
    GatherSummaryRequest,
    MatchResourcesRequest,
    MatchResourcesResult,
    MatchSearchRequest,
    MatchSearchResult,
)
from xynolog_inference.interface import InferenceClient
from xynolog_inference.limits_report import answer_limits_requests
from xynolog_service.content import ContentReads
from xynolog_service.lanes import Lanes
from xynolog_vectors.embedding import EmbeddingProvider
from xynolog_vectors.store import VectorReader

from xynolog_librarian.annotation_gather import gather as gather_annotation
from xynolog_librarian.log import LOG
from xynolog_librarian.progress import SmeltProgress, WeaveProgress
from xynolog_librarian.reads import AnchoredText, Degraded, GraphReads, Profiles, Record
from xynolog_librarian.reference_search import search as search_references
from xynolog_librarian.referenced_by import answer as answer_referenced_by
from xynolog_librarian.resource_gather import gather as gather_resource
from xynolog_librarian.summary import summarize
from xynolog_librarian.text_search import answer as answer_text_search

__all__ = ["Librarian", "words_of"]

_SEARCHES: Final = "match:search-requested"
"""The one lane every reference search takes its turn in."""


def words_of(failure: BaseException) -> str:
    """A failure, in a line: what kind it is, and what it says."""
    return f"{type(failure).__name__}: {failure}"


def _fault_of(refused: FrameRefusal) -> str:
    """What every SDK says of the fault a refusal names."""
    return said(Fault(member=refused.member, reason=refused.reason))


@final
class _Delivered(FrameSink):
    """Where a Librarian's transport delivers every frame: to the Librarian, as each is delivered."""

    def __init__(self, librarian: "Librarian") -> None:
        self._librarian: Final = librarian

    @override
    def deliver(self, frame: Frame | FrameRefusal) -> None:
        if isinstance(frame, FrameRefusal):
            # A frame refused is nothing to act on.
            return
        self._librarian.delivered(frame)


@final
class Librarian:
    """A Librarian over what it is handed to read by, reaching the bus through `transport`.

    `record` and `profiles` read what the Archivist keeps; `graph` the six reads
    of the graph; `vectors` the index, connected, and `embedding` what makes
    a query's vector; `matcher` and `gatherer` the models of its two actors;
    `content` what reads a resource's bytes, and `anchored` what asks for its
    anchored text; `weave` and `smelt` the two folds, which it tells of each
    signal and closes on the way out; `degraded` what counts a gather that
    went without something; `now` the clock a reference search counts
    recency by; `settle_within` the settle bound, in seconds; and
    `semantic_floor` the least score a resource needs to be found by
    meaning.

    The transport's stream names the eight request channels, the two
    signals and the replies of what `record` and `profiles` ask before it is
    entered. `timing` is how long a request it makes on the bus waits.
    """

    def __init__(
        self,
        *,
        record: Record,
        profiles: Profiles,
        graph: GraphReads,
        vectors: VectorReader,
        embedding: EmbeddingProvider,
        matcher: InferenceClient,
        gatherer: InferenceClient,
        content: ContentReads,
        anchored: AnchoredText,
        weave: WeaveProgress,
        smelt: SmeltProgress,
        degraded: Degraded,
        now: Callable[[], datetime],
        settle_within: float,
        semantic_floor: float,
        transport: Transport,
        timing: ClientTiming,
    ) -> None:
        self._record: Final = record
        self._profiles: Final = profiles
        self._graph: Final = graph
        self._vectors: Final = vectors
        self._embedding: Final = embedding
        self._matcher: Final = matcher
        self._gatherer: Final = gatherer
        self._content: Final = content
        self._anchored: Final = anchored
        self._weave: Final = weave
        self._smelt: Final = smelt
        self._degraded: Final = degraded
        self._now: Final = now
        self._settle_within: Final = settle_within
        self._semantic_floor: Final = semantic_floor
        self._transport: Final = transport
        self._bus: Final = Bus(transport, timing)
        self._lanes: Final = Lanes()
        self._answering: Final[list[asyncio.Task[None]]] = []
        """What answers the two limits requests, each for as long as the Librarian is held."""
        self._doing: Final[set[asyncio.Task[None]]] = set()
        """What is handled beside everything else, each until it is answered."""
        self._stopping = False

    # ── From the way in to the way out ─────────────────────────────────

    async def __aenter__(self) -> Self:
        # Every frame the transport delivers from here on is handed over as it is delivered, whatever its channel:
        # one stream, in the order of delivery.
        self._transport.bridge_into(_Delivered(self))
        loop = asyncio.get_running_loop()
        # Each actor holds its model's key, so each answers for its model's limits.
        self._answering.append(loop.create_task(answer_limits_requests(self._bus, MATCH_LIMITS_REQUESTED, (self._matcher,))))
        self._answering.append(loop.create_task(answer_limits_requests(self._bus, GATHER_LIMITS_REQUESTED, (self._gatherer,))))
        # One turn, in which each of the two begins to listen: entered, a Librarian is taking every frame it answers.
        await asyncio.sleep(0)
        return self

    async def __aexit__(self, kind: type[BaseException] | None, error: BaseException | None, trace: TracebackType | None) -> None:
        self._stopping = True
        owned = [*self._answering, *self._doing]
        for task in owned:
            task.cancel()
        await asyncio.gather(*owned, return_exceptions=True)
        await self._lanes.aclose()
        await self._weave.aclose()
        await self._smelt.aclose()

    async def settled(self) -> None:
        """Wait until every request it was handed is answered, but for the limits requests.

        What a test waits on. Nothing of the service does: a Librarian that
        is taking frames is never done.
        """
        await asyncio.gather(*self._doing, return_exceptions=True)
        await self._lanes.settled()

    # ── Taking a frame ─────────────────────────────────────────────────

    def delivered(self, frame: Frame) -> None:
        """Take a frame the transport delivered: a signal is noted at once, and a request is handed to what answers it, in its order.

        A frame of any other channel is passed by: a transport that delivers
        what was emitted through it delivers a Librarian its own replies.
        """
        if self._stopping:
            return
        match frame.channel:
            case "weave:applied":
                applied = self._signalled(frame, WEAVE_APPLIED)
                if applied is not None:
                    self._weave.noted(applied.resource_id, applied.sequence_number)
            case "smelt:settled":
                decided = self._signalled(frame, SMELT_SETTLED)
                if decided is not None:
                    self._smelt.noted(decided.resource_id, decided.content_checksum, decided.outcome)
            case "gather:requested":
                self._take(
                    GATHER_REQUESTED, frame, self._gathered_around_annotation, lambda around: f"{frame.channel} {around.resource_id}"
                )
            case "gather:resource-requested":
                self._take(
                    GATHER_RESOURCE_REQUESTED, frame, self._gathered_around_resource, lambda whole: f"{frame.channel} {whole.resource_id}"
                )
            case "match:search-requested":
                self._take(MATCH_SEARCH_REQUESTED, frame, self._references_found, lambda _: _SEARCHES)
            case "match:resources-requested":
                self._take(MATCH_RESOURCES_REQUESTED, frame, self._text_found)
            case "gather:referenced-by-requested":
                self._take(GATHER_REFERENCED_BY_REQUESTED, frame, self._referring)
            case "gather:summary-requested":
                self._take(GATHER_SUMMARY_REQUESTED, frame, self._summarized)
            case _:
                # The two limits requests among them, whose answerer listens for them itself, and the replies to what
                # the record and the profiles are asked.
                return

    def _signalled[P: WireModel](self, frame: Frame, channel: Channel[P]) -> P | None:
        """A signal's payload as its channel types it. Nothing for one that is not its channel's, which is logged and passed by."""
        match heard(channel, frame):
            case Delivered(payload=payload):
                return payload
            case FrameRefusal() as refused:
                LOG.error("A signal that is not its channel's was passed by", extra={"channel": frame.channel, "fault": _fault_of(refused)})
                return None

    def _take[Q: WireModel, R: WireModel, F: WireModel](
        self, operation: Operation[Q, R, F], frame: Frame, handle: Callable[[Q], Awaitable[R]], lane: Callable[[Q], str] | None = None
    ) -> None:
        """Take a request of `operation`: it is answered in its lane, where `lane` names one, or else beside whatever else is in hand.

        One that is not its channel's is logged, and answered beside
        everything else: as failed, where it has a correlation id and states
        what its failure names.
        """
        asked = heard(operation.request, frame)
        answer = partial(self._answer, operation, asked, handle)
        match asked:
            case FrameRefusal():
                LOG.error(
                    "A request that is not its channel's was not handled",
                    extra={"channel": frame.channel, "correlationId": frame.correlation_id, "fault": _fault_of(asked)},
                )
                self._beside(answer())
            case Delivered(payload=request) if lane is not None:
                self._lanes.put(lane(request), answer)
            case Delivered():
                self._beside(answer())

    def _beside(self, work: Coroutine[None, None, None]) -> None:
        """Begin a piece of work beside whatever else is in hand. The Librarian keeps it until it is done, and gives it up when it stops."""
        task = asyncio.get_running_loop().create_task(work)
        self._doing.add(task)
        task.add_done_callback(self._doing.discard)

    # ── Answering ──────────────────────────────────────────────────────

    async def _answer[Q: WireModel, R: WireModel, F: WireModel](
        self, operation: Operation[Q, R, F], asked: Heard[Q], handle: Callable[[Q], Awaitable[R]]
    ) -> None:
        """Answer one request as `Bus.answer` answers one: on its result channel with what `handle` answers, or on its failure channel.

        What handling it raised is logged, and is that request's answer and
        no other's. An answer that cannot be sent is logged, and ends
        nothing: whoever asked is left to the end of its own wait, and the
        lane it was answered in goes on to its next.
        """

        async def handled(request: Delivered[Q]) -> R:
            try:
                return await handle(request.payload)
            except Exception as raised:
                LOG.error(
                    "A request failed, and is answered on its failure channel",
                    extra={"channel": operation.request.name, "correlationId": request.correlation_id, "error": words_of(raised)},
                )
                raise

        try:
            await self._bus.answer(operation, asked, handled)
        except Exception as unsent:
            LOG.error(
                "A reply could not be sent",
                extra={"channel": operation.request.name, "correlationId": asked.correlation_id, "error": words_of(unsent)},
            )

    async def _gathered_around_annotation(self, request: GatherAnnotationRequest) -> GatherAnnotationComplete:
        """What answers a `gather:requested`: the context gathered around an annotation, with the annotation it was asked for."""
        context = await gather_annotation(
            request,
            record=self._record,
            content=self._content,
            anchored=self._anchored,
            graph=self._graph,
            vectors=self._vectors,
            weave=self._weave,
            embedding=self._embedding,
            inference=self._gatherer,
            degraded=self._degraded,
        )
        return GatherAnnotationComplete(annotation_id=request.annotation_id, response=context)

    async def _gathered_around_resource(self, request: GatherResourceRequest) -> GatherResourceComplete:
        """What answers a `gather:resource-requested`: the context gathered around a resource, with the resource it was asked for."""
        context = await gather_resource(
            request,
            record=self._record,
            content=self._content,
            anchored=self._anchored,
            graph=self._graph,
            vectors=self._vectors,
            weave=self._weave,
            smelt=self._smelt,
            inference=self._gatherer,
            degraded=self._degraded,
            settle_within=self._settle_within,
        )
        return GatherResourceComplete(resource_id=request.resource_id, response=context)

    async def _references_found(self, request: MatchSearchRequest) -> MatchSearchResult:
        """What answers a `match:search-requested`: the candidates of a reference, by score."""
        return await search_references(
            request,
            graph=self._graph,
            record=self._record,
            vectors=self._vectors,
            embedding=self._embedding,
            inference=self._matcher,
            profiles=self._profiles,
            now=self._now,
        )

    async def _text_found(self, request: MatchResourcesRequest) -> MatchResourcesResult:
        """What answers a `match:resources-requested`: the page a text finds, its persons named."""
        return await answer_text_search(
            request,
            graph=self._graph,
            record=self._record,
            vectors=self._vectors,
            embedding=self._embedding,
            semantic_floor=self._semantic_floor,
            content=self._content,
            profiles=self._profiles,
        )

    async def _referring(self, request: GatherReferencedByRequest) -> GatherReferencedByResult:
        """What answers a `gather:referenced-by-requested`: what refers to a resource."""
        return await answer_referenced_by(request, graph=self._graph, record=self._record)

    async def _summarized(self, request: GatherSummaryRequest) -> Response[ContextualSummaryResponse]:
        """What answers a `gather:summary-requested`: what the Gatherer's model says of a passage where it stands."""
        summary = await summarize(request, record=self._record, content=self._content, anchored=self._anchored, inference=self._gatherer)
        return Response[ContextualSummaryResponse](response=summary)
