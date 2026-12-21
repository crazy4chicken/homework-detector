"""Standalone debug-entry and frozen-artifact tests (REQ-018, REQ-054, REQ-066)."""

from __future__ import annotations

import json
import shutil
import tempfile
import unittest
from pathlib import Path

from homework_model import (
    ArtifactError,
    Encoder,
    Evaluator,
    LinearScorer,
    ModelEvaluator,
    Scorer,
    Trainer,
    LinearTrainer,
    simple_encoder,
)
from homework_model import debug as debug_module
from homework_model.debug import (
    default_artifact_dir,
    default_fixture_path,
    freeze_and_record,
    load_frozen_bundle,
    run_debug,
)


class DebugEntryTests(unittest.TestCase):
    def test_debug_entry_passes_all_deterministic_checks(self) -> None:
        first = run_debug()
        second = run_debug()
        self.assertTrue(first["ok"], [check for check in first["checks"] if not check["passed"]])
        self.assertTrue(all(check["passed"] for check in first["checks"]))
        self.assertEqual(first, second)
        self.assertTrue(first["synthetic"])
        names = {check["name"] for check in first["checks"]}
        self.assertIn("artifacts.recomputed_match_manifest", names)
        self.assertIn("typed_error_codes", names)
        self.assertIn("encoder.order_and_symmetry", names)

    def test_fixture_is_declared_synthetic_development_only(self) -> None:
        fixture = json.loads(default_fixture_path().read_text(encoding="utf-8"))
        self.assertTrue(fixture["synthetic"])
        self.assertEqual(fixture["fixture_id"], "synthetic-development-v1")
        self.assertTrue(all(entry["synthetic"] for entry in fixture["companion_metadata"].values()))
        self.assertEqual(set(fixture["expected"]["typed_error_codes"].values()) >= {"invalid_media_type", "missing_feature"}, True)

    def test_freeze_reproduces_committed_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            directory_path = Path(directory)
            fixture_copy = directory_path / "development.json"
            artifact_dir = directory_path / "artifacts"
            shutil.copyfile(default_fixture_path(), fixture_copy)
            manifest = freeze_and_record(fixture_copy, artifact_dir)
            self.assertEqual(manifest, json.loads((default_artifact_dir() / "manifest.json").read_text(encoding="utf-8")))
            for name in ("encoder.json", "scorer.json", "calibrator.json", "manifest.json"):
                self.assertEqual(
                    (artifact_dir / name).read_bytes(),
                    (default_artifact_dir() / name).read_bytes(),
                    name,
                )
            self.assertEqual(
                json.loads(fixture_copy.read_text(encoding="utf-8"))["expected"],
                json.loads(default_fixture_path().read_text(encoding="utf-8"))["expected"],
            )

    def test_tampered_artifact_is_rejected_by_hash(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            directory_path = Path(directory)
            shutil.copytree(default_artifact_dir(), directory_path / "artifacts")
            artifact_dir = directory_path / "artifacts"
            scorer_path = artifact_dir / "scorer.json"
            scorer_path.write_bytes(scorer_path.read_bytes() + b" ")
            with self.assertRaises(ArtifactError) as context:
                load_frozen_bundle(artifact_dir)
            self.assertEqual(context.exception.code, "artifact_hash_mismatch")

    def test_load_frozen_bundle_verifies_ids_and_hashes(self) -> None:
        encoder, scorer, calibrator, manifest = load_frozen_bundle()
        self.assertEqual(encoder.artifact_id, manifest["artifacts"]["encoder"]["artifact_id"])
        self.assertEqual(scorer.artifact_id, manifest["artifacts"]["scorer"]["artifact_id"])
        self.assertEqual(calibrator.artifact_id, manifest["artifacts"]["calibrator"]["artifact_id"])
        self.assertEqual(manifest["scope"], "synthetic development fixture only; not a locked-test evaluation")
        self.assertEqual(manifest["runtime"], "python-stdlib-only")

    def test_public_boundary_types_conform_to_protocols(self) -> None:
        self.assertIsInstance(simple_encoder(), Encoder)
        self.assertIsInstance(LinearScorer.load(default_artifact_dir() / "scorer.json"), Scorer)
        self.assertIsInstance(LinearTrainer({}), Trainer)
        self.assertIsInstance(ModelEvaluator(), Evaluator)


if __name__ == "__main__":
    unittest.main()
