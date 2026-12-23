"""Structural consumption of B's new-format synthetic and real-content development fixtures."""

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
_EXCHANGE_FIELDS = {"example_id", "left_id", "right_id", "label", "split", "source_group_id"}
_MANIFEST_FIELDS = ["schema_version", "fixture_version", "ontology_version", "artifact_sha256"]
_COMPANION_FIELDS = {"hard_negative_class", "synthetic", "adjudication_id"}
_ADJUDICATION_FIELDS = {
    "adjudication_id",
    "definition_version",
    "rationale",
    "supporting_spans",
    "group_id",
}
_SPAN_FIELDS = {"side", "file_id", "content_sha256", "start_byte", "end_byte"}
_CONTENT_FIELDS = {
    "file_id",
    "submission_id",
    "path",
    "media_type",
    "language",
    "content_sha256",
    "byte_length",
    "synthetic",
}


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
        "exchange": exchange,
        "raw_meta": raw_meta,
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
        manifest = fixture["manifest"]
        examples = fixture["examples"]
        companion = fixture["companion"]
        self.assertEqual(list(manifest), _MANIFEST_FIELDS)
        self.assertEqual(manifest["schema_version"], "2")
        self.assertEqual(manifest["fixture_version"], "1.0.0")
        self.assertEqual(manifest["ontology_version"], "homework-ontology/1")
        self.assertFalse((root / "README.md").exists())

        artifact_sha256 = manifest["artifact_sha256"]
        expected_artifacts = {
            "exchange.json",
            "companion_metadata.json",
            "adjudications.json",
            "content_manifest.json",
        }
        if (root / "strata.json").exists():
            expected_artifacts.add("strata.json")
        self.assertEqual(set(artifact_sha256), expected_artifacts)
        self.assertEqual(list(artifact_sha256), sorted(expected_artifacts))
        for artifact_name in sorted(expected_artifacts):
            digest = hashlib.sha256((root / artifact_name).read_bytes()).hexdigest()
            self.assertEqual(artifact_sha256[artifact_name], digest, artifact_name)

        self.assertEqual(list(fixture["exchange"]), ["examples"])
        for row in fixture["exchange"]["examples"]:
            self.assertEqual(set(row), _EXCHANGE_FIELDS)
        self.assertEqual(len(examples), expected_examples)
        self.assertTrue(all(example.split == Split.TRAIN for example in examples))
        self.assertEqual(set(companion), {example.example_id for example in examples})
        self.assertTrue(all(entry.synthetic for entry in companion.values()))
        for example_id, entry in fixture["raw_meta"].items():
            self.assertEqual(set(entry), _COMPANION_FIELDS, example_id)
            self.assertIs(entry["synthetic"], True)
            self.assertIn(entry["adjudication_id"], fixture["adjudications"])
        for adjudication_id, record in fixture["adjudications"].items():
            self.assertEqual(set(record), _ADJUDICATION_FIELDS, adjudication_id)
            self.assertEqual(record["adjudication_id"], adjudication_id)
            self.assertEqual(record["definition_version"], manifest["ontology_version"])
            self.assertIsInstance(record["rationale"], str)
            self.assertTrue(record["rationale"])
            self.assertIsInstance(record["supporting_spans"], list)
            self.assertTrue(
                record["group_id"] is None
                or (isinstance(record["group_id"], str) and record["group_id"])
            )
            for span_record in record["supporting_spans"]:
                self.assertEqual(set(span_record), _SPAN_FIELDS)

        files = fixture["content_manifest"]["files"]
        self.assertEqual(len(files), expected_files)

        # Content resolution is structural: exact bytes, UTF-8, SHA-256, byte length.
        file_by_id: dict[str, dict] = {}
        submission_files: dict[str, list[dict]] = {}
        for entry in files:
            self.assertEqual(set(entry), _CONTENT_FIELDS, entry.get("path"))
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
    """Real answer content in the unified new fixture format, with human-confirmed labels."""

    ARTIFACTS = {
        "adjudications.json",
        "companion_metadata.json",
        "content_manifest.json",
        "exchange.json",
    }

    @classmethod
    def setUpClass(cls) -> None:
        cls.fixture = _load_fixture("real-samples-v1")
        cls.root = cls.fixture["root"]
        cls.manifest = cls.fixture["manifest"]
        cls.files = {
            entry["file_id"]: entry for entry in cls.fixture["content_manifest"]["files"]
        }

    def test_real_fixture_is_strict_new_format_only(self) -> None:
        root = self.root
        manifest = self.manifest
        self.assertEqual(list(manifest), _MANIFEST_FIELDS)
        self.assertEqual(manifest["schema_version"], "2")
        self.assertEqual(manifest["fixture_version"], "2.0.0")
        self.assertEqual(manifest["ontology_version"], "homework-ontology/1")
        self.assertEqual(list(manifest["artifact_sha256"]), sorted(self.ARTIFACTS))
        for name in sorted(self.ARTIFACTS):
            raw = (root / name).read_bytes()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), manifest["artifact_sha256"][name], name)

        # The new fixture has only new-format JSON artifacts and sliced content.
        actual = {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_file()}
        allowed = self.ARTIFACTS | {"manifest.json"} | {entry["path"] for entry in self.files.values()}
        self.assertEqual(actual, allowed)
        directories = {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_dir()}
        self.assertEqual(directories, {"content"} | {path.rsplit("/", 1)[0] for path in allowed if path.startswith("content/")})
        self.assertFalse((root / "source").exists())
        self.assertFalse((root / "strata.json").exists())
        self.assertFalse((root / "README.md").exists())
        for forbidden in ("annotations.json", "split_proof.json", "digests.json", "source/original-answer.txt", "source/comparison-answer.txt"):
            self.assertFalse((root / forbidden).exists())

        self.assertEqual(list(self.fixture["exchange"]), ["examples"])
        self.assertEqual(len(self.fixture["adjudications"]), 19)
        for record in self.fixture["raw_meta"].values():
            self.assertEqual(set(record), _COMPANION_FIELDS)
            self.assertIs(record["synthetic"], False)
        for adjudication_id, record in self.fixture["adjudications"].items():
            self.assertEqual(set(record), _ADJUDICATION_FIELDS, adjudication_id)
            self.assertEqual(record["adjudication_id"], adjudication_id)
            self.assertEqual(record["definition_version"], manifest["ontology_version"])
            self.assertIsNone(record["group_id"])
            self.assertIn("ai-assisted initial comparison", record["rationale"].lower())
            self.assertIn("human adjudicator majunshiwoer reviewed and confirmed", record["rationale"])
        # Old manifest/schema fields and source-snapshot claims must not be present.
        for obsolete in ("generation_provenance", "annotation_provenance", "source_provenance", "usage_restrictions", "counts", "similarity_analysis", "status", "real_content", "synthetic"):
            self.assertNotIn(obsolete, manifest)

    def test_real_fixture_contains_nineteen_pairs_and_byte_exact_content(self) -> None:
        root = self.root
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
            self.assertEqual(example.left_id.split("-")[1], example.right_id.split("-")[1])
            self.assertEqual(example.left_id.split("-")[2], example.right_id.split("-")[2])
            self.assertTrue(example.source_group_id.startswith("real-group-"))
        for entry in self.files.values():
            raw = (root / entry["path"]).read_bytes()
            self.assertEqual(len(raw), entry["byte_length"])
            self.assertEqual(hashlib.sha256(raw).hexdigest(), entry["content_sha256"])
            raw.decode("utf-8")
            self.assertFalse(entry["synthetic"])
            self.assertEqual(entry["language"], "zh-CN")
            self.assertEqual(entry["path"].split("/")[1], entry["submission_id"])
            if entry["media_type"] == "text":
                self.assertTrue(entry["path"].endswith(".txt"))
            else:
                self.assertEqual(entry["media_type"], "code")
                self.assertTrue(entry["path"].endswith(".cpp"))
            if entry["submission_id"].startswith("cmp-"):
                self.assertIn(b"\r\n", raw)
                self.assertEqual(raw.count(b"\n"), raw.count(b"\r\n"))
            else:
                self.assertNotIn(b"\r\n", raw)
        self.assertEqual(Counter(entry["media_type"] for entry in self.files.values()), {"text": 12, "code": 14})
        self.assertEqual(len({entry["submission_id"] for entry in self.files.values()}), 26)
        # Canonical extracted answer bytes stay pinned through the content manifest hashes.
        self.assertEqual(
            self.files["real-file-001"]["content_sha256"],
            "ceffcd72cfed1d3c8b7915d364b47d641deb9edb63b0caba6d5120eebaf4ebb4",
        )
        self.assertEqual(self.files["real-file-026"]["content_sha256"], "b2e183afd1670c2c3467f1115cf485d22c4103084b0a4e896ac8af48587d276b")

    def test_real_fixture_labels_spans_and_annotations_resolve(self) -> None:
        root = self.root
        annotations = self.fixture["adjudications"]
        self.assertEqual(set(annotations), {record["adjudication_id"] for record in self.fixture["raw_meta"].values()})
        for example in self.fixture["examples"]:
            annotation = annotations[self.fixture["companion"][example.example_id].adjudication_id]
            self.assertEqual([span["side"] for span in annotation["supporting_spans"]], ["left", "right"])
            for side, submission_id in (("left", example.left_id), ("right", example.right_id)):
                span = next(s for s in annotation["supporting_spans"] if s["side"] == side)
                entry = self.files[span["file_id"]]
                self.assertEqual(set(span), _SPAN_FIELDS)
                self.assertEqual(entry["submission_id"], submission_id)
                raw = (root / entry["path"]).read_bytes()
                self.assertEqual(span["content_sha256"], entry["content_sha256"])
                self.assertEqual(span["start_byte"], 0)
                self.assertEqual(span["end_byte"], len(raw))
                raw[span["start_byte"] : span["end_byte"]].decode("utf-8")
            hard = self.fixture["companion"][example.example_id].hard_negative_class
            if example.label == Label.SHARED_SOURCE_NEGATIVE:
                self.assertEqual(hard, HardNegativeClass.COMMON_LIBRARY_OR_BOILERPLATE)
                self.assertTrue(example.right_id.startswith("cmp-q2-"))
                self.assertIn("hard class CommonLibraryOrBoilerplate", annotation["rationale"])
            else:
                self.assertIsNone(hard)
                self.assertNotIn("hard class ", annotation["rationale"])
        self.assertEqual({example.left_id for example in self.fixture["examples"]}, {f"ref-q{i}-{j}" for i in (1, 2) for j in range(1, (4 if i == 1 else 5))})


if __name__ == "__main__":
    unittest.main()
