"""Focused tests for the typed exclusion ledger."""

from __future__ import annotations

import unittest

from homework_model import (
    CompanionMetadata,
    DatasetExample,
    EvaluationContext,
    Label,
    ModelEvaluator,
    Split,
    empty_exclusion_counts,
    validate_evaluation_inputs,
)


class ExclusionLedgerTests(unittest.TestCase):
    def test_empty_ledger_covers_required_reasons(self) -> None:
        counts = empty_exclusion_counts()
        for reason in (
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
        ):
            self.assertEqual(counts[reason], 0, reason)

    def test_input_validation_classifies_content_and_metadata_failures(self) -> None:
        examples = [
            DatasetExample("ok", "l1", "r1", Label.UNRELATED_NEGATIVE, Split.TEST, "g1"),
            DatasetExample("badutf8", "l2", "r2", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
            DatasetExample("badmeta", "l3", "r3", Label.COPYING_POSITIVE, Split.TEST, "g3"),
            DatasetExample("ok", "l4", "r4", Label.UNRELATED_NEGATIVE, Split.TEST, "g4"),
        ]
        metadata = {
            "ok": CompanionMetadata(None, False, "adj-ok", "comp-ok"),
            "badutf8": CompanionMetadata(None, False, "adj-u", "comp-u"),
            "badmeta": CompanionMetadata("not-a-class", False, "adj-b", "comp-b"),  # type: ignore[arg-type]
        }
        contents = {"l1": b"ok", "r1": b"ok", "l2": b"\xff", "r2": b"ok", "l3": b"x", "r3": b"y"}
        result = validate_evaluation_inputs(
            examples,
            expected_split="test",
            companion_metadata=metadata,
            content_resolver=contents.__getitem__,
        )
        self.assertEqual(result["valid_example_ids"], ("ok",))
        self.assertEqual(result["exclusion_counts"]["invalid_utf8"], 1)
        self.assertEqual(result["exclusion_counts"]["conflicting_companion_metadata"], 1)
        self.assertEqual(result["exclusion_counts"]["duplicate_example_id"], 1)

    def test_evaluator_merges_input_exclusions(self) -> None:
        example = DatasetExample("p1", "l1", "r1", Label.COPYING_POSITIVE, Split.TEST, "g1")
        metadata = {"p1": CompanionMetadata(None, False, "adj-p1", "comp-p1")}
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores={"p1": 0.5}, input_exclusions={"missing_content": 2})
        ).evaluate([example], metadata)
        self.assertEqual(report.exclusions["missing_content"], 2)
        self.assertEqual(report.exclusions["not_evaluated"], 0)


if __name__ == "__main__":
    unittest.main()
