"""Structural consumption of B's synthetic development fixtures (development-only)."""

from __future__ import annotations

import hashlib
import json
import math
import unittest
from collections import Counter
from pathlib import Path

from homework_model import (
    FEATURE_NAMES,
    CompanionMetadata,
    DatasetExample,
    HardNegativeClass,
    Label,
    LinearScorer,
    MediaType,
    Split,
    cosine_similarity,
    extract_pair_features,
    load_encoder,
)
from homework_model.debug import default_artifact_dir

FIXTURE_ROOT = Path(__file__).resolve().parents[2] / "datasets" / "fixtures"


def _load_fixture(name: str) -> dict:
    root = FIXTURE_ROOT / name
    exchange = json.loads((root / "exchange.json").read_text(encoding="utf-8"))
    raw_meta = json.loads((root / "companion_metadata.json").read_text(encoding="utf-8"))
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    content_manifest = json.loads((root / "content_manifest.json").read_text(encoding="utf-8"))
    adjudications = json.loads((root / "adjudications.json").read_text(encoding="utf-8"))
    examples = [
        DatasetExample(
            example_id=row["example_id"],
            left_id=row["left_id"],
            right_id=row["right_id"],
            label=Label(row["label"]),
            split=Split(row["split"]),
            source_group_id=row["source_group_id"],
        )
        for row in exchange["examples"]
    ]
    companion = {
        example_id: CompanionMetadata(
            hard_negative_class=(
                HardNegativeClass(entry["hard_negative_class"])
                if entry["hard_negative_class"] is not None
                else None
            ),
            synthetic=entry["synthetic"],
            adjudication_id=entry["adjudication_id"],
        )
        for example_id, entry in raw_meta.items()
    }
    strata_path = root / "strata.json"
    strata = json.loads(strata_path.read_text(encoding="utf-8")) if strata_path.exists() else {}
    return {
        "root": root,
        "manifest": manifest,
        "examples": examples,
        "companion": companion,
        "content_manifest": content_manifest,
        "adjudications": adjudications,
        "strata": strata,
    }


def _file_bytes(root: Path, entry: dict) -> bytes:
    return (root / entry["path"]).read_bytes()


class DatasetsSyntheticDevelopmentFixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.encoder = load_encoder(default_artifact_dir() / "encoder.json")
        cls.scorer = LinearScorer.load(default_artifact_dir() / "scorer.json")
        cls.fixtures = {
            "m1-synthetic-v1": _load_fixture("m1-synthetic-v1"),
            "m1-synthetic-v2": _load_fixture("m1-synthetic-v2"),
        }

    def _check_fixture(self, name: str, expected_examples: int, expected_files: int) -> None:
        fixture = self.fixtures[name]
        root = fixture["root"]
        examples = fixture["examples"]
        companion = fixture["companion"]
        self.assertEqual(len(examples), expected_examples)
        self.assertTrue(all(example.split == Split.TRAIN for example in examples))
        self.assertEqual(set(companion), {example.example_id for example in examples})
        self.assertTrue(all(entry.synthetic for entry in companion.values()))
        files = fixture["content_manifest"]["files"]
        self.assertEqual(len(files), expected_files)

        # Content resolution is structural: exact bytes, UTF-8, SHA-256, byte length.
        file_by_id: dict[str, dict] = {}
        submission_files: dict[str, list[dict]] = {}
        for entry in files:
            raw = _file_bytes(root, entry)
            self.assertEqual(len(raw), entry["byte_length"], entry["path"])
            self.assertEqual(hashlib.sha256(raw).hexdigest(), entry["content_sha256"], entry["path"])
            raw.decode("utf-8")
            self.assertTrue(entry["synthetic"])
            file_by_id[entry["file_id"]] = entry
            submission_files.setdefault(entry["submission_id"], []).append(entry)

        for example in examples:
            metadata = companion[example.example_id]
            annotation = fixture["adjudications"][metadata.adjudication_id]
            for span in annotation["supporting_spans"]:
                entry = file_by_id[span["file_id"]]
                self.assertEqual(span["content_sha256"], entry["content_sha256"])
                raw = _file_bytes(root, entry)
                self.assertLess(span["start_byte"], span["end_byte"])
                self.assertLessEqual(span["end_byte"], len(raw))
                raw[span["start_byte"] : span["end_byte"]].decode("utf-8")

            left_entries = submission_files[example.left_id]
            right_entries = submission_files[example.right_id]
            left_text = "\n".join(_file_bytes(root, e).decode("utf-8") for e in left_entries)
            right_text = "\n".join(_file_bytes(root, e).decode("utf-8") for e in right_entries)
            left_media = left_entries[0]["media_type"]
            right_media = right_entries[0]["media_type"]
            media_type = left_media if left_media == right_media else MediaType.MIXED
            features = extract_pair_features(
                self.encoder, left_text, right_text, media_type=media_type
            )
            reversed_features = extract_pair_features(
                self.encoder, right_text, left_text, media_type=media_type
            )
            self.assertEqual(set(features), set(FEATURE_NAMES))
            for feature_name in FEATURE_NAMES:
                self.assertTrue(math.isfinite(features[feature_name]))
                self.assertAlmostEqual(features[feature_name], reversed_features[feature_name], places=12)
            raw_score = self.scorer.score(features)
            self.assertTrue(math.isfinite(raw_score))
            # Development-only structural check: never compute or claim effectiveness here.

        if fixture["strata"]:
            self.assertEqual(set(fixture["strata"]), {example.example_id for example in examples})
            for assignment in fixture["strata"].values():
                self.assertEqual(
                    set(assignment),
                    {
                        "modality",
                        "language",
                        "length_regime",
                        "cohort_size_regime",
                        "group_size_regime",
                        "assignment_family",
                    },
                )

    def test_v1_synthetic_development_fixture_is_loadable_structurally(self) -> None:
        self._check_fixture("m1-synthetic-v1", expected_examples=19, expected_files=38)

    def test_v2_synthetic_development_fixture_is_loadable_structurally(self) -> None:
        self._check_fixture("m1-synthetic-v2", expected_examples=22, expected_files=44)


