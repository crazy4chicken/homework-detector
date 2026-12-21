# Synthetic code sample L2 (generated fixture content).
# The same dataclass block was produced by the same generator template.
from dataclasses import dataclass


@dataclass(frozen=True)
class ReportRow:
    row_id: str
    author_key: str
    word_count: int
    passed: bool


def failed_rows(rows: list[ReportRow]) -> list[ReportRow]:
    return [row for row in rows if not row.passed]
