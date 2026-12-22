"""Calibration lifecycle tests for the amended fit/check and support rules (REQ-033)."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from homework_model import (
    CALIBRATION_REPORT_SCHEMA,
    ArtifactError,
    CalibrationError,
    CalibrationReport,
    Calibrator,
    DatasetExample,
    EvaluationError,
    FrozenThreshold,
    Label,
    Split,
    SplitLeakageError,
    calibration_quality_rule_passes,
    calibration_report_bytes,
    fit_calibrator,
    load_calibration_report,
    load_verified_calibration,
    verify_frozen_threshold,
)
from homework_model._canonical import canonical_json, sha256_hex

SCORER_ID = "test-scorer@1"
SCORER_SCHEMA = "homework-model.scoring-artifact/1"
SCORER_FEATURES = ("bilateral_min_coverage", "max_char5_jaccard")
SCORER_BYTES = canonical_json(
    {
        "schema": SCORER_SCHEMA,
        "artifact_id": SCORER_ID,
        "version": "1.0.0",
        "features": list(SCORER_FEATURES),
        "weights": [0.5, 0.5],
        "bias": 0.0,
    }
)
SCORER_SHA = sha256_hex(SCORER_BYTES)
SCORER_KWARGS = {
    "scorer_artifact_id": SCORER_ID,
    "scorer_artifact_sha256": SCORER_SHA,
    "scorer_schema": SCORER_SCHEMA,
    "scorer_features": SCORER_FEATURES,
}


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
            **SCORER_KWARGS,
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
            **SCORER_KWARGS,
        )
        self.assertEqual(other.artifact_sha256, self.calibrator.artifact_sha256)
        self.assertEqual(other.artifact.to_dict(), self.calibrator.artifact.to_dict())

    def test_fit_check_component_crossing_is_rejected_before_fitting(self) -> None:
        components = dict(self.components)
        check_example = next(
            example for example in self.examples if self.parts[example.example_id] == "check"
        )
        components[check_example.example_id] = "fit-g0"
        with self.assertRaises(SplitLeakageError) as context:
            fit_calibrator(
                self.examples,
                self.scores,
                strata=self.strata,
                calibration_parts=self.parts,
                component_ids=components,
                **SCORER_KWARGS,
            )
        self.assertEqual(context.exception.code, "calibration_partition_crossing")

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
            **SCORER_KWARGS,
        )
        self.assertEqual(report.excluded["synthetic"], 1)
        self.assertEqual(report.n_fit_examples + report.n_check_examples, 79)
        self.assertEqual(calibrator.artifact_sha256, report.artifact_sha256)

    def test_excluded_rows_need_no_score_and_do_not_enter_fit_counts(self) -> None:
        uncertain = DatasetExample("cal-uncertain", "u-l", "u-r", Label.UNCERTAIN, Split.CALIBRATION, "fit-g0")
        synthetic = self.examples[1]
        not_evaluated = self.examples[2]
        examples = [*self.examples, uncertain]
        scores = {
            key: value
            for key, value in self.scores.items()
            if key not in (synthetic.example_id, not_evaluated.example_id)
        }
        calibrator, report = fit_calibrator(
            examples,
            scores,
            strata=self.strata,
            calibration_parts=self.parts,
            synthetic={synthetic.example_id: True},
            not_evaluated={not_evaluated.example_id: True},
            component_ids=self.components,
            **SCORER_KWARGS,
        )
        self.assertEqual(report.excluded, {"uncertain": 1, "synthetic": 1, "not_evaluated": 1})
        self.assertEqual(report.n_fit_examples + report.n_check_examples, 78)
        retained_examples = [
            example
            for example in self.examples
            if example.example_id not in (synthetic.example_id, not_evaluated.example_id)
        ]
        baseline, baseline_report = fit_calibrator(
            retained_examples,
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            component_ids=self.components,
            **SCORER_KWARGS,
        )
        self.assertEqual(calibrator.artifact_sha256, baseline.artifact_sha256)
        self.assertEqual(report.excluded, {"uncertain": 1, "synthetic": 1, "not_evaluated": 1})
        self.assertEqual(baseline_report.excluded, {"uncertain": 0, "synthetic": 0, "not_evaluated": 0})
        self.assertEqual(report.support, baseline_report.support)
        self.assertEqual(report.quality, baseline_report.quality)
        self.assertEqual(report.threshold, baseline_report.threshold)
        for retained in (self.examples[3], self.examples[4]):
            with self.assertRaises(CalibrationError) as missing:
                reduced = {key: value for key, value in self.scores.items() if key != retained.example_id}
                fit_calibrator(
                    self.examples,
                    reduced,
                    strata=self.strata,
                    calibration_parts=self.parts,
                    component_ids=self.components,
                    **SCORER_KWARGS,
                )
            self.assertEqual(missing.exception.code, "missing_calibration_score")
        for invalid in (float("nan"), True, "0.5"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(CalibrationError) as bad_score:
                    fit_calibrator(
                        self.examples,
                        {**self.scores, self.examples[3].example_id: invalid},
                        strata=self.strata,
                        calibration_parts=self.parts,
                        component_ids=self.components,
                        **SCORER_KWARGS,
                    )
                self.assertEqual(bad_score.exception.code, "invalid_calibration_score")

    def test_support_groups_use_component_id_not_source_group_id(self) -> None:
        _, report = fit_calibrator(
            self.examples,
            self.scores,
            strata=self.strata,
            calibration_parts=self.parts,
            component_ids={
                example.example_id: f"{self.parts[example.example_id]}-one-component"
                for example in self.examples
            },
            **SCORER_KWARGS,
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

    def _write_bundle(self, directory: str) -> tuple[Path, Path, str, str, Path]:
        root = Path(directory)
        artifact_path = root / "calibrator.json"
        report_path = root / "calibration_report.json"
        scorer_path = root / "scorer.json"
        artifact_bytes = canonical_json(self.calibrator.artifact.to_dict())
        report_bytes = calibration_report_bytes(self.report)
        artifact_path.write_bytes(artifact_bytes)
        report_path.write_bytes(report_bytes)
        scorer_path.write_bytes(SCORER_BYTES)
        return (
            artifact_path,
            report_path,
            sha256_hex(artifact_bytes),
            sha256_hex(report_bytes),
            scorer_path,
        )

    def test_report_roundtrips_with_schema_and_artifact_binding(self) -> None:
        data = self.report.to_dict()
        self.assertEqual(data["schema"], CALIBRATION_REPORT_SCHEMA)
        self.assertEqual(data["artifact_id"], self.calibrator.artifact_id)
        self.assertEqual(data["artifact_sha256"], self.calibrator.artifact_sha256)
        parsed = CalibrationReport.from_dict(json.loads(canonical_json(data)))
        self.assertEqual(parsed.to_dict(), data)
        self.assertEqual(parsed.to_dict(), self.report.to_dict())
        self.assertTrue(parsed.quality_passed())
        self.assertTrue(calibration_quality_rule_passes(self.report.quality))
        self.assertIsNotNone(parsed.scorer)
        self.assertEqual(parsed.scorer.artifact_id, SCORER_ID)
        self.assertEqual(parsed.scorer.artifact_sha256, SCORER_SHA)
        self.assertEqual(parsed.scorer.schema, SCORER_SCHEMA)
        self.assertEqual(parsed.scorer.features, SCORER_FEATURES)
        self.assertEqual(parsed.threshold.status, "available")
        self.assertAlmostEqual(parsed.threshold.target_precision, 0.9)
        self.assertEqual(
            parsed.threshold.raw_score_threshold, 0.08 + 0.03 * 3 + 0.01 * 3
        )
        self.assertAlmostEqual(
            parsed.threshold.achieved_check_precision, 20 / 22
        )
        self.assertAlmostEqual(parsed.threshold.check_positive_recall, 1.0)
        self.assertEqual(parsed.threshold.check_pairs_at_or_above, 22)
        self.assertEqual(parsed.threshold.check_positives_at_or_above, 20)
        self.assertIsNone(parsed.threshold.reason)

    def test_saved_artifact_roundtrips_with_verified_quality_report(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            artifact_path, report_path, artifact_sha, report_sha, scorer_path = self._write_bundle(directory)
            loaded = Calibrator.load(artifact_path, expected_sha256=artifact_sha)
            self.assertEqual(loaded.artifact_sha256, artifact_sha)
            self.assertIsNone(loaded.report)
            self.assertFalse(loaded.quality_verified)
            self.assertEqual(loaded.quality_status, "unavailable")
            bare_outcome = loaded.calibrate(0.85, stratum={"modality": "code"})
            self.assertEqual(bare_outcome.status, "uncalibrated")
            self.assertEqual(bare_outcome.caveat, "calibration_quality_unavailable")

            verified = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                scorer_path=scorer_path,
                expected_scorer_sha256=SCORER_SHA,
            )
            self.assertEqual(verified.quality_status, "verified")
            self.assertEqual(verified.scorer_status, "verified")
            self.assertEqual(verified.threshold_status, "verified")
            self.assertIsNotNone(verified.frozen_threshold)
            self.assertEqual(verified.scorer_artifact_id, SCORER_ID)
            self.assertEqual(verified.scorer_artifact_sha256, SCORER_SHA)
            self.assertEqual(verified.scorer_schema, SCORER_SCHEMA)
            self.assertEqual(verified.scorer_features, SCORER_FEATURES)
            self.assertEqual(verified.frozen_threshold.raw_score_threshold, self.report.threshold.raw_score_threshold)
            self.assertEqual(verified.frozen_threshold.target_precision, self.report.threshold.target_precision)
            self.assertEqual(verified.frozen_threshold.calibration_artifact_sha256, artifact_sha)
            self.assertEqual(verified.frozen_threshold.provenance["calibration_part"], "check")
            self.assertEqual(verified.frozen_threshold.provenance["quality_report_sha256"], report_sha)
            self.assertEqual(verified.frozen_threshold.provenance["scorer_artifact_id"], SCORER_ID)
            self.assertEqual(verified.frozen_threshold.provenance["scorer_artifact_sha256"], SCORER_SHA)
            self.assertEqual(verified.frozen_threshold.provenance["scorer_schema"], SCORER_SCHEMA)
            self.assertEqual(
                verified.frozen_threshold.provenance["achieved_check_precision"],
                format(self.report.threshold.achieved_check_precision, ".17g"),
            )
            self.assertEqual(verified.provenance["scorer_artifact_id"], SCORER_ID)
            self.assertEqual(verified.provenance["scorer_artifact_sha256"], SCORER_SHA)
            self.assertEqual(verified.provenance["scorer_schema"], SCORER_SCHEMA)
            self.assertEqual(verified.provenance["scorer_features"], ",".join(SCORER_FEATURES))
            self.assertEqual(verify_frozen_threshold(verified.calibrator, verified.frozen_threshold), verified.frozen_threshold)
            self.assertEqual(verified.report_sha256, report_sha)
            self.assertEqual(verified.calibrator.report_sha256, report_sha)
            self.assertTrue(verified.calibrator.quality_verified)
            self.assertEqual(verified.calibrator.quality_status, "verified")
            self.assertEqual(verified.report, self.report)
            outcome = verified.calibrator.calibrate(0.85, stratum={"modality": "code"})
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

    def test_verified_loader_rejects_bad_hashes_binding_and_missing_report(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            artifact_path, report_path, artifact_sha, report_sha, _scorer_path = self._write_bundle(directory)
            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256=artifact_sha,
                    report_path=report_path,
                    expected_report_sha256="0" * 64,
                )
            self.assertEqual(context.exception.code, "calibration_report_hash_mismatch")
            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256="0" * 64,
                    report_path=report_path,
                    expected_report_sha256=report_sha,
                )
            self.assertEqual(context.exception.code, "artifact_hash_mismatch")
            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256=artifact_sha,
                    report_path=report_path,
                )
            self.assertEqual(context.exception.code, "missing_expected_report_sha256")
            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256=artifact_sha,
                    report_path=Path(directory) / "absent.json",
                    expected_report_sha256=report_sha,
                )
            self.assertEqual(context.exception.code, "missing_calibration_report")

            missing = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
            )
            self.assertEqual(missing.quality_status, "unavailable")
            self.assertIsNone(missing.report)
            self.assertEqual(
                missing.calibrator.calibrate(0.85, stratum={"modality": "code"}).status,
                "uncalibrated",
            )

            wrong_artifact = self.report.to_dict()
            wrong_artifact["artifact_sha256"] = "b" * 64
            wrong_bytes = canonical_json(wrong_artifact)
            wrong_path = Path(directory) / "wrong_artifact.json"
            wrong_path.write_bytes(wrong_bytes)
            with self.assertRaises(ArtifactError) as context:
                load_calibration_report(
                    wrong_path,
                    expected_sha256=sha256_hex(wrong_bytes),
                    artifact=self.calibrator.artifact,
                    artifact_sha256=artifact_sha,
                )
            self.assertEqual(context.exception.code, "calibration_report_artifact_mismatch")

            wrong_support = self.report.to_dict()
            wrong_support["support"]["global"]["fit_positives"] += 1
            support_bytes = canonical_json(wrong_support)
            support_path = Path(directory) / "wrong_support.json"
            support_path.write_bytes(support_bytes)
            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256=artifact_sha,
                    report_path=support_path,
                    expected_report_sha256=sha256_hex(support_bytes),
                )
            self.assertEqual(context.exception.code, "calibration_report_provenance_mismatch")

    def _candidate_threshold(
        self,
        artifact_sha: str,
        report_sha: str,
        *,
        raw_score_threshold: float | None = None,
        target_precision: float | None = None,
        provenance: dict[str, str] | None = None,
    ) -> FrozenThreshold:
        base_provenance = {
            "quality_report_sha256": report_sha,
            "calibration_part": "check",
            "scorer_artifact_id": SCORER_ID,
            "scorer_artifact_sha256": SCORER_SHA,
            "scorer_schema": SCORER_SCHEMA,
            "achieved_check_precision": format(
                self.report.threshold.achieved_check_precision, ".17g"
            ),
        }
        if provenance:
            base_provenance.update(provenance)
        return FrozenThreshold(
            raw_score_threshold=(
                self.report.threshold.raw_score_threshold
                if raw_score_threshold is None
                else raw_score_threshold
            ),
            target_precision=(
                self.report.threshold.target_precision
                if target_precision is None
                else target_precision
            ),
            calibration_artifact_id=self.calibrator.artifact_id,
            calibration_artifact_sha256=artifact_sha,
            provenance=base_provenance,
        )

    def test_verified_loader_binds_threshold_to_report_and_rejects_drift(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            artifact_path, report_path, artifact_sha, report_sha, scorer_path = self._write_bundle(directory)
            verified = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                scorer_path=scorer_path,
                expected_scorer_sha256=SCORER_SHA,
            )
            derived = verified.frozen_threshold
            self.assertIsNotNone(derived)
            assert derived is not None
            self.assertEqual(
                derived.raw_score_threshold, 0.08 + 0.03 * 3 + 0.01 * 3
            )
            self.assertEqual(derived.target_precision, 0.9)
            candidate = self._candidate_threshold(artifact_sha, report_sha)
            self.assertEqual(verify_frozen_threshold(verified.calibrator, candidate), derived)
            supplied = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                scorer_path=scorer_path,
                expected_scorer_sha256=SCORER_SHA,
                threshold=candidate,
            )
            self.assertEqual(supplied.frozen_threshold, derived)

            drift_cases = {
                "cutoff": self._candidate_threshold(
                    artifact_sha, report_sha,
                    raw_score_threshold=self.report.threshold.raw_score_threshold + 0.01,
                ),
                "target": self._candidate_threshold(
                    artifact_sha, report_sha, target_precision=0.5
                ),
                "achieved_precision": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"achieved_check_precision": "0.5"}
                ),
                "scorer_id": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"scorer_artifact_id": "other"}
                ),
                "scorer_sha": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"scorer_artifact_sha256": "a" * 64}
                ),
                "scorer_schema": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"scorer_schema": "other-schema/1"}
                ),
                "calibration_part": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"calibration_part": "fit"}
                ),
                "report_sha": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"quality_report_sha256": "b" * 64}
                ),
                "split": self._candidate_threshold(
                    artifact_sha, report_sha, provenance={"split": "test"}
                ),
            }
            for name, drifted in drift_cases.items():
                with self.subTest(name=name):
                    with self.assertRaises(EvaluationError) as context:
                        verify_frozen_threshold(verified.calibrator, drifted)
                    self.assertEqual(context.exception.code, "frozen_threshold_provenance_mismatch")
                    with self.assertRaises(EvaluationError) as context:
                        load_verified_calibration(
                            artifact_path,
                            expected_artifact_sha256=artifact_sha,
                            report_path=report_path,
                            expected_report_sha256=report_sha,
                            scorer_path=scorer_path,
                            expected_scorer_sha256=SCORER_SHA,
                            threshold=drifted,
                        )
                    self.assertEqual(context.exception.code, "frozen_threshold_provenance_mismatch")

            missing_provenance = self._candidate_threshold(
                artifact_sha, report_sha, provenance={"scorer_schema": ""}
            )
            with self.assertRaises(EvaluationError) as context:
                verify_frozen_threshold(verified.calibrator, missing_provenance)
            self.assertEqual(context.exception.code, "frozen_threshold_provenance_mismatch")

            without_quality = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                threshold=candidate,
            )
            self.assertEqual(without_quality.quality_status, "unavailable")
            self.assertEqual(without_quality.scorer_status, "unavailable")
            self.assertEqual(without_quality.threshold_status, "unavailable")
            self.assertIsNone(without_quality.frozen_threshold)
            with self.assertRaises(EvaluationError) as context:
                verify_frozen_threshold(without_quality.calibrator, candidate)
            self.assertEqual(context.exception.code, "calibration_quality_unavailable")

            without_scorer = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                threshold=candidate,
            )
            self.assertEqual(without_scorer.quality_status, "unavailable")
            self.assertEqual(without_scorer.scorer_status, "unavailable")
            self.assertEqual(without_scorer.threshold_status, "unavailable")
            self.assertIsNone(without_scorer.frozen_threshold)
            outcome = without_scorer.calibrator.calibrate(0.85, stratum={"modality": "code"})
            self.assertEqual(outcome.status, "uncalibrated")
            self.assertEqual(outcome.caveat, "calibration_quality_unavailable")

            mismatch_scorer = canonical_json(
                {
                    "schema": SCORER_SCHEMA,
                    "artifact_id": "other-scorer@1",
                    "version": "1.0.0",
                    "features": list(SCORER_FEATURES),
                    "weights": [0.5, 0.5],
                    "bias": 0.0,
                }
            )
            mismatch_path = Path(directory) / "mismatch_scorer.json"
            mismatch_path.write_bytes(mismatch_scorer)
            mismatched = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                scorer_path=mismatch_path,
                expected_scorer_sha256=sha256_hex(mismatch_scorer),
                threshold=candidate,
            )
            self.assertEqual(mismatched.quality_status, "unavailable")
            self.assertEqual(mismatched.scorer_status, "mismatch")
            self.assertEqual(mismatched.threshold_status, "unavailable")
            self.assertIsNone(mismatched.frozen_threshold)

            id_mismatch = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                expected_scorer_sha256=SCORER_SHA,
                expected_scorer_artifact_id="other-scorer@1",
            )
            self.assertEqual(id_mismatch.quality_status, "unavailable")
            self.assertEqual(id_mismatch.scorer_status, "mismatch")
            self.assertIsNone(id_mismatch.frozen_threshold)

    def test_verified_loader_accepts_run_scorer_identity_without_file(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            artifact_path, report_path, artifact_sha, report_sha, _scorer_path = self._write_bundle(directory)
            verified = load_verified_calibration(
                artifact_path,
                expected_artifact_sha256=artifact_sha,
                report_path=report_path,
                expected_report_sha256=report_sha,
                expected_scorer_sha256=SCORER_SHA,
                expected_scorer_artifact_id=SCORER_ID,
            )
            self.assertEqual(verified.quality_status, "verified")
            self.assertEqual(verified.scorer_status, "verified")
            self.assertEqual(verified.threshold_status, "verified")
            self.assertIsNotNone(verified.frozen_threshold)
            self.assertEqual(verified.scorer_schema, SCORER_SCHEMA)
            self.assertEqual(verified.scorer_features, SCORER_FEATURES)

            with self.assertRaises(ArtifactError) as context:
                load_verified_calibration(
                    artifact_path,
                    expected_artifact_sha256=artifact_sha,
                    report_path=report_path,
                    expected_report_sha256=report_sha,
                    scorer_path=_scorer_path,
                )
            self.assertEqual(context.exception.code, "missing_expected_scorer_sha256")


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
            min_positives=20, min_negatives=20, min_groups=5, **SCORER_KWARGS
        )
        self.assertEqual(report.supported_strata, ())
        self.assertFalse(report.support["global"].supported)
        self.assertIn(report.support["global"].reason, {"insufficient_fit_support", "insufficient_check_support"})
        self.assertIsNone(calibrator.artifact.global_params)
        self.assertEqual(report.threshold.status, "unavailable")
        self.assertIsNone(report.threshold.raw_score_threshold)
        self.assertEqual(report.threshold.reason, "calibration_quality_unavailable")
        self.assertEqual(calibrator.quality_status, "unavailable")
        outcome = calibrator.calibrate(0.8)
        self.assertEqual(outcome.status, "uncalibrated")
        self.assertIsNone(outcome.probability)
        self.assertIsNotNone(outcome.caveat)


if __name__ == "__main__":
    unittest.main()
