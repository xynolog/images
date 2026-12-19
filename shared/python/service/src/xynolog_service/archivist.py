"""A resource's bytes, read from the Archivist's own surface as the service's own account (`GET /resources/{id}/content`).

The Archivist serves the bytes of a resource's stored representation as they
are stored, under the content type they are stored with
(`protocol/specs/src/archivist/openapi.json`). Nothing between changes them, so the
checksum a service takes of what it reads is the one the record states.

Whatever keeps the bytes from being read is a `ContentUnread`, which says
what it was: the account could not sign in, the Archivist did not answer or
answered with a failure, or it has no such bytes. A 404 says which half of
the lookup failed, the resource or its bytes, and that is said too. A failure
to sign in names the service by its one word, which it hands in.

The token is the service account's own, kept and renewed by the SDK
(`xynolog.http.ServiceToken`), which is handed in. No request follows a
proxy of the environment: the address the document names is the address
asked.
"""

from types import TracebackType
from typing import Final, Protocol, Self, final, override

import httpx
from xynolog.errors import XynologError
from xynolog.http.archivist_http import CONNECT_SECONDS, READ_SECONDS
from xynolog.identifiers import ResourceId
from xynolog.model import json_value
from xynolog.types import RepresentationNotFound

from xynolog_service.content import Content, ContentReads, ContentUnread

__all__ = ["ARCHIVIST_TIMEOUT", "Archivist", "Authorizes"]

ARCHIVIST_TIMEOUT: Final = httpx.Timeout(READ_SECONDS, connect=CONNECT_SECONDS)
"""How long the Archivist is waited for: its document's `x-xynolog-limits` (`protocol/specs/src/archivist/openapi.json`).

`connectSeconds` to take a connection, and `readSeconds` for each part of an
answer to come. No bound is put on a whole answer: a large document takes as
long as it takes, as long as it keeps coming.
"""

_NOT_FOUND: Final = 404
_OK: Final = 200


def _missing(answer: bytes) -> str:
    """Which half of the lookup an Archivist's 404 says failed."""
    try:
        code = RepresentationNotFound.model_validate(json_value(answer)).code
    except ValueError:
        return "the Archivist answered 404, and did not say whether the resource or its bytes are missing"
    return "the record holds no such resource" if code == "resource" else "the record holds the resource and not its bytes"


class Authorizes(Protocol):
    """What says who asks: the SDK's `ServiceToken` is one."""

    async def authorization(self) -> str:
        """The `Authorization` header's value. Raises `XynologError` where the account could not sign in."""
        ...


@final
class Archivist(ContentReads):
    """The Archivist at `host` and `port`, asked as the service account `account` is, for the service whose word is `service`.

    Held with `async with`: its connections are closed on the way out.
    """

    def __init__(self, service: str, *, host: str, port: int, account: Authorizes) -> None:
        self._service: Final = service
        self._origin: Final = f"http://{host}:{port}"
        self._account: Final = account
        self._client: httpx.AsyncClient | None = None

    async def __aenter__(self) -> Self:
        self._client = httpx.AsyncClient(base_url=self._origin, timeout=ARCHIVIST_TIMEOUT, trust_env=False)
        return self

    async def __aexit__(self, kind: type[BaseException] | None, error: BaseException | None, trace: TracebackType | None) -> None:
        client, self._client = self._client, None
        if client is not None:
            await client.aclose()

    @override
    async def read(self, resource_id: ResourceId) -> Content:
        if self._client is None:
            raise RuntimeError("the Archivist is not being read: hold it with `async with`")
        what = f"the bytes of {resource_id}"
        try:
            authorization = await self._account.authorization()
        except XynologError as failure:
            raise ContentUnread(f"{what} were not asked for: the {self._service} could not sign in ({failure})") from failure
        try:
            answer = await self._client.get(f"/resources/{resource_id}/content", headers={"Authorization": authorization})
        except httpx.HTTPError as failure:
            unanswered = f"{type(failure).__name__}: {failure}"
            raise ContentUnread(f"the Archivist did not answer for {what}: {unanswered}") from failure
        if answer.status_code == _NOT_FOUND:
            raise ContentUnread(f"the Archivist has no bytes for {resource_id}: {_missing(answer.content)}")
        if answer.status_code != _OK:
            raise ContentUnread(f"the Archivist answered {answer.status_code} for {what}")
        content_type = answer.headers.get("content-type")
        if content_type is None:
            raise ContentUnread(f"the Archivist stated no content type for {what}")
        return Content(answer.content, content_type)
