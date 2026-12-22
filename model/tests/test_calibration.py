"""Calibration lifecycle tests for the amended fit/check and support rules (REQ-033)."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from homework_model import (
    CalibrationError,
    Calibrator,
    CalibrationReport,
    DatasetExample,
    Label,
    Split,
    SplitLeakageError,
    fit_calibrator,
    load_calibration_report,
)
from homework_model._canonical import canonical_json, sha256_hex


def large_calibration_data():
    """80 synthetic rows: 5 fit groups + 5 check groups, >=20 pos/neg/groups in both."""
    rows = []
    scores = {}
    parts = {}
    strata = {}
    components = {}
    for partition in ("fit", "check"):
        for group_idx in range(5):
            group = f"{partition}-g{group_idx}"
            for j in range(4):
                pos_id = f"{partition}-g{group_idx}-p{j}"
                neg_id = f"{partition}-g{group_idx}-n{j}"
                rows.append(
                    DatasetExample(
                        pos_id,
                        f"{pos_id}-l",
                        f"{pos_id}-r",
                        Label.COPYING_POSITIVE,
                        Split.CALIBRATION,
                        group,
                    )
                )
                rows.append(
                    DatasetExample(
                        neg_id,
                        f"{neg_id}-l",
                        f"{neg_id}-r",
                        Label.UNRELATED_NEGATIVE,
                        Split.CALIBRATION,
                        group,
                    )
                )
                scores[pos_id] = 0.72 + 0.04 * j + 0.01 * group_idx
                scores[neg_id] = 0.08 + 0.03 * j + 0.01 * group_idx
                parts[pos_id] = partition
                parts[neg_id] = partition
                strata[pos_id] = {"modality": "code", "language": "en"}
                strata[neg_id] = {"modality": "code", "language": "en"}
                components[pos_id] = group
                components[neg_id] = group
    return rows, scores, parts, strata, components


class CalibrationSupportTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples, self.scores, self.parts, self.strata, self.components = large_calibration_data()
        self.calibrator, self.report = fit_calibrator(
            self.examples,
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            component_ids=self.components,
        )

    def test_fit_check_support_counts_are_reported_per_stratum(self) -> None:
        report = self.report
        self.assertEqual(report.n_fit_examples, 40)
        self.assertEqual(report.n_check_examples, 40)
        self.assertEqual(report.n_positive, 20)
        self.assertEqual(report.n_negative, 20)
        for key in ("global", "modality=code", "language=en"):
            record = report.support[key]
            self.assertEqual(record.fit_positives, 20, key)
            self.assertEqual(record.fit_negatives, 20, key)
            self.assertEqual(record.check_positives, 20, key)
            self.assertEqual(record.check_negatives, 20, key)
            self.assertEqual(record.fit_groups, 5, key)
            self.assertEqual(record.check_groups, 5, key)
            self.assertTrue(record.supported, key)
            self.assertIn(key, report.supported_strata)
            self.assertIsNone(record.reason)
        self.assertEqual(report.unsupported_strata, ())
        self.assertIsNotNone(report.quality)
        self.assertEqual(report.quality.status, "ok")
        self.assertIsNotNone(report.quality.brier)
        self.assertIsNotNone(report.quality.log_loss)
        self.assertIsNotNone(report.quality.ece)
        self.assertIsNotNone(report.quality.interval_coverage)
        self.assertEqual(len(report.quality.reliability_bins), 10)
        self.assertEqual(sum(item.count for item in report.quality.reliability_bins), 40)
        self.assertLessEqual(report.quality.brier, report.quality.base_rate_predictor_brier)
        self.assertLessEqual(report.quality.log_loss, report.quality.base_rate_predictor_log_loss)

    def test_calibrated_outcome_has_probability_interval_and_support(self) -> None:
        outcome = self.calibrator.calibrate(0.85, stratum={"modality": "code"})
        self.assertEqual(outcome.status, "calibrated")
        self.assertEqual(outcome.applicability, "in_domain")
        self.assertEqual(outcome.stratum_key, "modality=code")
        self.assertEqual(outcome.support, 40)
        self.assertIsNotNone(outcome.probability)
        self.assertTrue(0.0 <= outcome.probability <= 1.0)
        self.assertIsNotNone(outcome.interval)
        low, high = outcome.interval
        self.assertTrue(0.0 <= low <= outcome.probability <= high <= 1.0)
        self.assertEqual(outcome.target, "copying_positive")
        self.assertFalse(hasattr(outcome, "band"))

    def test_fully_explained_pairs_receive_no_probability_or_band(self) -> None:
        outcome = self.calibrator.calibrate(0.95, stratum={"modality": "code"}, fully_explained=True)
        self.assertEqual(outcome.status, "fully_explained")
        self.assertIsNone(outcome.probability)
        self.assertIsNone(outcome.interval)
        self.assertEqual(outcome.applicability, "fully_explained")

    def test_out_of_domain_and_unsupported_strata_are_uncalibrated(self) -> None:
        high = self.calibrator.calibrate(10.0)
        self.assertEqual(high.status, "uncalibrated")
        self.assertEqual(high.applicability, "out_of_domain")
        self.assertIsNone(high.probability)
        unsupported = self.calibrator.calibrate(0.5, stratum={"modality": "text"})
        self.assertEqual(unsupported.status, "uncalibrated")
        self.assertIsNone(unsupported.probability)
        self.assertIn("unsupported_stratum", unsupported.caveat or "")

    def test_fit_is_deterministic(self) -> None:
        other, _ = fit_calibrator(
            list(reversed(self.examples)),
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            component_ids=self.components,
        )
        self.assertEqual(other.artifact_sha256, self.calibrator.artifact_sha256)
        self.assertEqual(other.artifact.to_dict(), self.calibrator.artifact.to_dict())

    def test_calibration_rejects_train_and_test_splits(self) -> None:
        for split in (Split.TRAIN, Split.TEST):
            with self.subTest(split=split):
                held_out = DatasetExample(
                    "x", "l", "r", Label.COPYING_POSITIVE, split, "g"
                )
                with self.assertRaises(SplitLeakageError) as context:
                    fit_calibrator([held_out], {"x": 0.5}, calibration_parts={"x": "fit"})
                self.assertEqual(context.exception.code, "calibration_requires_calibration_split")

    def test_missing_calibration_partition_is_rejected(self) -> None:
        with self.assertRaises(CalibrationError) as context:
            fit_calibrator(
                self.examples, self.scores, strata=self.strata,
                component_ids={example.example_id: example.source_group_id for example in self.examples},
            )
        self.assertEqual(context.exception.code, "missing_calibration_partition")

    def test_synthetic_examples_are_excluded_from_calibration(self) -> None:
        synthetic = {self.examples[0].example_id: True}
        calibrator, report = fit_calibrator(
            self.examples,
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            synthetic=synthetic,
            component_ids=self.components,
        )
        self.assertEqual(report.excluded["synthetic"], 1)
        self.assertEqual(report.n_fit_examples + report.n_check_examples, 79)
        self.assertEqual(calibrator.artifact_sha256, report.artifact_sha256)

    def test_support_groups_use_component_id_not_source_group_id(self) -> None:
        _, report = fit_calibrator(
            self.examples,
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            component_ids={example.example_id: "one-component" for example in self.examples},
        )
        record = report.support["global"]
        self.assertEqual(record.fit_groups, 1)
        self.assertEqual(record.check_groups, 1)
        self.assertFalse(record.supported)
        self.assertEqual(record.reason, "insufficient_fit_support")

    def test_missing_component_id_is_rejected(self) -> None:
        with self.assertRaises(CalibrationError) as context:
            fit_calibrator(
                self.examples,
                self.scores,
                strata=self.strata,
                calibration_parts=self.parts,
            )
        self.assertEqual(context.exception.code, "missing_component_id")

    def test_saved_artifact_roundtrips_with_hash_verification(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "calibration.json"
            path.write_bytes(canonical_json(self.calibrator.artifact.to_dict()))
            loaded = Calibrator.load(path, expected_sha256=self.calibrator.artifact_sha256)
            self.assertEqual(loaded.artifact_sha256, self.calibrator.artifact_sha256)
            outcome = loaded.calibrate(0.85, stratum={"modality": "code"})
            self.assertEqual(outcome.status, "calibrated")

    def test_quality_report_roundtrips_and_requires_trusted_artifact_binding(self) -> None:
        report = self.report
        self.assertEqual(CalibrationReport.from_dict(report.to_dict()), report)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "quality.json"
            path.write_bytes(canonical_json(report.to_dict()))
            digest = sha256_hex(path.read_bytes())
            loaded = load_calibration_report(
                path,
                expected_sha256=digest,
                artifact_id=self.calibrator.artifact_id,
                artifact_sha256=self.calibrator.artifact_sha256,
            )
            self.assertEqual(loaded, report)
            attached = self.calibrator.with_report(loaded)
            self.assertIs(attached.report, loaded)
            with self.assertRaises(Exception) as mismatch:
                load_calibration_report(
                    path,
                    expected_sha256=digest,
                    artifact_id="other-artifact",
                    artifact_sha256=self.calibrator.artifact_sha256,
                )
            self.assertEqual(mismatch.exception.code, "calibration_report_mismatch")
            with self.assertRaises(Exception) as bad_hash:
                load_calibration_report(
                    path,
                    expected_sha256="0" * 64,
                    artifact_id=self.calibrator.artifact_id,
                    artifact_sha256=self.calibrator.artifact_sha256,
                )
            self.assertEqual(bad_hash.exception.code, "artifact_hash_mismatch")


class CalibrationInsufficientSupportTests(unittest.TestCase):
    def test_small_strata_are_marked_unsupported_and_never_calibrated(self) -> None:
        rows = []
        scores = {}
        parts = {}
        components = {}
        for index in range(8):
            example_id = f"s{index}"
            group = f"g{index // 2}"
            label = Label.COPYING_POSITIVE if index % 2 == 0 else Label.UNRELATED_NEGATIVE
            rows.append(DatasetExample(example_id, f"{example_id}-l", f"{example_id}-r", label, Split.CALIBRATION, group))
            scores[example_id] = 0.8 if index % 2 == 0 else 0.2
            parts[example_id] = "fit" if index < 4 else "check"
            components[example_id] = group
        calibrator, report = fit_calibrator(
            rows, scores, calibration_parts=parts, component_ids=components, strata={},
            min_positives=20, min_negatives=20, min_groups=5
        )
        self.assertEqual(report.supported_strata, ())
        self.assertFalse(report.support["global"].supported)
        self.assertIn(report.support["global"].reason, {"insufficient_fit_support", "insufficient_check_support"})
        self.assertIsNone(calibrator.artifact.global_params)
        outcome = calibrator.calibrate(0.8)
        self.assertEqual(outcome.status, "uncalibrated")
        self.assertIsNone(outcome.probability)
        self.assertIsNotNone(outcome.caveat)


if __name__ == "__main__":
    unittest.main()
