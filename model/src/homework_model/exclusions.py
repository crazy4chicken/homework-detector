"""Typed input-validation exclusion ledger helpers (REQ-041, REQ-042)."""

from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
from typing import Any

from ._canonical import sha256_hex
from .dataset import CompanionMetadata, DatasetExample, Label

__all__ = [
    "EXCLUSION_REASONS",
    "empty_exclusion_counts",
    "validate_evaluation_inputs",
]

EXCLUSION_REASONS: tuple[str, ...] = (
    "uncertain",
    "synthetic",
    "missing_content",
    "unreadable_content",
    "invalid_utf8",
    "content_hash_mismatch",
    "resolver_failure",
    "missing_companion_metadata",
    "conflicting_companion_metadata",
    "invalid_companion_metadata",
    "duplicate_example_id",
    "invalid_strata",
    "split_lock_violation",
    "not_evaluated",
)


def empty_exclusion_counts() -> dict[str, int]:
    return {reason: 0 for reason in EXCLUSION_REASONS}


def _valid_strata_assignment(value: Any) -> bool:
    if not isinstance(value, Mapping):
        return False
    for name, item in value.items():
        if not isinstance(name, str) or not name or not isinstance(item, str) or not item:
            return False
    return True


def validate_evaluation_inputs(
    examples: Sequence[DatasetExample],
    *,
    expected_split: str | None = None,
    companion_metadata: Mapping[str, CompanionMetadata] | None = None,
    strata: Mapping[str, Mapping[str, str]] | None = None,
    content_resolver: Callable[[str], bytes] | None = None,
    content_sha256: Mapping[str, str] | None = None,
) -> dict[str, Any]:
    """Classify invalid evaluation inputs into a typed exclusion ledger.

    The helper is deterministic, never drops silently, and never emits content:
    it returns valid example IDs plus exclusion counts by stable reason code.
    Resolver failures are classified as missing/unreadable/resolver_failure,
    non-UTF-8 content and hash mismatches as their own typed reasons.
    """
    counts = empty_exclusion_counts()
    valid_ids: list[str] = []
    seen_ids: set[str] = set()
    checked_submissions: set[str] = set()
    for example in examples:
        if example.example_id in seen_ids:
            counts["duplicate_example_id"] += 1
            continue
        seen_ids.add(example.example_id)
        if expected_split is not None and example.split.value != expected_split:
            counts["split_lock_violation"] += 1
            continue
        if strata is not None and example.example_id in strata and not _valid_strata_assignment(
            strata[example.example_id]
        ):
            counts["invalid_strata"] += 1
            continue
        if companion_metadata is not None:
            entry = companion_metadata.get(example.example_id)
            if entry is None:
                counts["missing_companion_metadata"] += 1
                continue
            if not isinstance(entry, CompanionMetadata):
                counts["invalid_companion_metadata"] += 1
                continue
            if entry.hard_negative_class is not None and example.label in (
                Label.COPYING_POSITIVE,
                Label.UNCERTAIN,
            ):
                counts["conflicting_companion_metadata"] += 1
                continue
        reason: str | None = None
        if content_resolver is not None:
            for submission_id in (example.left_id, example.right_id):
                if submission_id in checked_submissions:
                    continue
                checked_submissions.add(submission_id)
                try:
                    raw = content_resolver(submission_id)
                except FileNotFoundError:
                    reason = "missing_content"
                    break
                except PermissionError:
                    reason = "unreadable_content"
                    break
                except OSError:
                    reason = "unreadable_content"
                    break
                except Exception:  # resolver-specific failures are redacted to a stable code
                    reason = "resolver_failure"
                    break
                if not isinstance(raw, (bytes, bytearray)):
                    reason = "resolver_failure"
                    break
                if content_sha256 is not None:
                    expected = content_sha256.get(submission_id)
                    if expected is not None and sha256_hex(bytes(raw)) != expected:
                        reason = "content_hash_mismatch"
                        break
                try:
                    bytes(raw).decode("utf-8")
                except UnicodeDecodeError:
                    reason = "invalid_utf8"
                    break
        if reason is not None:
            counts[reason] += 1
            continue
        valid_ids.append(example.example_id)
    return {
        "valid_example_ids": tuple(valid_ids),
        "exclusion_counts": counts,
    }
