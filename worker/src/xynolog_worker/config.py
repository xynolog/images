"""What of the worker's configuration is the Worker's own: the service's name, that it serves a knowledge base once, each engine's key.

The document is the protocol's `WorkerConfig`. It is found, read and refused
as every Python service's is (`xynolog_service.config`), and so is the key the
service signs in with. A secret is never in the document. The document names
the variable that holds an engine's key, and the environment is read for it
here. `protocol/contract/WORKER-SERVICE.md` § Configuration states each refusal.
"""

from collections.abc import Mapping
from typing import Final

from xynolog import service_texts
from xynolog.types import WorkerConfig
from xynolog_service.config import Refused, set_in

SERVICE: Final = "worker"
"""What the service is called among a knowledge base's services, as its image and its container are named."""


def served_once(config: WorkerConfig) -> None:
    """Refuse a document in which two knowledge bases name one domain: the service is one agent at a knowledge base.

    The refusal names the later entry and the earlier by their places, and no
    domain.
    """
    first_named_at: dict[str, int] = {}
    for at, knowledge_base in enumerate(config.knowledge_bases):
        earlier = first_named_at.setdefault(knowledge_base.domain, at)
        if earlier != at:
            raise Refused(service_texts.worker_messages_boot_domain_twice(later=str(at), earlier=str(earlier)))


def api_key_of(config: WorkerConfig, knowledge_base: int, index: int, environment: Mapping[str, str]) -> str | None:
    """The key of the engine at `index` of the knowledge base at `knowledge_base`, read from the variable the document names for it.

    An engine whose provider takes no key names no variable and has none. The
    refusal says which member named the variable and never what it named.
    """
    name = config.knowledge_bases[knowledge_base].engines[index].api_key_env
    if name is None:
        return None
    key = set_in(environment, name)
    if key is None:
        raise Refused(service_texts.worker_messages_boot_api_key_unset(knowledge_base=str(knowledge_base), engine=str(index)))
    return key
