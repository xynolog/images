"""The statuses a job's failure is retried for, held to the `job` rows of `protocol/specs/src/retry/cases.json`.

The SDK keeps every rule the table states, `job` among them, and this worker
classes a failure it was given a status for by that one (`xynolog_worker.failure_class`).
"""

from typing import Final

import pytest
from pydantic import BaseModel
from spec import SPEC
from xynolog.retry import JOB, RETRY_RULES, RetryFacts


class Row(BaseModel, frozen=True, extra="forbid", strict=True):
    why: str
    rule: str
    status: int | None = None
    method: str | None = None
    keyed: bool = False
    code: str | None = None
    retries: bool


class Table(BaseModel, frozen=True):
    rules: list[Row]


TABLE: Final = Table.model_validate_json((SPEC / "retry/cases.json").read_bytes())
ROWS: Final = [row for row in TABLE.rules if row.rule == JOB.name]


def test_the_runner_found_the_rule_s_rows() -> None:
    assert len(ROWS) >= 7
    assert {row.retries for row in ROWS} == {True, False}


def test_every_rule_of_the_table_is_kept_by_the_sdk_the_job_rule_among_them() -> None:
    # A rule the table gains fails here until the SDK keeps it.
    assert {row.rule for row in TABLE.rules} == set(RETRY_RULES)
    assert RETRY_RULES[JOB.name] is JOB


@pytest.mark.parametrize("row", ROWS, ids=lambda row: row.why)
def test_the_job_rule_answers_as_the_table_does(row: Row) -> None:
    assert JOB.retryable(RetryFacts(status=row.status, method=row.method)) is row.retries, row.why


def test_a_failure_that_states_no_status_is_not_one_the_rule_retries() -> None:
    assert JOB.retryable(RetryFacts()) is False
