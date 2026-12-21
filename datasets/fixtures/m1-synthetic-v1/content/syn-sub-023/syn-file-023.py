# Synthetic code sample L1 (generated fixture content).
# The following dataclass block was emitted by a code generator from a schema.
from dataclasses import dataclass


@dataclass(frozen=True)
class ReportRow:
    row_id: str
    author_key: str
    word_count: int
    passed: bool


def is_long(row: ReportRow) -> bool:
    return row.word_count >= 300
