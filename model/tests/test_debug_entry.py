"""Standalone debug-entry and frozen-artifact tests (REQ-018, REQ-054, REQ-066)."""

from __future__ import annotations

import hashlib
import json
import shutil
import tempfile
import unittest
from pathlib import Path
from typing import Any

from _markdown_free import run_markdown_free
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


def _structured_match(actual: Any, expected: Any, tolerance: float) -> bool:
    """Match JSON structure exactly and bound floating-point differences."""
    if isinstance(actual, bool) or isinstance(expected, bool):
        return type(actual) is type(expected) and actual == expected
    if isinstance(actual, float) or isinstance(expected, float):
        return (
            isinstance(actual, float)
            and isinstance(expected, float)
            and abs(actual - expected) <= tolerance
        )
    if isinstance(actual, dict) or isinstance(expected, dict):
        return (
            isinstance(actual, dict)
            and isinstance(expected, dict)
            and actual.keys() == expected.keys()
            and all(_structured_match(actual[key], expected[key], tolerance) for key in actual)
        )
    if isinstance(actual, list) or isinstance(expected, list):
        return (
            isinstance(actual, list)
            and isinstance(expected, list)
            and len(actual) == len(expected)
            and all(
                _structured_match(actual_item, expected_item, tolerance)
                for actual_item, expected_item in zip(actual, expected, strict=True)
            )
        )
    return type(actual) is type(expected) and actual == expected


def _expected_tolerance(tolerance: dict[str, float], section: str | None) -> float:
    if section == "cosine_similarity":
        return float(tolerance["cosine"])
    if section == "calibration_probability":
        return float(tolerance["probability"])
    return float(tolerance["score"])


def _expected_match(
    actual: Any,
    expected: Any,
    tolerance: dict[str, float],
    section: str | None = None,
) -> bool:
    if isinstance(actual, bool) or isinstance(expected, bool):
        return type(actual) is type(expected) and actual == expected
    if isinstance(actual, float) or isinstance(expected, float):
        return (
            isinstance(actual, float)
            and isinstance(expected, float)
            and abs(actual - expected) <= _expected_tolerance(tolerance, section)
        )
    if isinstance(actual, dict) or isinstance(expected, dict):
        return (
            isinstance(actual, dict)
            and isinstance(expected, dict)
            and actual.keys() == expected.keys()
            and all(
                _expected_match(actual[key], expected[key], tolerance, section or key)
                for key in actual
            )
        )
    if isinstance(actual, list) or isinstance(expected, list):
        return (
            isinstance(actual, list)
            and isinstance(expected, list)
            and len(actual) == len(expected)
            and all(
                _expected_match(actual_item, expected_item, tolerance, section)
                for actual_item, expected_item in zip(actual, expected, strict=True)
            )
        )
    return type(actual) is type(expected) and actual == expected


