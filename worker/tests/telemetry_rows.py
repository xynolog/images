"""The rows of Protocol's telemetry table, as the SDK reads it, that list the worker, for the tests that hold
what the service records."""

from xynolog.service_tables import SERVICE_TELEMETRY_TELEMETRY
from xynolog.types import ServiceTelemetryTelemetryMetricsItem, ServiceTelemetryTelemetrySpansItem


def worker_spans(prefix: str) -> dict[str, ServiceTelemetryTelemetrySpansItem]:
    """The spans the worker exports whose names begin `prefix`, by name."""
    return {row.name: row for row in SERVICE_TELEMETRY_TELEMETRY.spans if "worker" in row.services and row.name.startswith(prefix)}


def worker_metrics(prefix: str) -> dict[str, ServiceTelemetryTelemetryMetricsItem]:
    """The metrics the worker exports whose names begin `prefix`, by name."""
    return {row.name: row for row in SERVICE_TELEMETRY_TELEMETRY.metrics if "worker" in row.services and row.name.startswith(prefix)}


def carried(value: object) -> str | bool:
    """An attribute's value, which the telemetry schema allows only as a string or a boolean."""
    assert isinstance(value, str | bool), f"{value!r} is neither a string nor a boolean"
    return value
