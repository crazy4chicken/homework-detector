"""Focused calibration lifecycle tests (REQ-033, REQ-034)."""

from __future__ import annotations

import math
import unittest

from homework_model import (
    CalibrationError,
    Calibrator,
    DatasetExample,
    Label,
    SplitLeakageError,
    fit_calibrator,
)


def calibration_examples() -> tuple[list[DatasetExample], dict[str, dict[str, str]]]:
    rows = [
        ("p1", "g1", "copying_positive", 0.90, "code"),
        ("n1", "g1", "unrelated_negative", 0.10, "code"),
        ("p2", "g2", "copying_positive", 0.80, "code"),
        ("n2", "g2", "unrelated_negative", 0.20, "code"),
        ("p3", "g3", "copying_positive", 0.70, "code"),
        ("n3", "g3", "shared_source_negative", 0.15, "code"),
        ("p4", "g4", "copying_positive", 0.60, "text"),
        ("n4", "g4", "unrelated_negative", 0.30, "text"),
    ]
    examples = [
        DatasetExample(
            example_id=example_id,
            left_id=f"{example_id}-left",
            right_id=f"{example_id}-right",
            label=Label(label),
            split="calibration",  # type: ignore[arg-type]
            source_group_id=group,
        )
        for example_id, group, label, _, _ in rows
    ]
    strata = {
        example_id: {"modality": modality, "language": "en"}
        for example_id, _, _, _, modality in rows
    }
    return examples, strata


SCORES = {"p1": 0.90, "n1": 0.10, "p2": 0.80, "n2": 0.20, "p3": 0.70, "n3": 0.15, "p4": 0.60, "n4": 0.30}


class CalibrationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples, self.strata = calibration_examples()
        self.calibrator, self.report = fit_calibrator(
            self.examples,
            SCORES,
            strata=self.strata,
            min_stratum_support=4,
        )

    def test_report_records_support_applicability_and_quality(self) -> None:
        report = self.report
        self.assertEqual(report.n_fit_examples, 8)
        self.assertEqual(report.n_positive, 4)
        self.assertEqual(report.n_negative, 4)
        self.assertAlmostEqual(report.base_rate, 0.5)
        self.assertEqual(report.strata_support["global"], 8)
        self.assertEqual(report.strata_support["modality=code"], 6)
        self.assertEqual(report.strata_support["modality=text"], 2)
        self.assertIn("global", report.applicability_domain)
        self.assertIn("modality=code", report.applicability_domain)
        self.assertEqual(report.quality.status, "ok")
        self.assertIsNotNone(report.quality.brier)
        self.assertIsNotNone(report.quality.log_loss)
        self.assertIsNotNone(report.quality.ece)
        self.assertIsNotNone(report.quality.interval_coverage)
        self.assertEqual(len(report.quality.reliability_bins), 10)
        self.assertEqual(sum(item.count for item in report.quality.reliability_bins), report.quality.n_held_out)
        self.assertTrue(0.0 <= report.quality.interval_coverage <= 1.0)
        self.assertEqual(report.artifact_sha256, self.calibrator.artifact_sha256)

    def test_fit_is_deterministic(self) -> None:
        other, _ = fit_calibrator(
            list(reversed(self.examples)),
            SCORES,
            strata=self.strata,
            min_stratum_support=4,
        )
        self.assertEqual(other.artifact_sha256, self.calibrator.artifact_sha256)
        self.assertEqual(other.artifact.to_dict(), self.calibrator.artifact.to_dict())

    def test_calibrated_outcome_has_probability_interval_and_support(self) -> None:
        outcome = self.calibrator.calibrate(0.85, stratum={"modality": "code"})
        self.assertEqual(outcome.status, "calibrated")
        self.assertEqual(outcome.applicability, "in_domain")
        self.assertEqual(outcome.stratum_key, "modality=code")
        self.assertEqual(outcome.support, 6)
        self.assertIsNotNone(outcome.probability)
        self.assertTrue(0.0 <= outcome.probability <= 1.0)
        self.assertIsNotNone(outcome.interval)
        low, high = outcome.interval
        self.assertTrue(0.0 <= low <= outcome.probability <= high <= 1.0)
        self.assertEqual(outcome.target, "copying_positive")
        self.assertTrue(math.isfinite(outcome.probability))

    def test_fully_explained_pairs_receive_no_probability_or_band(self) -> None:
        outcome = self.calibrator.calibrate(0.95, stratum={"modality": "code"}, fully_explained=True)
        self.assertEqual(outcome.status, "fully_explained")
        self.assertIsNone(outcome.probability)
        self.assertIsNone(outcome.interval)
        self.assertEqual(outcome.applicability, "fully_explained")
        self.assertFalse(hasattr(outcome, "band"))

    def test_out_of_domain_score_and_stratum_are_uncalibrated(self) -> None:
        high = self.calibrator.calibrate(10.0)
        self.assertEqual(high.status, "uncalibrated")
        self.assertEqual(high.applicability, "out_of_domain")
        self.assertIsNone(high.probability)
        unsupported = self.calibrator.calibrate(0.5, stratum={"language": "fr"})
        self.assertEqual(unsupported.status, "uncalibrated")
        self.assertEqual(unsupported.applicability, "out_of_domain")
        self.assertIsNone(unsupported.probability)

    def test_small_or_single_class_stratum_falls_back_to_global(self) -> None:
        outcome = self.calibrator.calibrate(0.5, stratum={"modality": "text"})
        self.assertEqual(outcome.status, "calibrated")
        self.assertIsNone(outcome.stratum_key)
        self.assertEqual(outcome.support, 8)

    def test_calibration_rejects_train_and_test_splits(self) -> None:
        for split in ("train", "test"):
            with self.subTest(split=split):
                held_out = DatasetExample(
                    example_id="x",
                    left_id="l",
                    right_id="r",
                    label=Label.COPYING_POSITIVE,
                    split=split,  # type: ignore[arg-type]
                    source_group_id="g",
                )
                with self.assertRaises(SplitLeakageError) as context:
                    fit_calibrator([held_out], {"x": 0.5})
                self.assertEqual(context.exception.code, "calibration_requires_calibration_split")

    def test_single_class_calibration_is_rejected(self) -> None:
        only_positives = [example for example in self.examples if example.label == Label.COPYING_POSITIVE]
        with self.assertRaises(CalibrationError) as context:
            fit_calibrator(only_positives, SCORES)
        self.assertEqual(context.exception.code, "single_class_calibration_set")

    def test_saved_artifact_roundtrips_with_hash_verification(self) -> None:
        import json
        import tempfile
        from pathlib import Path

        from homework_model._canonical import canonical_json

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "calibration.json"
            path.write_bytes(canonical_json(self.calibrator.artifact.to_dict()))
            loaded = Calibrator.load(path, expected_sha256=self.calibrator.artifact_sha256)
            self.assertEqual(loaded.artifact_sha256, self.calibrator.artifact_sha256)
            outcome = loaded.calibrate(0.85, stratum={"modality": "code"})
            self.assertEqual(outcome.status, "calibrated")


if __name__ == "__main__":
    unittest.main()