def _manifest_metadata(manifest: dict[str, Any]) -> dict[str, Any]:
    return {
        **{key: value for key, value in manifest.items() if key != "artifacts"},
        "artifacts": {
            name: {"file": entry["file"], "artifact_id": entry["artifact_id"]}
            for name, entry in manifest["artifacts"].items()
        },
    }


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
        self.assertNotIn("description", fixture)
        self.assertNotIn("split_proof", fixture)
        self.assertEqual(
            set(fixture),
            {
                "schema",
                "fixture_id",
                "synthetic",
                "tolerance",
                "submissions",
                "examples",
                "companion_metadata",
                "strata",
                "assignments",
                "calibration_parts",
                "evidence",
                "expected",
            },
        )
        self.assertTrue(all(entry["synthetic"] for entry in fixture["companion_metadata"].values()))
        self.assertEqual(set(fixture["expected"]["typed_error_codes"].values()) >= {"invalid_media_type", "missing_feature"}, True)

    def test_freeze_reproduces_committed_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            directory_path = Path(directory)
            fixture_copy = directory_path / "development.json"
            artifact_dir = directory_path / "artifacts"
            shutil.copyfile(default_fixture_path(), fixture_copy)
            manifest = freeze_and_record(fixture_copy, artifact_dir)
            published_dir = default_artifact_dir()
            published_manifest = json.loads(
                (published_dir / "manifest.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                json.loads((artifact_dir / "manifest.json").read_text(encoding="utf-8")),
                manifest,
            )
            artifact_names = ("encoder", "scorer", "calibrator")
            self.assertEqual(set(manifest["artifacts"]), set(artifact_names))
            self.assertEqual(
                set(manifest["artifacts"]), set(published_manifest["artifacts"])
            )
            for name in artifact_names:
                self.assertEqual(
                    set(manifest["artifacts"][name]),
                    {"file", "artifact_id", "sha256"},
                )
                self.assertEqual(
                    set(published_manifest["artifacts"][name]),
                    {"file", "artifact_id", "sha256"},
                )
            self.assertTrue(
                _structured_match(
                    _manifest_metadata(manifest),
                    _manifest_metadata(published_manifest),
                    0.0,
                )
            )

            tolerance = json.loads(
                default_fixture_path().read_text(encoding="utf-8")
            )["tolerance"]
            artifact_tolerance_keys = {
                "encoder": "cosine",
                "scorer": "score",
                "calibrator": "probability",
            }
            regenerated_artifact_hashes: dict[str, str] = {}
            published_artifact_hashes: dict[str, str] = {}
            for name in artifact_names:
                regenerated_bytes = (
                    artifact_dir / manifest["artifacts"][name]["file"]
                ).read_bytes()
                published_bytes = (
                    published_dir / published_manifest["artifacts"][name]["file"]
                ).read_bytes()
                regenerated_payload = json.loads(regenerated_bytes.decode("utf-8"))
                published_payload = json.loads(published_bytes.decode("utf-8"))
                regenerated_digest = hashlib.sha256(regenerated_bytes).hexdigest()
                published_digest = hashlib.sha256(published_bytes).hexdigest()
                regenerated_artifact_hashes[name] = regenerated_digest
                published_artifact_hashes[name] = published_digest
                self.assertEqual(
                    manifest["artifacts"][name]["sha256"], regenerated_digest
                )
                self.assertEqual(
                    published_manifest["artifacts"][name]["sha256"], published_digest
                )
                self.assertEqual(
                    manifest["artifacts"][name]["artifact_id"],
                    regenerated_payload["artifact_id"],
                )
                self.assertEqual(
                    published_manifest["artifacts"][name]["artifact_id"],
                    published_payload["artifact_id"],
                )
                self.assertTrue(
                    _structured_match(
                        regenerated_payload,
                        published_payload,
                        float(tolerance[artifact_tolerance_keys[name]]),
                    ),
                    name,
                )

            regenerated_fixture = json.loads(fixture_copy.read_text(encoding="utf-8"))
            published_fixture = json.loads(
                default_fixture_path().read_text(encoding="utf-8")
            )
            regenerated_expected = regenerated_fixture["expected"]
            published_expected = published_fixture["expected"]
            self.assertEqual(set(regenerated_expected), set(published_expected))
            self.assertEqual(
                set(regenerated_expected["artifact_hashes"]),
                set(published_expected["artifact_hashes"]),
            )
            self.assertEqual(
                set(regenerated_expected["artifact_hashes"]), set(artifact_names)
            )
            self.assertEqual(
                regenerated_expected["artifact_hashes"], regenerated_artifact_hashes
            )
            self.assertEqual(
                published_expected["artifact_hashes"], published_artifact_hashes
            )
            regenerated_remaining = {
                key: value
                for key, value in regenerated_expected.items()
                if key != "artifact_hashes"
            }
            published_remaining = {
                key: value
                for key, value in published_expected.items()
                if key != "artifact_hashes"
            }
            self.assertTrue(
                _expected_match(regenerated_remaining, published_remaining, tolerance)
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

    def test_debug_and_freeze_do_not_read_markdown(self) -> None:
        result = run_markdown_free(
            """
import shutil
import tempfile
from pathlib import Path
from homework_model.debug import default_fixture_path, freeze_and_record, run_debug

debug_result = run_debug()
if not debug_result["ok"]:
    raise AssertionError(
        "debug checks failed: "
        + str([check for check in debug_result["checks"] if not check["passed"]])
    )
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    fixture_copy = root / "development.json"
    shutil.copyfile(default_fixture_path(), fixture_copy)
    manifest = freeze_and_record(fixture_copy, root / "artifacts")
    written = json.loads(
        (root / "artifacts" / "manifest.json").read_text(encoding="utf-8")
    )
    if written != manifest:
        raise AssertionError("written manifest does not match returned manifest")
    if "protocol_sha256" in manifest:
        raise AssertionError("obsolete protocol_sha256 field was emitted")
    print(json.dumps({"ok": debug_result["ok"], "manifest": manifest}))
"""
        )
        self.assertTrue(result["ok"])
        self.assertNotIn("protocol_sha256", result["manifest"])

    def test_debug_rejects_obsolete_protocol_sha256_manifest_field(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "artifacts"
            shutil.copytree(default_artifact_dir(), target)
            path = target / "manifest.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            data["protocol_sha256"] = "unavailable"
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaises(ArtifactError) as context:
                run_debug(artifact_dir=target)
            self.assertEqual(context.exception.code, "obsolete_manifest_field")

    def test_public_boundary_types_conform_to_protocols(self) -> None:
        self.assertIsInstance(simple_encoder(), Encoder)
        self.assertIsInstance(LinearScorer.load(default_artifact_dir() / "scorer.json"), Scorer)
        self.assertIsInstance(LinearTrainer({}), Trainer)
        self.assertIsInstance(ModelEvaluator(), Evaluator)


if __name__ == "__main__":
    unittest.main()
