"""The metric and resource rows of Protocol's telemetry table, as the SDK reads it, for the tests that hold what a process exports."""

from xynolog.service_tables import SERVICE_TELEMETRY_TELEMETRY
from xynolog.types import ServiceTelemetryTelemetryMetricsItem


def metrics_named(prefix: str) -> dict[str, ServiceTelemetryTelemetryMetricsItem]:
    """The metrics of the table whose names begin `prefix`, by name."""
    return {row.name: row for row in SERVICE_TELEMETRY_TELEMETRY.metrics if row.name.startswith(prefix)}


def resource_keys(service: str) -> list[str]:
    """The keys of the resource a service's telemetry is exported under, as the table lists them for it, sorted."""
    return sorted(row.key for row in SERVICE_TELEMETRY_TELEMETRY.resource if service in row.services)
