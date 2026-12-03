"""What the Librarian counts, held to Protocol's telemetry table as the SDK reads it."""

from typing import get_args

from xynolog.service_tables import SERVICE_TELEMETRY_TELEMETRY

from xynolog_librarian.reads import Projection


def test_what_a_gather_goes_without_is_each_value_the_table_gives_the_degraded_counter_s_projection() -> None:
    # `Projection` is a Literal the SDK generates no type for: a value the table gains, or loses, fails here.
    rows = [row for row in SERVICE_TELEMETRY_TELEMETRY.metrics if row.name == "xynolog.gather.degraded"]
    assert len(rows) == 1, "the telemetry table has no one row for xynolog.gather.degraded"
    (row,) = rows
    assert row.services == ["librarian"]
    assert [attribute.key for attribute in row.attributes] == ["projection"]
    assert row.attributes[0].values == list(get_args(Projection.__value__))
