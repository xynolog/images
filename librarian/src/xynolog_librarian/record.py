"""What a Librarian reads of the record, and the profiles of the knowledge base's principals: each asked of the Archivist, over the bus.

The Archivist keeps both, and a Librarian only reads them
(`protocol/contract/LIBRARIAN.md` § What it answers, § Names). Each read is
bounded by its question: a resource's descriptor and the sequence number of
its last event (`browse:resource-requested`), one annotation on a resource
(`browse:annotation-requested`), and the profiles of the principals a
reply names (`browse:profiles-requested`). It opens no file of the record. A
resource's bytes are another read, and no part of this
(`xynolog_service.content`).
"""

from collections.abc import Mapping, Sequence
from typing import Final, final, override

from xynolog.bus import Bus
from xynolog.errors import BusRequestError, TransportError
from xynolog.identifiers import AnnotationId, ResourceId, UserId
from xynolog.operations import BROWSE_ANNOTATION_REQUESTED, BROWSE_PROFILES_REQUESTED, BROWSE_RESOURCE_REQUESTED
from xynolog.types import Annotation, BrowseAnnotationRequest, BrowseProfilesRequest, BrowseResourceRequest, Profile

from xynolog_librarian.bounds import most_items
from xynolog_librarian.reads import Described, Profiles, ProfilesUnread, Record

__all__ = ["READ", "BusProfiles", "BusRecord"]

READ: Final = (BROWSE_RESOURCE_REQUESTED, BROWSE_ANNOTATION_REQUESTED, BROWSE_PROFILES_REQUESTED)
"""The operations a Librarian awaits: its stream names their replies."""


_ASKED_AT_ONCE: Final = most_items(BrowseProfilesRequest, "dids")
"""How many principals one request may ask after."""


@final
class BusRecord(Record):
    """The record, as a Librarian reads it over `bus`."""

    def __init__(self, bus: Bus) -> None:
        self._bus: Final = bus

    @override
    async def described(self, resource_id: ResourceId) -> Described | None:
        """A resource as the Archivist describes it now. `None` where it holds no such resource; any other failure is raised."""
        try:
            answered = (await self._bus.request(BROWSE_RESOURCE_REQUESTED, BrowseResourceRequest(resource_id=resource_id))).response
        except BusRequestError as failure:
            if failure.code == "bus.not-found":
                return None
            raise
        return Described(resource=answered.resource, last_sequence=answered.last_sequence)

    @override
    async def annotation(self, resource_id: ResourceId, annotation_id: AnnotationId) -> Annotation | None:
        """An annotation on a resource, as the Archivist holds it now. `None` where it refuses the read.

        It is asked only of a resource the record holds, and the Archivist's
        one refusal then is that the annotation is not in it. Its refusals
        state no code, so each is `bus.rejected`. A timeout, a closed bus
        and an Archivist that is not there are no refusal, and are raised.
        """
        asked = BrowseAnnotationRequest(resource_id=resource_id, annotation_id=annotation_id)
        try:
            return (await self._bus.request(BROWSE_ANNOTATION_REQUESTED, asked)).response.annotation
        except BusRequestError as failure:
            if failure.code == "bus.rejected":
                return None
            raise


@final
class BusProfiles(Profiles):
    """The profiles of the knowledge base's principals, as a Librarian reads them over `bus`."""

    def __init__(self, bus: Bus) -> None:
        self._bus: Final = bus

    @override
    async def of(self, dids: Sequence[str]) -> Mapping[str, Profile]:
        """The profile of each of `dids` that has one, as the Archivist answers it now. Raises `ProfilesUnread` where the read fails.

        A text that is no DID has no profile, and is not asked after; each
        DID is asked after once. Where nothing is to be asked after, nothing
        is asked. More principals than one request may ask after are asked after
        in parts, in order.
        """
        asked = list(dict.fromkeys(did for did in (UserId.parse(text) for text in dids) if did is not None))
        profiles: dict[str, Profile] = {}
        for start in range(0, len(asked), _ASKED_AT_ONCE):
            part = asked[start : start + _ASKED_AT_ONCE]
            try:
                profiles.update((await self._bus.request(BROWSE_PROFILES_REQUESTED, BrowseProfilesRequest(dids=part))).response.profiles)
            except (BusRequestError, TransportError) as failure:
                raise ProfilesUnread(f"The profiles of {len(asked)} principals could not be read: {failure}") from failure
        return profiles
