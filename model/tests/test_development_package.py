"""Focused tests for development_subset package ingestion and safe training path."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from homework_model import PackageError
from homework_model.development_package import build_development_artifacts, load_development_subset
from test_pilot_package import build_package

_STRATUM = {
    "modality": "text",
    "language": "en",
    "length_regime": None,
    "cohort_size_regime": None,
    "group_size_regime": None,
    "assignment_family": None,
}


def _write_json(root: Path, name: str, value: object) -> bytes:
    data = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    (root / name).write_bytes(data)
    return data


def build_development_subset_package(root: Path) -> Path:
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
            "synthetic": True,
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


if __name__ == "__main__":
    unittest.main()