class DatasetsRealAnswerSampleFixtureTests(unittest.TestCase):
    """Real answer text/code in the historical fixture layout with human-confirmed labels."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.fixture = _load_fixture("real-samples-v1")
        root = cls.fixture["root"]
        cls.manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
        cls.files = {
            entry["file_id"]: entry for entry in cls.fixture["content_manifest"]["files"]
        }

    def test_real_fixture_declares_human_adjudication_and_ai_assistance(self) -> None:
        manifest = self.manifest
        self.assertTrue(manifest["real_content"])
        self.assertFalse(manifest["synthetic"])
        self.assertEqual(manifest["status"], "human-adjudicated-development-fixture")
        provenance = manifest["annotation_provenance"]
        self.assertTrue(provenance["human_adjudication"])
        self.assertTrue(provenance["ai_assisted_preliminary_comparison"])
        self.assertEqual(provenance["adjudicator"], "majunshiwoer")
        self.assertEqual(provenance["adjudicated_on"], "2026-12-22")
        self.assertIn("ai-assisted", manifest["generation_provenance"]["method"].lower())
        self.assertIn("human adjudicator majunshiwoer", manifest["generation_provenance"]["method"])
        self.assertIn("development-only", " ".join(manifest["usage_restrictions"]))

    def test_real_fixture_contains_nineteen_pairs_and_byte_exact_content(self) -> None:
        root = self.fixture["root"]
        examples = self.fixture["examples"]
        companion = self.fixture["companion"]
        self.assertEqual(len(examples), 19)
        self.assertEqual(len(self.files), 26)
        self.assertEqual(
            Counter(example.label.value for example in examples),
            {"uncertain": 11, "unrelated_negative": 6, "shared_source_negative": 2},
        )
        self.assertEqual(set(companion), {example.example_id for example in examples})
        self.assertTrue(all(not entry.synthetic for entry in companion.values()))
        self.assertTrue(all(entry.adjudication_id for entry in companion.values()))
        for example in examples:
            self.assertEqual(example.split, Split.TRAIN)
            self.assertTrue(example.left_id.startswith("ref-q"))
            self.assertTrue(example.right_id.startswith("cmp-"))
            self.assertTrue(example.left_id.split("-")[1] == example.right_id.split("-")[1])
            self.assertTrue(example.left_id.split("-")[2] == example.right_id.split("-")[2])
            self.assertTrue(example.source_group_id.startswith("real-group-"))
        for entry in self.files.values():
            raw = (root / entry["path"]).read_bytes()
            self.assertEqual(len(raw), entry["byte_length"])
            self.assertEqual(hashlib.sha256(raw).hexdigest(), entry["content_sha256"])
            raw.decode("utf-8")
            self.assertFalse(entry["synthetic"])
            if entry["submission_id"].startswith("ref-"):
                self.assertNotIn(b"\r", raw)
            else:
                self.assertIn(b"\r\n", raw)
                self.assertNotIn(b"\n", raw.replace(b"\r\n", b""))

    def test_real_fixture_source_copies_match_recorded_hashes_and_extraction(self) -> None:
        root = self.fixture["root"]
        source_rows = self.manifest["source_provenance"]["files"]
        self.assertEqual(
            {row["source_name"] for row in source_rows},
            {"原答案.txt", "对比.txt"},
        )
        by_path = {}
        for row in source_rows:
            raw = (root / row["package_path"]).read_bytes()
            self.assertEqual(len(raw), row["byte_length"])
            self.assertEqual(hashlib.sha256(raw).hexdigest(), row["content_sha256"])
            by_path[row["source_name"]] = raw
        self.assertEqual(len(by_path["原答案.txt"]), 7418)
        self.assertEqual(len(by_path["对比.txt"]), 16508)

    def test_real_fixture_labels_and_spans_resolve_to_annotation_records(self) -> None:
        examples = self.fixture["examples"]
        annotations = self.fixture["adjudications"]
        for example in examples:
            annotation = annotations[self.fixture["companion"][example.example_id].adjudication_id]
            self.assertEqual(annotation["adjudicator"], "majunshiwoer")
            self.assertEqual(annotation["definition_version"], "homework-ontology/1")
            self.assertEqual(annotation["adjudicated_on"], "2026-12-22")
            self.assertTrue(annotation["rationale"])
            self.assertIn("ai-assisted initial comparison", annotation["rationale"].lower())
            self.assertIn("human adjudicator majunshiwoer reviewed and confirmed", annotation["rationale"])
            self.assertEqual(len(annotation["supporting_spans"]), 2)
            for span in annotation["supporting_spans"]:
                entry = self.files[span["file_id"]]
                raw = (self.fixture["root"] / entry["path"]).read_bytes()
                self.assertEqual(span["content_sha256"], entry["content_sha256"])
                self.assertEqual(span["start_byte"], 0)
                self.assertEqual(span["end_byte"], len(raw))
                raw[span["start_byte"] : span["end_byte"]].decode("utf-8")
            hard = self.fixture["companion"][example.example_id].hard_negative_class
            if example.label == Label.SHARED_SOURCE_NEGATIVE:
                self.assertEqual(hard, HardNegativeClass.COMMON_LIBRARY_OR_BOILERPLATE)
            else:
                self.assertIsNone(hard)

    def test_real_fixture_manifest_hashes_match_exact_artifact_bytes(self) -> None:
        root = self.fixture["root"]
        recorded = self.manifest["artifact_sha256"]
        for name in (
            "exchange.json",
            "companion_metadata.json",
            "adjudications.json",
            "content_manifest.json",
            "strata.json",
        ):
            raw = (root / name).read_bytes()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), recorded[name], name)
        self.assertEqual(
            recorded["checksum_note"],
            "SHA-256 over the exact bytes of this fixture file. Content is real; labels are human "
            "adjudications by majunshiwoer on 2026-12-22 confirming AI-assisted initial comparisons.",
        )
        pairs = self.manifest["similarity_analysis"]["pairs"]
        self.assertEqual(len(pairs), 19)
        self.assertEqual(
            [row["example_id"] for row in pairs],
            [example.example_id for example in self.fixture["examples"]],
        )
        for row, example in zip(pairs, self.fixture["examples"], strict=True):
            self.assertEqual(row["label"], example.label.value)
            self.assertIn("normalized_sequence_ratio", row["metrics"])
            self.assertNotEqual(row["label"], "copying_positive")


if __name__ == "__main__":
    unittest.main()
