"""Focused tests for frozen-package handoff verification (REQ-066)."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from homework_model import ArtifactError
from homework_model.debug import default_artifact_dir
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
        self.assertIn("protocol.hash_matches", names)
        self.assertIn("ablation_registry.matches", names)
        self.assertIn("seeds.recorded", names)
        self.assertIn("evaluation_config.matches_defaults", names)
        self.assertEqual(result["manifest"]["schema"], "homework-model.artifact-manifest/1")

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
            (mutate_manifest(lambda data: data.update(protocol_sha256="0" * 64)), "protocol_hash_mismatch"),
            (mutate_manifest(lambda data: data.update(ablation_families=[])), "ablation_registry_mismatch"),
            (mutate_manifest(lambda data: data["seeds"].update(evaluation_bootstrap=1)), "seed_mismatch"),
            (mutate_manifest(lambda data: data.update(evaluation_config={})), "configuration_mismatch"),
            (mutate_manifest(lambda data: data.pop("protocol_version")), "missing_manifest_field"),
        ]
        for mutate, code in cases:
            with self.subTest(code=code):
                with self.assertRaises(ArtifactError) as context:
                    self._copy_and_mutate(mutate)
                self.assertEqual(context.exception.code, code)


if __name__ == "__main__":
    unittest.main()
