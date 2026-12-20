"""How many things a list of a reply or a request holds at most, read from its schema.

Protocol bounds each such list in the list's own schema (`maxItems`), and a
gateway refuses a message over a bound. So a bound is read here from the
SDK's table of the schemas, and no module writes one out.
"""

from xynolog.required import bounds_of

__all__ = ["most_items"]


def most_items(declared: object, member: str) -> int:
    """The most items `member` of a `declared` may have: the bound its schema states.

    `member` is the way to it, its names joined by dots. Raises `TypeError`
    where the schema states no bound.
    """
    bound = bounds_of(declared, member).max_items
    if bound is None:
        raise TypeError(f"{declared!r} states no bound on how many items {member} has")
    return bound
