"""Focused tests for development_subset package ingestion and safe training path."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from homework_model import (
    CALIBRATION_REPORT_SCHEMA,
    ArtifactError,
    LinearScorer,
    PackageError,
    TrainingConfig,
    TrainingError,
    load_verified_calibration,
)
from homework_model._canonical import canonical_json, sha256_hex
from homework_model.debug import write_artifacts
from homework_model.development_package import build_development_artifacts, load_development_subset
from homework_model.handoff import verify_frozen_package
from homework_model.scoring import V1_FEATURE_NAMES, V1_FEATURE_SCHEMA_VERSION, V1_MISSINGNESS_RULE
from test_pilot_package import build_package

_STRATUM = {
    "modality": "text",
    "language": "en",
    "length_regime": "medium",
    "cohort_size_regime": "small",
    "group_size_regime": "large",
    "assignment_family": None,
}


def _write_json(root: Path, name: str, value: object) -> bytes:
    data = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    (root / name).write_bytes(data)
    return data


def build_development_subset_package(root: Path, *, synthetic: object = None) -> Path:
    files = {f"f{i}": f"Alpha beta content sample {i} unique recurring passage".encode() for i in range(1, 6)}
    build_package(root, files=files)
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    rows = [
        ("tpos", "sub-f1", "sub-f2", "copying_positive", "train", "g1", None),
        ("tneg", "sub-f1", "sub-f3", "unrelated_negative", "train", "g2", None),
        ("cfitp", "sub-f2", "sub-f1", "copying_positive", "calibration", "g3", "fit"),
        ("cfitn", "sub-f3", "sub-f4", "unrelated_negative", "calibration", "g4", "fit"),
        ("cchkp", "sub-f4", "sub-f1", "copying_positive", "calibration", "g5", "check"),
        ("cchkn", "sub-f4", "sub-f3", "unrelated_negative", "calibration", "g6", "check"),
    ]
    examples = [
        {"example_id": eid, "left_id": left, "right_id": right, "label": label, "split": split, "source_group_id": group}
        for eid, left, right, label, split, group, _ in rows
    ]
    companion = {}
    content_entries = []
    file_lookup = {entry["submission_id"]: entry["files"][0] for entry in manifest["submissions"]}
    for eid, left, right, _label, split, _group, part in rows:
        companion[eid] = {
            "hard_negative_class": None,
            "synthetic": False if synthetic is None else synthetic(eid, split),
            "adjudication_id": f"adj-{eid}",
            "component_id": f"component-{eid}",
            "stratum": dict(_STRATUM),
            "calibration_part": part,
        }
        for side, submission_id in (("left", left), ("right", right)):
            f = file_lookup[submission_id]
            data = (root / f["path"]).read_bytes()
            content_entries.append(
                {
                    "example_id": eid,
                    "side": side,
                    "file_id": f["file_id"],
                    "cohort_id": "cohort-1",
                    "content_sha256": hashlib.sha256(data).hexdigest(),
                    "byte_length": len(data),
                }
            )
    exchange = {"examples": examples}
    content = {"entries": content_entries}
    split_proof = {
        "policy_version": "grouped-split/1",
        "counts_by_split": {"train": 2, "calibration": 4},
        "calibration_fit_component_ids": ["component-cfitp", "component-cfitn"],
        "calibration_check_component_ids": ["component-cchkp", "component-cchkn"],
        "calibration_fit_group_count": 2,
        "calibration_check_group_count": 2,
        "calibration_fit_example_count": 2,
        "calibration_check_example_count": 2,
    }
    artifacts = {
        "exchange.json": _write_json(root, "exchange.json", exchange),
        "companion_metadata.json": _write_json(root, "companion_metadata.json", companion),
        "content_manifest.json": _write_json(root, "content_manifest.json", content),
        "split_proof.json": _write_json(root, "split_proof.json", split_proof),
    }
    digests = json.loads((root / "digests.json").read_text(encoding="utf-8"))
    for name, data in artifacts.items():
        digests["entries"][name] = hashlib.sha256(data).hexdigest()
    (root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")
    return root
class DevelopmentPackageTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_development_subset_package(Path(self._temp.name))

    def tearDown(self) -> None:
        self._temp.cleanup()

    def test_loads_only_train_and_calibration_rows_and_metadata(self) -> None:
        package = load_development_subset(self.root)
        self.assertEqual(package.package_id, "synthetic-unit-package")
        self.assertEqual({example.split.value for example in package.examples}, {"train", "calibration"})
        self.assertEqual(len(package.examples), 6)
        self.assertEqual(package.calibration_parts["cfitp"], "fit")
        self.assertEqual(package.calibration_parts["cchkn"], "check")
        self.assertEqual(package.companion_metadata["tpos"].component_id, "component-tpos")
        self.assertEqual(package.strata["tpos"]["modality"], "text")
        self.assertEqual(package.strata["tpos"]["length"], "medium")
        self.assertEqual(package.strata["tpos"]["cohort_size"], "small")
        self.assertEqual(package.strata["tpos"]["group_size"], "large")
        self.assertNotIn("length_regime", package.strata["tpos"])
        self.assertNotIn("cohort_size_regime", package.strata["tpos"])
        self.assertIn("sub-f1", package.documents)

    def test_rejects_test_rows(self) -> None:
        root = build_development_subset_package(Path(self._temp.name) / "other")
        exchange = json.loads((root / "exchange.json").read_text(encoding="utf-8"))
        exchange["examples"][0]["split"] = "test"
        data = _write_json(root, "exchange.json", exchange)
        digests = json.loads((root / "digests.json").read_text(encoding="utf-8"))
        digests["entries"]["exchange.json"] = hashlib.sha256(data).hexdigest()
        (root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "test_split_not_allowed")

    def test_builds_artifacts_without_test_access(self) -> None:
        package = load_development_subset(self.root)
        self.assertEqual({example.split.value for example in package.examples}, {"train", "calibration"})
        built = build_development_artifacts(self.root)
        self.assertTrue(built.scorer.artifact_sha256)
        self.assertTrue(built.calibrator.artifact_sha256)
        self.assertEqual(built.manifest["fixture_id"], "synthetic-unit-package")
        self.assertIn("train/calibration only", built.manifest["scope"])
        scorer = built.scorer
        self.assertTrue(scorer.is_v1_compatible)
        self.assertEqual(scorer.artifact.feature_schema_version, V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(scorer.artifact.missingness_rule, V1_MISSINGNESS_RULE)
        self.assertEqual(tuple(sorted(scorer.feature_names)), V1_FEATURE_NAMES)
        serialized = json.loads(built.file_bytes["scorer.json"].decode("utf-8"))
        self.assertEqual(serialized["feature_schema_version"], V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(serialized["missingness_rule"], V1_MISSINGNESS_RULE)
        self.assertNotIn("feature_schema_version", built.calibrator.artifact.to_dict())
        self.assertEqual(
            built.manifest["train_exclusions"],
            {"uncertain": 0, "not_evaluated": 0, "missing_required_signal": 0},
        )
        self.assertEqual(
            built.manifest["calibration_exclusions"],
            {"uncertain": 0, "synthetic": 0, "not_evaluated": 0},
        )

    def test_development_package_handoff_verifies_bound_quality_report(self) -> None:
        built = build_development_artifacts(self.root)
        with tempfile.TemporaryDirectory() as directory:
            out = write_artifacts(built, Path(directory))
            result = verify_frozen_package(out)
            self.assertTrue(result["ok"])
            names = {check["name"] for check in result["checks"]}
            self.assertIn("calibration_report.verified", names)
            self.assertTrue(all(check["passed"] for check in result["checks"]))
            report = result["calibration_report"]
            self.assertEqual(report["sha256"], built.manifest["artifacts"]["calibration_report"]["sha256"])
            self.assertEqual(report["artifact_sha256"], built.manifest["artifacts"]["calibrator"]["sha256"])
            self.assertEqual(report["scorer_status"], "verified")
            self.assertEqual(report["quality_status"], "unavailable")
            self.assertEqual(report["threshold_status"], "unavailable")

            report_path = out / "calibration_report.json"
            original_report = report_path.read_bytes()
            report_path.write_bytes(original_report + b" ")
            with self.assertRaises(ArtifactError) as tampered:
                verify_frozen_package(out)
            self.assertEqual(tampered.exception.code, "calibration_report_hash_mismatch")
            report_path.write_bytes(original_report)

            def mutate_manifest(update) -> None:
                path = out / "manifest.json"
                manifest = json.loads(path.read_text(encoding="utf-8"))
                update(manifest["artifacts"]["calibration_report"])
                path.write_text(json.dumps(manifest), encoding="utf-8")

            cases = [
                (lambda entry: entry.update(schema="homework-model.other/1"), "invalid_calibration_report_schema"),
                (lambda entry: entry.update(sha256="0" * 64), "calibration_report_hash_mismatch"),
                (lambda entry: entry.pop("sha256"), "invalid_calibration_report_entry"),
                (lambda entry: entry.update(file="../escape.json"), "invalid_calibration_report_entry"),
            ]
            for mutate, code in cases:
                with self.subTest(code=code):
                    write_artifacts(built, out)
                    mutate_manifest(mutate)
                    with self.assertRaises(ArtifactError) as context:
                        verify_frozen_package(out)
                    self.assertEqual(context.exception.code, code)

    def test_development_scorer_contract_rejects_mismatched_explicit_config(self) -> None:
        with self.assertRaises(TrainingError) as context:
            build_development_artifacts(
                self.root,
                training_config=TrainingConfig(
                    feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
                    missingness_rule="different_rule",
                ),
            )
        self.assertEqual(context.exception.code, "unsupported_feature_contract")

    def test_synthetic_calibration_row_is_excluded_and_not_scored(self) -> None:
        root = build_development_subset_package(
            Path(self._temp.name) / "synthetic_calibration",
            synthetic=lambda eid, split: split == "train" or eid == "cchkp",
        )
        package = load_development_subset(root)
        self.assertTrue(package.companion_metadata["cchkp"].synthetic)
        original_score = LinearScorer.score
        scored: list[dict[str, float]] = []

        def recording_score(self: LinearScorer, features: dict[str, float]) -> float:
            scored.append(features)
            return original_score(self, features)

        with patch.object(LinearScorer, "score", recording_score):
            built = build_development_artifacts(root)
        self.assertEqual(
            built.manifest["calibration_exclusions"],
            {"uncertain": 0, "synthetic": 1, "not_evaluated": 0},
        )
        self.assertEqual(built.manifest["train_exclusions"]["uncertain"], 0)
        self.assertEqual(built.exclusions.calibration["synthetic"], 1)
        self.assertEqual(built.exclusions.train["missing_required_signal"], 0)
        # Only the calibration row cchkp is synthetic; it must not be scored.
        self.assertEqual(
            scored,
            [
                built.feature_map["cfitp"],
                built.feature_map["cfitn"],
                built.feature_map["cchkn"],
            ],
        )

    def test_blank_documents_are_not_evaluated_on_train_or_calibration(self) -> None:
        root = Path(self._temp.name) / "blank_documents"
        files = {
            "f1": b" \n\t ",
            "f2": b"Alpha beta unique content",
            "f3": b"Gamma delta distinct content",
            "f4": b"Epsilon zeta other content",
            "f5": b" ",
        }
        build_package(root, files=files)
        manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
        rows = [
            ("tpos", "sub-f2", "sub-f3", "copying_positive", "train", "g1", None),
            ("tneg", "sub-f2", "sub-f4", "unrelated_negative", "train", "g2", None),
            ("tblank", "sub-f1", "sub-f3", "copying_positive", "train", "g3", None),
            ("cfitp", "sub-f2", "sub-f3", "copying_positive", "calibration", "g4", "fit"),
            ("cfitn", "sub-f2", "sub-f4", "unrelated_negative", "calibration", "g5", "fit"),
            ("cchkp", "sub-f2", "sub-f3", "copying_positive", "calibration", "g6", "check"),
            ("cchkn", "sub-f3", "sub-f4", "unrelated_negative", "calibration", "g7", "check"),
            ("cblank", "sub-f1", "sub-f5", "copying_positive", "calibration", "g8", "check"),
        ]
        examples = [
            {"example_id": eid, "left_id": left, "right_id": right, "label": label, "split": split, "source_group_id": group}
            for eid, left, right, label, split, group, _ in rows
        ]
        file_lookup = {entry["submission_id"]: entry["files"][0] for entry in manifest["submissions"]}
        companion = {}
        content_entries = []
        for eid, left, right, _label, split, _group, part in rows:
            companion[eid] = {
                "hard_negative_class": None,
                "synthetic": split == "train",
                "adjudication_id": f"adj-{eid}",
                "component_id": f"component-{eid}",
                "stratum": dict(_STRATUM),
                "calibration_part": part,
            }
            for side, submission_id in (("left", left), ("right", right)):
                f = file_lookup[submission_id]
                data = (root / f["path"]).read_bytes()
                content_entries.append(
                    {
                        "example_id": eid,
                        "side": side,
                        "file_id": f["file_id"],
                        "cohort_id": "cohort-1",
                        "content_sha256": hashlib.sha256(data).hexdigest(),
                        "byte_length": len(data),
                    }
                )
        split_proof = {
            "policy_version": "grouped-split/1",
            "counts_by_split": {"train": 3, "calibration": 5},
            "calibration_fit_component_ids": ["component-cfitp", "component-cfitn"],
            "calibration_check_component_ids": ["component-cchkp", "component-cchkn", "component-cblank"],
            "calibration_fit_group_count": 2,
            "calibration_check_group_count": 3,
            "calibration_fit_example_count": 2,
            "calibration_check_example_count": 3,
        }
        artifacts = {
            "exchange.json": _write_json(root, "exchange.json", {"examples": examples}),
            "companion_metadata.json": _write_json(root, "companion_metadata.json", companion),
            "content_manifest.json": _write_json(root, "content_manifest.json", {"entries": content_entries}),
            "split_proof.json": _write_json(root, "split_proof.json", split_proof),
        }
        digests = json.loads((root / "digests.json").read_text(encoding="utf-8"))
        for name, data in artifacts.items():
            digests["entries"][name] = hashlib.sha256(data).hexdigest()
        (root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")

        package = load_development_subset(root)
        self.assertEqual(package.documents["sub-f1"].strip(), "")
        built = build_development_artifacts(root)
        self.assertEqual(built.exclusions.train["missing_required_signal"], 0)
        self.assertEqual(built.exclusions.train["not_evaluated"], 1)
        self.assertEqual(built.manifest["train_exclusions"]["not_evaluated"], 1)
        self.assertEqual(built.manifest["calibration_exclusions"]["not_evaluated"], 1)
        self.assertEqual(built.exclusions.not_evaluated_reasons, {"tblank": "required_signal_unavailable", "cblank": "required_signal_unavailable"})
        self.assertNotIn("tblank", built.feature_map)
        self.assertNotIn("cblank", built.feature_map)
        self.assertFalse(built.report.quality_passed())
        self.assertEqual(built.report.threshold.status, "unavailable")

    def test_writes_canonical_quality_report_bound_to_artifact_bytes(self) -> None:
        built = build_development_artifacts(self.root)
        artifacts = built.manifest["artifacts"]
        calibrator_entry = artifacts["calibrator"]
        report_entry = artifacts["calibration_report"]
        self.assertEqual(report_entry["schema"], CALIBRATION_REPORT_SCHEMA)
        self.assertEqual(report_entry["file"], "calibration_report.json")
        self.assertIn("calibration_report.json", built.file_bytes)
        calibrator_bytes = built.file_bytes["calibrator.json"]
        report_bytes = built.file_bytes["calibration_report.json"]
        self.assertEqual(calibrator_entry["sha256"], sha256_hex(calibrator_bytes))
        self.assertEqual(report_entry["artifact_id"], calibrator_entry["artifact_id"])
        self.assertEqual(report_entry["artifact_sha256"], sha256_hex(calibrator_bytes))
        self.assertEqual(report_entry["sha256"], sha256_hex(report_bytes))
        parsed = json.loads(report_bytes.decode("utf-8"))
        self.assertEqual(parsed["schema"], CALIBRATION_REPORT_SCHEMA)
        self.assertEqual(parsed["artifact_id"], calibrator_entry["artifact_id"])
        self.assertEqual(parsed["artifact_sha256"], calibrator_entry["sha256"])
        self.assertEqual(report_bytes, canonical_json(parsed))

        with tempfile.TemporaryDirectory() as directory:
            out = write_artifacts(built, Path(directory))
            self.assertTrue((out / "calibration_report.json").is_file())
            scorer_entry = artifacts["scorer"]
            verified = load_verified_calibration(
                out / calibrator_entry["file"],
                expected_artifact_sha256=calibrator_entry["sha256"],
                report_path=out / report_entry["file"],
                expected_report_sha256=report_entry["sha256"],
                scorer_path=out / scorer_entry["file"],
                expected_scorer_sha256=scorer_entry["sha256"],
            )
            self.assertEqual(verified.report_sha256, report_entry["sha256"])
            self.assertEqual(verified.calibrator.report_sha256, report_entry["sha256"])
            self.assertIsNotNone(verified.report)
            self.assertTrue(verified.calibrator.quality_verified)
            self.assertEqual(verified.scorer_status, "verified")
            self.assertEqual(verified.scorer_artifact_id, built.scorer.artifact_id)
            self.assertEqual(verified.scorer_artifact_sha256, scorer_entry["sha256"])
            self.assertEqual(verified.scorer_schema, built.scorer.artifact.schema)
            self.assertEqual(verified.scorer_features, built.scorer.feature_names)
            self.assertEqual(verified.quality_status, "unavailable")
            self.assertFalse(verified.report.quality_passed())
            self.assertEqual(verified.report.threshold.status, "unavailable")
            self.assertIsNone(verified.frozen_threshold)
            self.assertEqual(verified.threshold_status, "unavailable")
            self.assertIn("scorer", parsed)
            self.assertEqual(parsed["scorer"]["artifact_id"], built.scorer.artifact_id)
            self.assertEqual(parsed["scorer"]["artifact_sha256"], scorer_entry["sha256"])
            self.assertEqual(verified.calibrator.calibrate(0.5).status, "uncalibrated")

    def _rewrite_and_digest(self, root: Path, name: str, value: object) -> None:
        data = _write_json(root, name, value)
        digests_path = root / "digests.json"
        digests = json.loads(digests_path.read_text(encoding="utf-8"))
        digests["entries"][name] = hashlib.sha256(data).hexdigest()
        digests_path.write_text(json.dumps(digests), encoding="utf-8")

    def test_rejects_calibration_fit_check_component_crossing_in_rows(self) -> None:
        root = build_development_subset_package(Path(self._temp.name) / "cross_rows")
        companion = json.loads((root / "companion_metadata.json").read_text(encoding="utf-8"))
        companion["cchkp"]["component_id"] = "component-cfitp"
        self._rewrite_and_digest(root, "companion_metadata.json", companion)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_crossing")

    def test_rejects_calibration_split_proof_component_crossing(self) -> None:
        root = build_development_subset_package(Path(self._temp.name) / "cross_proof")
        split_proof = json.loads((root / "split_proof.json").read_text(encoding="utf-8"))
        split_proof["calibration_check_component_ids"].append("component-cfitp")
        self._rewrite_and_digest(root, "split_proof.json", split_proof)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_crossing")

    def test_rejects_calibration_split_proof_component_mismatch(self) -> None:
        root = build_development_subset_package(Path(self._temp.name) / "wrong_ids")
        split_proof = json.loads((root / "split_proof.json").read_text(encoding="utf-8"))
        split_proof["calibration_fit_component_ids"][0] = "component-unknown"
        self._rewrite_and_digest(root, "split_proof.json", split_proof)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_mismatch")

    def test_rejects_calibration_split_proof_count_mismatch(self) -> None:
        root = build_development_subset_package(Path(self._temp.name) / "wrong_count")
        split_proof = json.loads((root / "split_proof.json").read_text(encoding="utf-8"))
        split_proof["calibration_fit_group_count"] = 3
        self._rewrite_and_digest(root, "split_proof.json", split_proof)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_mismatch")


if __name__ == "__main__":
    unittest.main()
