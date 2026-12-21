"""Focused tests for typed input validation exclusion counts (REQ-041, REQ-042)."""

from __future__ import annotations

import hashlib
import unittest

from homework_model import (
    EXCLUSION_REASONS,
    CompanionMetadata,
    DatasetExample,
    EvaluationConfig,
    EvaluationContext,
    EvaluationError,
    HardNegativeClass,
    Label,
    ModelEvaluator,
    Split,
    empty_exclusion_counts,
    validate_evaluation_inputs,
)


def _example(example_id: str, *, left="l1", right="r1", label=Label.COPYING_POSITIVE, split=Split.TEST, group="g1"):
    return DatasetExample(example_id, left, right, label, split, group)


def _metadata(example_id: str, *, hard=None, synthetic=False):
    return CompanionMetadata(hard, synthetic, f"adj-{example_id}")


class ExclusionLedgerTests(unittest.TestCase):
    def test_all_reasons_are_present_and_unknown_context_counts_are_added(self) -> None:
        counts = empty_exclusion_counts()
        self.assertEqual(set(counts), set(EXCLUSION_REASONS))
        self.assertTrue(all(value == 0 for value in counts.values()))

    def test_valid_inputs_produce_no_exclusions(self) -> None:
        examples = [_example("e1"), _example("e2", left="l2", right="r2", label=Label.UNRELATED_NEGATIVE, group="g2")]
        metadata = {"e1": _metadata("e1"), "e2": _metadata("e2")}
        result = validate_evaluation_inputs(
            examples,
            expected_split="test",
            companion_metadata=metadata,
            strata={"e1": {"modality": "text"}, "e2": {"modality": "code"}},
            content_resolver=lambda _sid: b"hello",
            content_sha256={"l1": hashlib.sha256(b"hello").hexdigest(), "r1": hashlib.sha256(b"hello").hexdigest()},
        )
        self.assertEqual(result["valid_example_ids"], ("e1", "e2"))
        self.assertTrue(all(value == 0 for value in result["exclusion_counts"].values()))

    def test_duplicate_split_missing_conflicting_and_invalid_metadata_are_counted(self) -> None:
        examples = [
            _example("dup"),
            _example("dup"),
            _example("wrong-split", split=Split.CALIBRATION),
            _example("missing-meta"),
            _example("conflict"),
            _example("invalid-meta"),
        ]
        metadata = {
            "dup": _metadata("dup"),
            "missing-meta": None,
            "conflict": _metadata("conflict", hard=HardNegativeClass.GENERATED_CODE),
            "invalid-meta": "not-metadata",
        }
        # None entries count as missing companion metadata.
        result = validate_evaluation_inputs(
            examples, expected_split="test", companion_metadata={k: v for k, v in metadata.items() if v is not None}
        )
        counts = result["exclusion_counts"]
        self.assertEqual(counts["duplicate_example_id"], 1)
        self.assertEqual(counts["split_lock_violation"], 1)
        self.assertEqual(counts["missing_companion_metadata"], 1)
        self.assertEqual(counts["conflicting_companion_metadata"], 1)
        self.assertEqual(counts["missing_companion_metadata"], 1)
        self.assertEqual(counts["invalid_companion_metadata"], 1)
        self.assertEqual(result["valid_example_ids"], ("dup",))

    def test_invalid_strata_and_content_failure_reasons_are_counted(self) -> None:
        examples = [
            _example("bad-strata", left="bs-l", right="bs-r"),
            _example("missing", left="m-l", right="m-r"),
            _example("unreadable", left="u-l", right="u-r"),
            _example("utf8", left="t-l", right="t-r"),
            _example("hash", left="h-l", right="h-r"),
            _example("crash", left="c-l", right="c-r"),
        ]

        def resolver(sid: str) -> bytes:
            if sid.startswith("m-"):
                raise FileNotFoundError("missing")
            if sid.startswith("u-"):
                raise PermissionError("no read")
            if sid.startswith("c-"):
                raise RuntimeError("boom")
            if sid.startswith("t-"):
                return b"\xff\xfe"
            return b"valid"

        result = validate_evaluation_inputs(
            examples,
            strata={"bad-strata": {"modality": 3}},  # type: ignore[dict-item]
            content_resolver=resolver,
            content_sha256={"h-l": "0" * 64, "h-r": hashlib.sha256(b"valid").hexdigest()},
        )
        counts = result["exclusion_counts"]
        self.assertEqual(counts["invalid_strata"], 1)
        self.assertEqual(counts["missing_content"], 1)
        self.assertEqual(counts["unreadable_content"], 1)
        self.assertEqual(counts["invalid_utf8"], 1)
        self.assertEqual(counts["content_hash_mismatch"], 1)
        self.assertEqual(counts["resolver_failure"], 1)
        self.assertEqual(result["valid_example_ids"], ())

    def test_evaluator_merges_context_input_exclusions(self) -> None:
        examples = [_example("e1")]
        metadata = {"e1": _metadata("e1")}
        context = EvaluationContext(
            raw_scores={"e1": 0.5},
            input_exclusions={"missing_content": 2, "resolver_failure": 1},
        )
        report = ModelEvaluator(context=context, config=EvaluationConfig(bootstrap_resamples=0)).evaluate(
            examples, metadata
        )
        self.assertEqual(report.exclusions["missing_content"], 2)
        self.assertEqual(report.exclusions["resolver_failure"], 1)
        self.assertEqual(report.exclusions["uncertain"], 0)
        for reason in EXCLUSION_REASONS:
            self.assertIn(reason, report.exclusions)

    def test_evaluator_rejects_invalid_input_exclusion_counts(self) -> None:
        context = EvaluationContext(raw_scores={"e1": 0.5}, input_exclusions={"missing_content": -1})
        with self.assertRaises(EvaluationError) as error:
            ModelEvaluator(context=context, config=EvaluationConfig(bootstrap_resamples=0)).evaluate(
                [_example("e1")], {"e1": _metadata("e1")}
            )
        self.assertEqual(error.exception.code, "invalid_exclusions")


if __name__ == "__main__":
    unittest.main()
