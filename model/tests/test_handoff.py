"""Focused tests for frozen-package handoff verification (REQ-066)."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from _markdown_free import run_markdown_free
from homework_model import ArtifactError, Calibrator, LinearScorer
from homework_model.debug import default_artifact_dir, load_frozen_bundle
from homework_model.handoff import verify_frozen_package


class HandoffVerificationTests(unittest.TestCase):
    def test_committed_package_verifies(self) -> None:
        result = verify_frozen_package()
        self.assertTrue(result["ok"])
        self.assertTrue(all(check["passed"] for check in result["checks"]))
        names = {check["name"] for check in result["checks"]}
        self.assertIn("artifacts.load_and_hash_verified", names)
        self.assertIn("evaluator.version_matches", names)
        self.assertIn("tolerance.recorded", names)
        self.assertIn("uv_lock.hash_matches", names)
        self.assertNotIn("protocol.hash_matches", names)
        self.assertIn("ablation_registry.matches", names)
        self.assertIn("seeds.recorded", names)
        self.assertIn("evaluation_config.matches_defaults", names)
        self.assertEqual(result["manifest"]["schema"], "homework-model.artifact-manifest/1")
        self.assertNotIn("protocol_sha256", result["manifest"])

    def _copy_and_mutate(self, mutate) -> dict:
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "artifacts"
            shutil.copytree(default_artifact_dir(), target)
            mutate(target)
            return verify_frozen_package(target)

    def test_tampered_artifact_file_is_rejected(self) -> None:
        def mutate(directory: Path) -> None:
            path = directory / "scorer.json"
            path.write_bytes(path.read_bytes() + b" ")

        with self.assertRaises(ArtifactError) as context:
            self._copy_and_mutate(mutate)
        self.assertEqual(context.exception.code, "artifact_hash_mismatch")

    def test_malformed_manifest_and_artifact_entries_raise_typed_errors(self) -> None:
        def mutate_manifest(update):
            def mutate(directory: Path) -> None:
                path = directory / "manifest.json"
                data = json.loads(path.read_text(encoding="utf-8"))
                update(data)
                path.write_text(json.dumps(data), encoding="utf-8")

            return mutate

        cases = [
            (lambda d: (d / "manifest.json").write_text("[]", encoding="utf-8"), "invalid_manifest"),
            (mutate_manifest(lambda data: data.pop("artifacts")), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data.update(artifacts=[])), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"].pop("encoder")), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].pop("sha256")), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(sha256=123)), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["encoder"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["calibrator"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="../scorer.json")), "invalid_artifact_path"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="..\\scorer.json")), "invalid_artifact_path"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="C:\\temp\\scorer.json")), "invalid_artifact_path"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="missing.json")), "invalid_artifact_path"),
        ]
        for mutate, code in cases:
            with self.subTest(code=code, mutate=getattr(mutate, "__name__", repr(mutate))):
                with self.assertRaises(ArtifactError) as context:
                    self._copy_and_mutate(mutate)
                self.assertEqual(context.exception.code, code)
                self.assertEqual(context.exception.category, "artifact")

    def test_invalid_tolerance_values_are_typed_while_recorded_tolerances_pass(self) -> None:
        for value, code in (
            (float("inf"), "invalid_tolerance"),
            (float("nan"), "invalid_tolerance"),
            (-0.1, "invalid_tolerance"),
            (True, "invalid_tolerance"),
            ("0.1", "invalid_tolerance"),
            (None, "invalid_tolerance"),
        ):
            with self.subTest(value=value):
                def mutate(directory: Path, value=value) -> None:
                    path = directory / "manifest.json"
                    data = json.loads(path.read_text(encoding="utf-8"))
                    data["tolerance"]["score"] = value
                    path.write_text(json.dumps(data), encoding="utf-8")

                with self.assertRaises(ArtifactError) as context:
                    self._copy_and_mutate(mutate)
                self.assertEqual(context.exception.code, code)
        result = verify_frozen_package()
        self.assertTrue(result["ok"])
        self.assertNotIn("calibration_report", result)

    def test_direct_bundle_loader_reports_malformed_manifests_as_typed_errors(self) -> None:
        def mutate_manifest(update):
            def mutate(directory: Path) -> None:
                path = directory / "manifest.json"
                data = json.loads(path.read_text(encoding="utf-8"))
                update(data)
                path.write_text(json.dumps(data), encoding="utf-8")

            return mutate

        cases = [
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["encoder"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["calibrator"].update(artifact_id="wrong@1")), "artifact_id_mismatch"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="../scorer.json")), "invalid_artifact_path"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(file="missing.json")), "invalid_artifact_path"),
            (mutate_manifest(lambda data: data.pop("artifacts")), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"].pop("scorer")), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data["artifacts"]["scorer"].update(sha256=123)), "invalid_artifact_entry"),
            (mutate_manifest(lambda data: data.pop("schema")), "invalid_manifest_schema"),
            (lambda directory: (directory / "manifest.json").write_text("]", encoding="utf-8"), "invalid_manifest"),
            (lambda directory: (directory / "manifest.json").unlink(), "missing_manifest"),
            (lambda directory: (directory / "scorer.json").unlink(), "invalid_artifact_path"),
        ]
        for mutate, code in cases:
            with self.subTest(code=code):
                with tempfile.TemporaryDirectory() as directory:
                    target = Path(directory) / "artifacts"
                    shutil.copytree(default_artifact_dir(), target)
                    mutate(target)
                    with self.assertRaises(ArtifactError) as context:
                        load_frozen_bundle(target)
                self.assertEqual(context.exception.code, code)
                self.assertEqual(context.exception.category, "artifact")

    def test_public_artifact_loaders_return_typed_errors_for_wrong_files(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            wrong_file = root / "not-an-artifact.json"
            wrong_file.write_text("{}", encoding="utf-8")
            for loader in (LinearScorer.load, Calibrator.load):
                with self.subTest(loader=loader):
                    with self.assertRaises(ArtifactError):
                        loader(wrong_file)
                    with self.assertRaises(ArtifactError) as missing:
                        loader(root / "absent.json")
                    self.assertEqual(missing.exception.code, "missing_artifact")
            artifact = default_artifact_dir() / "scorer.json"
            with self.assertRaises(ArtifactError) as mismatch:
                LinearScorer.load(artifact, expected_sha256="0" * 64)
            self.assertEqual(mismatch.exception.code, "artifact_hash_mismatch")
            with self.assertRaises(ArtifactError) as calibration_mismatch:
                Calibrator.load(default_artifact_dir() / "calibrator.json", expected_sha256="0" * 64)
            self.assertEqual(calibration_mismatch.exception.code, "artifact_hash_mismatch")

    def test_manifest_lockfile_evaluator_and_tolerance_mismatches_are_rejected(self) -> None:
        def mutate_manifest(update) -> None:
            def mutate(directory: Path) -> None:
                path = directory / "manifest.json"
                data = json.loads(path.read_text(encoding="utf-8"))
                update(data)
                path.write_text(json.dumps(data), encoding="utf-8")

            return mutate

        cases = [
            (mutate_manifest(lambda data: data.update(uv_lock_sha256="0" * 64)), "lockfile_hash_mismatch"),
            (mutate_manifest(lambda data: data.update(evaluator_version="0.0.0")), "evaluator_version_mismatch"),
            (mutate_manifest(lambda data: data.pop("tolerance")), "missing_tolerance"),
            (
                mutate_manifest(lambda data: data["artifacts"]["scorer"].update(sha256="0" * 64)),
                "artifact_hash_mismatch",
            ),
            (mutate_manifest(lambda data: data.update(ablation_families=[])), "ablation_registry_mismatch"),
            (
                mutate_manifest(lambda data: data.update(ablation_families=[[]])),
                "ablation_registry_mismatch",
            ),
            (
                mutate_manifest(
                    lambda data: data.update(
                        ablation_families=["exact_hash_baseline"] * 12
                    )
                ),
                "ablation_registry_mismatch",
            ),
            (mutate_manifest(lambda data: data["seeds"].update(evaluation_bootstrap=1)), "seed_mismatch"),
            (mutate_manifest(lambda data: data.update(evaluation_config={})), "configuration_mismatch"),
            (mutate_manifest(lambda data: data.pop("protocol_version")), "missing_manifest_field"),
        ]
        for mutate, code in cases:
            with self.subTest(code=code):
                with self.assertRaises(ArtifactError) as context:
                    self._copy_and_mutate(mutate)
                self.assertEqual(context.exception.code, code)

    def test_obsolete_protocol_sha256_field_is_rejected_without_compatibility(self) -> None:
        def add_field(directory: Path, value: str) -> None:
            path = directory / "manifest.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            data["protocol_sha256"] = value
            path.write_text(json.dumps(data), encoding="utf-8")

        for value in ("unavailable", "0" * 64):
            with self.subTest(value=value):
                with tempfile.TemporaryDirectory() as directory:
                    target = Path(directory) / "artifacts"
                    shutil.copytree(default_artifact_dir(), target)
                    add_field(target, value)
                    for call in (
                        lambda: verify_frozen_package(target),
                        lambda: load_frozen_bundle(target),
                    ):
                        with self.assertRaises(ArtifactError) as context:
                            call()
                        self.assertEqual(context.exception.code, "obsolete_manifest_field")
                        self.assertEqual(context.exception.category, "artifact")

    def test_handoff_does_not_read_markdown(self) -> None:
        result = run_markdown_free(
            """
from homework_model.handoff import verify_frozen_package

result = verify_frozen_package()
if not result["ok"] or not all(check["passed"] for check in result["checks"]):
    raise AssertionError("handoff verification failed")
names = {check["name"] for check in result["checks"]}
if "protocol.hash_matches" in names:
    raise AssertionError("obsolete protocol check remains")
if "protocol_sha256" in result["manifest"]:
    raise AssertionError("obsolete protocol_sha256 field remains in manifest")
print(json.dumps(result, sort_keys=True))
"""
        )
        self.assertTrue(result["ok"])
        self.assertTrue(all(check["passed"] for check in result["checks"]))
        names = {check["name"] for check in result["checks"]}
        self.assertNotIn("protocol.hash_matches", names)
        self.assertNotIn("protocol_sha256", result["manifest"])


if __name__ == "__main__":
    unittest.main()
