"""Focused tests for development_subset package ingestion and safe training path."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

from _markdown_free import run_markdown_free
from homework_model import (
    CALIBRATION_REPORT_SCHEMA,
    ArtifactError,
    PackageError,
    PilotPackageResolver,
    TrainingConfig,
    TrainingError,
    load_verified_calibration,
)
from homework_model._canonical import canonical_json, sha256_hex
from homework_model.debug import write_artifacts
from homework_model.development_package import build_development_artifacts, load_development_subset
from homework_model.handoff import verify_frozen_package
from homework_model.scoring import V1_FEATURE_NAMES, V1_FEATURE_SCHEMA_VERSION, V1_MISSINGNESS_RULE
from test_pilot_package import build_package, refresh_digests, reseal_package, write_json

_STRATUM = {
    "modality": "text",
    "language": "en",
    "length_regime": "medium",
    "cohort_size_regime": "small",
    "group_size_regime": "large",
    "assignment_family": None,
}
_DEFAULT_ROWS = (
    ("cchkp", "sub-f1", "sub-f2", "copying_positive", "calibration", "g-c1"),
    ("cchkn", "sub-f3", "sub-f4", "unrelated_negative", "calibration", "g-c2"),
    ("cfitn", "sub-f5", "sub-f6", "unrelated_negative", "calibration", "g-c3"),
    ("cfitp", "sub-f7", "sub-f8", "copying_positive", "calibration", "g-c4"),
    ("tneg", "sub-f9", "sub-f10", "unrelated_negative", "train", "g-t1"),
    ("tpos", "sub-f11", "sub-f12", "copying_positive", "train", "g-t2"),
)
_DEFAULT_GROUPS = {row[0]: row[5] for row in _DEFAULT_ROWS}


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _fnv1a64(data: bytes) -> int:
    value = 0xCBF29CE484222325
    for byte in data:
        value ^= byte
        value = (value * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return value


def _component_id(members: set[str]) -> str:
    ordered = sorted(members, key=lambda item: item.encode("utf-8"))
    payload = "homework-datasets/component-id/v1\n" + "".join(
        f"{len(item.encode('utf-8'))}:{item}\n" for item in ordered
    )
    return "component-" + _sha(payload.encode("utf-8"))


def _component_sort_key(
    members: frozenset[str],
    groups_by_eid: dict[str, str],
    seed: str,
) -> tuple[int, str, str]:
    ordered = sorted(members, key=lambda item: item.encode("utf-8"))
    component_key = "".join(
        f"{len(item.encode('utf-8'))}:{item}|" for item in ordered
    )
    hashed = (
        b"homework-datasets/split/components/v1"
        + b"\x00"
        + b"grouped-split/1"
        + b"\xff"
        + seed.encode("utf-8")
        + b"\xfe"
        + component_key.encode("utf-8")
    )
    return (
        _fnv1a64(hashed),
        min(groups_by_eid[item] for item in ordered),
        ordered[0],
    )


def _find_default_seed() -> str:
    calibration_ids = ("cchkp", "cchkn", "cfitn", "cfitp")
    for number in range(1000):
        seed = str(number)
        order = sorted(
            calibration_ids,
            key=lambda eid: _component_sort_key(frozenset({eid}), _DEFAULT_GROUPS, seed),
        )
        if set(order[:2]) == {"cfitn", "cfitp"}:
            return seed
    raise AssertionError("no deterministic seed preserves balanced default calibration parts")


_DEFAULT_SEED = _find_default_seed()


def _balanced_calibration_seed(
    rows: list[tuple[str, str, str, str, str, str]],
    *,
    excluded_ids: frozenset[str] = frozenset(),
) -> str:
    """Find a seed whose usable calibration rows keep both classes in both parts."""
    groups = {row[0]: row[5] for row in rows}
    labels = {row[0]: row[3] for row in rows if row[4] == "calibration"}
    calibration_ids = tuple(sorted(labels, key=lambda item: item.encode("utf-8")))
    required = {"copying_positive", "unrelated_negative"}
    for number in range(2000):
        seed = str(number)
        order = sorted(
            calibration_ids,
            key=lambda eid: _component_sort_key(frozenset({eid}), groups, seed),
        )
        fit_count = (len(order) + 1) // 2
        fit_labels = {labels[eid] for eid in order[:fit_count] if eid not in excluded_ids}
        check_labels = {labels[eid] for eid in order[fit_count:] if eid not in excluded_ids}
        if fit_labels >= required and check_labels >= required:
            return seed
    raise AssertionError("no seed keeps both classes in fit and check calibration parts")


def _repeat_token(token: str) -> bytes:
    return (" ".join([token] * 10) + "\n").encode("utf-8")


def _file_contents(
    rows: list[tuple[str, str, str, str, str, str]],
) -> dict[str, bytes]:
    contents: dict[str, bytes] = {}
    for example_id, left_id, right_id, label, _split, _group in sorted(
        rows, key=lambda row: row[0].encode("utf-8")
    ):
        contents.setdefault(left_id, _repeat_token(f"{example_id}xyz"))
        if label == "copying_positive" or label in (
            "shared_source_negative",
            "permitted_collaboration_negative",
        ):
            right_token = f"{example_id}xyw"
        else:
            right_token = f"{example_id[::-1]}qrs"
        contents.setdefault(right_id, _repeat_token(right_token))
    return contents


class _DisjointSet:
    def __init__(self, items: list[str]) -> None:
        self._parent = {item: item for item in items}

    def find(self, item: str) -> str:
        while self._parent[item] != item:
            self._parent[item] = self._parent[self._parent[item]]
            item = self._parent[item]
        return item

    def union(self, left: str, right: str) -> None:
        left_root, right_root = self.find(left), self.find(right)
        if left_root != right_root:
            self._parent[right_root] = left_root


def _leakage_components(
    rows: list[tuple[str, str, str, str, str, str]],
    manifest: dict[str, Any],
) -> dict[str, frozenset[str]]:
    submissions = {entry["submission_id"]: entry for entry in manifest["submissions"]}
    files = {
        submission_id: entry["files"][0]
        for submission_id, entry in submissions.items()
    }
    dsu = _DisjointSet([row[0] for row in rows])
    first_by_submission: dict[str, str] = {}
    first_by_group: dict[str, str] = {}
    first_by_hash: dict[str, str] = {}
    first_by_author: dict[str, str] = {}
    for row in rows:
        example_id, left_id, right_id, _label, _split, group = row
        for submission_id in (left_id, right_id):
            if submission_id in first_by_submission:
                dsu.union(first_by_submission[submission_id], example_id)
            else:
                first_by_submission[submission_id] = example_id
            file_hash = files[submission_id]["content_sha256"]
            if file_hash in first_by_hash:
                dsu.union(first_by_hash[file_hash], example_id)
            else:
                first_by_hash[file_hash] = example_id
            author = submissions[submission_id].get("author_key")
            if author:
                if author in first_by_author:
                    dsu.union(first_by_author[author], example_id)
                else:
                    first_by_author[author] = example_id
        if group in first_by_group:
            dsu.union(first_by_group[group], example_id)
        else:
            first_by_group[group] = example_id
    grouped: dict[str, set[str]] = {}
    for row in rows:
        grouped.setdefault(dsu.find(row[0]), set()).add(row[0])
    return {
        example_id: frozenset(grouped[dsu.find(example_id)])
        for example_id in (row[0] for row in rows)
    }


def _annotation_record(
    row: tuple[str, str, str, str, str, str],
    files_by_submission: dict[str, dict[str, Any]],
    ontology_version: str,
) -> dict[str, Any]:
    example_id, left_id, right_id, label, _split, _group = row
    spans = []
    for side, submission_id in (("left", left_id), ("right", right_id)):
        file_entry = files_by_submission[submission_id]
        spans.append(
            {
                "side": side,
                "file_id": file_entry["file_id"],
                "content_sha256": file_entry["content_sha256"],
                "start_byte": 0,
                "end_byte": file_entry["byte_length"],
            }
        )
    spans.sort(
        key=lambda item: (
            item["side"],
            item["file_id"],
            item["start_byte"],
            item["end_byte"],
        )
    )
    return {
        "adjudication_id": f"adj-{example_id}",
        "left_id": left_id,
        "right_id": right_id,
        "group_id": None,
        "label": label,
        "hard_negative_class": None,
        "definition_version": ontology_version,
        "rationale": f"Synthetic unit rationale for {example_id}.",
        "supporting_spans": spans,
    }


def build_development_subset_package(
    root: Path,
    *,
    rows: list[tuple[str, str, str, str, str, str]] | None = None,
    parts: dict[str, str] | None = None,
    seed: str | None = None,
    author_keys: dict[str, str] | None = None,
    file_contents: dict[str, bytes] | None = None,
) -> Path:
    rows = list(rows if rows is not None else _DEFAULT_ROWS)
    referenced = sorted({sub for row in rows for sub in (row[1], row[2])})
    contents = _file_contents(rows)
    if file_contents:
        contents.update(file_contents)
    files = {
        submission_id.removeprefix("sub-"): contents[submission_id]
        for submission_id in referenced
    }
    build_package(root, files=files, author_keys=author_keys)
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    ontology_version = manifest["ontology_version"]
    package_version = manifest["package_version"]
    submissions = {
        entry["submission_id"]: entry for entry in manifest["submissions"]
    }
    files_by_submission = {
        submission_id: entry["files"][0]
        for submission_id, entry in submissions.items()
    }
    ordered_rows = sorted(rows, key=lambda row: row[0].encode("utf-8"))
    components = _leakage_components(ordered_rows, manifest)
    component_ids = {
        example_id: _component_id(set(members))
        for example_id, members in components.items()
    }
    splits = {row[0]: row[4] for row in ordered_rows}
    groups_by_eid = {row[0]: row[5] for row in ordered_rows}
    if seed is None:
        seed = _DEFAULT_SEED if rows == list(_DEFAULT_ROWS) else "7"
    if parts is None:
        calibration_components = sorted(
            {
                members
                for example_id, members in components.items()
                if splits[example_id] == "calibration"
            },
            key=lambda members: _component_sort_key(members, groups_by_eid, seed),
        )
        fit_count = (len(calibration_components) + 1) // 2
        parts = {}
        for index, members in enumerate(calibration_components):
            part = "fit" if index < fit_count else "check"
            for example_id in members:
                parts[example_id] = part
    companion: dict[str, Any] = {}
    annotations: dict[str, Any] = {}
    content_entries: list[dict[str, Any]] = []
    exchange_rows: list[dict[str, Any]] = []
    for row in ordered_rows:
        example_id, left_id, right_id, label, split, group = row
        companion[example_id] = {
            "hard_negative_class": None,
            "synthetic": split == "train",
            "adjudication_id": f"adj-{example_id}",
            "component_id": component_ids[example_id],
            "leakage_units": [],
            "stratum": dict(_STRATUM),
            "calibration_part": parts[example_id] if split == "calibration" else None,
        }
        annotations[f"adj-{example_id}"] = _annotation_record(
            row, files_by_submission, ontology_version
        )
        exchange_rows.append(
            {
                "example_id": example_id,
                "left_id": left_id,
                "right_id": right_id,
                "label": label,
                "split": split,
                "source_group_id": group,
            }
        )
        for side, submission_id in (("left", left_id), ("right", right_id)):
            file_entry = files_by_submission[submission_id]
            content_entries.append(
                {
                    "example_id": example_id,
                    "side": side,
                    "file_id": file_entry["file_id"],
                    "cohort_id": submissions[submission_id]["cohort_id"],
                    "content_sha256": file_entry["content_sha256"],
                    "byte_length": file_entry["byte_length"],
                }
            )
    content_entries.sort(
        key=lambda entry: (entry["example_id"], entry["side"], entry["file_id"])
    )
    exchange_bytes = write_json(root, "exchange.json", {"examples": exchange_rows})
    companion_bytes = write_json(root, "companion_metadata.json", companion)
    annotations_bytes = write_json(
        root,
        "annotations.json",
        {
            "schema_version": "1",
            "ontology_version": ontology_version,
            "annotations": {key: annotations[key] for key in sorted(annotations)},
            "conflict_resolutions": [],
        },
    )
    content_bytes = write_json(root, "content_manifest.json", {"entries": content_entries})
    split_proof = {
        "policy_version": "grouped-split/1",
        "seed": seed,
        "ontology_version": ontology_version,
        "near_duplicate_version": "homework-datasets/near-duplicate/v1",
        "held_out_unit_kind": None,
        "immutable_version": f"split-proof/{package_version}",
        "package_kind": "development_subset",
        "exchange_sha256": _sha(exchange_bytes),
        "metadata_sha256": _sha(companion_bytes),
        "adjudication_sha256": _sha(annotations_bytes),
        "content_manifest_sha256": _sha(content_bytes),
        "source_package_sha256": _sha(b"synthetic-full-package"),
        "source_split_proof_sha256": _sha(b"synthetic-full-split-proof"),
    }
    write_json(root, "split_proof.json", split_proof)
    refresh_digests(root)
    return root


def _read_json(root: Path, name: str) -> Any:
    return json.loads((root / name).read_text(encoding="utf-8"))


class DevelopmentPackageTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_development_subset_package(Path(self._temp.name))

    def tearDown(self) -> None:
        self._temp.cleanup()

    def _fresh(self, name: str) -> Path:
        return build_development_subset_package(Path(self._temp.name) / name)

    def _mutate_package(self, name: str, filename: str, mutate) -> Path:
        root = self._fresh(name)
        value = _read_json(root, filename)
        mutate(value)
        write_json(root, filename, value)
        reseal_package(root)
        return root

    def test_loads_only_train_and_calibration_rows_and_metadata(self) -> None:
        package = load_development_subset(self.root)
        self.assertEqual(package.package_id, "synthetic-unit-package")
        self.assertEqual({example.split.value for example in package.examples}, {"train", "calibration"})
        self.assertEqual(len(package.examples), 6)
        self.assertEqual(package.calibration_parts["cfitp"], "fit")
        self.assertEqual(package.calibration_parts["cfitn"], "fit")
        self.assertEqual(package.calibration_parts["cchkp"], "check")
        self.assertEqual(package.calibration_parts["cchkn"], "check")
        self.assertEqual(package.companion_metadata["tpos"].component_id, _component_id({"tpos"}))
        self.assertEqual(package.companion_metadata["cchkp"].component_id, _component_id({"cchkp"}))
        self.assertEqual(package.strata["tpos"]["modality"], "text")
        self.assertEqual(package.strata["tpos"]["length"], "medium")
        self.assertEqual(package.strata["tpos"]["cohort_size"], "small")
        self.assertEqual(package.strata["tpos"]["group_size"], "large")
        self.assertNotIn("length_regime", package.strata["tpos"])
        self.assertNotIn("cohort_size_regime", package.strata["tpos"])
        self.assertIn("sub-f1", package.documents)
        self.assertEqual(package.split_proof["package_kind"], "development_subset")
        self.assertIsNone(package.split_proof["held_out_unit_kind"])
        self.assertNotIn("held_out_example_ids", package.split_proof)
        self.assertEqual(set(package.split_proof), {
            "policy_version",
            "seed",
            "ontology_version",
            "near_duplicate_version",
            "held_out_unit_kind",
            "immutable_version",
            "package_kind",
            "exchange_sha256",
            "metadata_sha256",
            "adjudication_sha256",
            "content_manifest_sha256",
            "source_package_sha256",
            "source_split_proof_sha256",
        })

    def test_accepts_valid_supplemental_leakage_units(self) -> None:
        root = self._mutate_package(
            "supplemental",
            "companion_metadata.json",
            lambda companion: companion["cchkp"].update(
                leakage_units=[{"kind": "Author", "id": "supplemental-author"}]
            ),
        )
        package = load_development_subset(root)
        self.assertEqual(package.companion_metadata["cchkp"].component_id, _component_id({"cchkp"}))

    def test_recomputes_component_ids_from_author_key_grouping(self) -> None:
        root = build_development_subset_package(
            Path(self._temp.name) / "author_grouping",
            author_keys={"f9": "shared-author", "f11": "shared-author"},
        )
        package = load_development_subset(root)
        merged = _component_id({"tneg", "tpos"})
        self.assertEqual(package.companion_metadata["tpos"].component_id, merged)
        self.assertEqual(package.companion_metadata["tneg"].component_id, merged)
        self.assertNotEqual(merged, _component_id({"tpos"}))

    def test_recomputes_component_ids_from_shared_supplemental_units(self) -> None:
        root = self._fresh("shared_units")
        companion = _read_json(root, "companion_metadata.json")
        merged = _component_id({"tneg", "tpos"})
        for example_id in ("tneg", "tpos"):
            companion[example_id]["leakage_units"] = [
                {"kind": "CopyingCluster", "id": "shared-cluster"}
            ]
            companion[example_id]["component_id"] = merged
        write_json(root, "companion_metadata.json", companion)
        reseal_package(root)
        package = load_development_subset(root)
        self.assertEqual(package.companion_metadata["tpos"].component_id, merged)
        self.assertEqual(package.companion_metadata["tneg"].component_id, merged)

    def test_rejects_test_rows_before_content_reads(self) -> None:
        root = self._fresh("test_row")
        exchange = _read_json(root, "exchange.json")
        for row in exchange["examples"]:
            if row["example_id"] == "tpos":
                row["split"] = "test"
        write_json(root, "exchange.json", exchange)
        reseal_package(root)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "test_split_not_allowed")

    def test_rejects_test_content_reference_before_content_reads(self) -> None:
        root = self._fresh("test_content")
        manifest = _read_json(root, "manifest.json")
        first_file = manifest["submissions"][0]["files"][0]
        content = _read_json(root, "content_manifest.json")
        content["entries"].append(
            {
                "example_id": "test-only",
                "side": "left",
                "file_id": first_file["file_id"],
                "cohort_id": manifest["submissions"][0]["cohort_id"],
                "content_sha256": first_file["content_sha256"],
                "byte_length": first_file["byte_length"],
            }
        )
        content["entries"].sort(
            key=lambda entry: (entry["example_id"], entry["side"], entry["file_id"])
        )
        write_json(root, "content_manifest.json", content)
        reseal_package(root)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "test_split_not_allowed")

    def test_rejects_held_out_trigger_ids_before_content_reads(self) -> None:
        root = self._fresh("held_out")
        split_proof = _read_json(root, "split_proof.json")
        split_proof["held_out_example_ids"] = None
        write_json(root, "split_proof.json", split_proof)
        refresh_digests(root)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "test_split_not_allowed")

    def test_rejects_full_package_before_content_reads(self) -> None:
        root = self._fresh("full_kind")
        manifest = _read_json(root, "manifest.json")
        manifest["schema_version"] = "3"
        manifest["package_kind"] = "full"
        write_json(root, "manifest.json", manifest)
        refresh_digests(root)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "not_development_subset")

    def test_rejects_unreferenced_companion_key_before_content_reads(self) -> None:
        def mutate(companion: dict[str, Any]) -> None:
            entry = dict(companion["tpos"])
            companion["test-hidden"] = entry
            ordered = {key: companion[key] for key in sorted(companion)}
            companion.clear()
            companion.update(ordered)

        root = self._mutate_package("foreign_companion", "companion_metadata.json", mutate)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "test_split_not_allowed")

    def test_rejects_strict_proof_fields(self) -> None:
        def set_and_refresh(name: str, mutate) -> Path:
            root = self._fresh(name)
            split_proof = _read_json(root, "split_proof.json")
            mutate(split_proof)
            write_json(root, "split_proof.json", split_proof)
            refresh_digests(root)
            return root

        cases = [
            (lambda proof: proof.update(calibration_check_component_ids=[]), "invalid_split_proof"),
            (lambda proof: proof.update(counts_by_split={"train": 2}), "invalid_split_proof"),
            (lambda proof: proof.pop("source_split_proof_sha256"), "invalid_split_proof"),
            (lambda proof: proof.update(policy_version="grouped-split/2"), "invalid_split_proof"),
            (lambda proof: proof.update(ontology_version="homework-ontology/2"), "invalid_split_proof"),
            (lambda proof: proof.update(near_duplicate_version="other/v1"), "invalid_split_proof"),
            (lambda proof: proof.update(immutable_version="split-proof/9.9.9"), "invalid_split_proof"),
            (lambda proof: proof.update(package_kind="full"), "invalid_split_proof"),
            (lambda proof: proof.update(held_out_unit_kind="Other"), "invalid_split_proof"),
            (lambda proof: proof.update(seed=""), "invalid_split_proof"),
            (lambda proof: proof.update(seed=7), "invalid_split_proof"),
            (lambda proof: proof.update(source_package_sha256=None), "invalid_split_proof"),
            (lambda proof: proof.update(source_split_proof_sha256="0" * 63), "invalid_split_proof"),
            (lambda proof: proof.update(exchange_sha256="0" * 64), "digest_mismatch"),
        ]
        for index, (mutate, code) in enumerate(cases):
            with self.subTest(index=index):
                root = set_and_refresh(f"proof_{index}", mutate)
                with self.assertRaises(PackageError) as context:
                    load_development_subset(root)
                self.assertEqual(context.exception.code, code)

    def test_rejects_stale_split_proof_artifact_digest(self) -> None:
        root = self._fresh("stale_exchange")
        exchange = _read_json(root, "exchange.json")
        exchange["examples"][0]["source_group_id"] = "g-changed"
        write_json(root, "exchange.json", exchange)
        refresh_digests(root)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "digest_mismatch")

    def test_rejects_strict_companion_and_leakage_unit_fields(self) -> None:
        cases = [
            (lambda companion: companion.pop("tpos"), "missing_companion_metadata"),
            (lambda companion: companion["cchkp"].update(generation_provenance={}), "invalid_companion_metadata"),
            (lambda companion: companion["cchkp"].pop("leakage_units"), "invalid_companion_metadata"),
            (lambda companion: companion["cchkp"].pop("component_id"), "invalid_companion_metadata"),
            (lambda companion: companion["cchkp"].update(component_id=None), "missing_component_id"),
            (lambda companion: companion["cchkp"].update(component_id=""), "missing_component_id"),
            (lambda companion: companion["cchkp"].update(leakage_units=None), "invalid_leakage_units"),
            (
                lambda companion: companion["cchkp"].update(
                    leakage_units=[{"kind": "NearDuplicateCluster", "id": "x"}]
                ),
                "invalid_leakage_units",
            ),
            (
                lambda companion: companion["cchkp"].update(
                    leakage_units=[
                        {"kind": "Author", "id": "b"},
                        {"kind": "Author", "id": "a"},
                    ]
                ),
                "invalid_leakage_units",
            ),
            (
                lambda companion: companion["cchkp"].update(
                    leakage_units=[
                        {"kind": "Author", "id": "a"},
                        {"kind": "Author", "id": "a"},
                    ]
                ),
                "invalid_leakage_units",
            ),
            (
                lambda companion: companion["cchkp"].update(
                    leakage_units=[{"kind": "Other", "id": "a"}]
                ),
                "invalid_leakage_units",
            ),
            (
                lambda companion: companion["cchkp"].update(
                    leakage_units=[{"kind": "Author"}]
                ),
                "invalid_leakage_units",
            ),
            (lambda companion: companion["cchkp"]["stratum"].pop("modality"), "invalid_strata"),
            (
                lambda companion: companion["tpos"].update(calibration_part="fit"),
                "invalid_calibration_partition",
            ),
            (
                lambda companion: companion["cchkp"].update(calibration_part=None),
                "invalid_calibration_partition",
            ),
        ]
        for index, (mutate, code) in enumerate(cases):
            with self.subTest(index=index, code=code):
                root = self._mutate_package(
                    f"companion_{index}", "companion_metadata.json", mutate
                )
                with self.assertRaises(PackageError) as context:
                    load_development_subset(root)
                self.assertEqual(context.exception.code, code)

    def test_rejects_removed_annotation_and_conflict_fields(self) -> None:
        cases = [
            (
                lambda data: data["annotations"]["adj-cchkp"].update(adjudicator="x"),
                "invalid_annotations",
            ),
            (
                lambda data: data["annotations"]["adj-cchkp"].update(adjudicated_on="2026-12-21"),
                "invalid_annotations",
            ),
            (
                lambda data: data["annotations"]["adj-cchkp"].update(label="unrelated_negative"),
                "invalid_annotations",
            ),
            (
                lambda data: data["annotations"]["adj-cchkp"]["supporting_spans"][0].update(
                    content_sha256="0" * 64
                ),
                "invalid_annotations",
            ),
            (
                lambda data: data["annotations"].pop("adj-cchkp"),
                "invalid_annotations",
            ),
            (
                lambda data: data.update(
                    conflict_resolutions=[
                        {
                            "conflict_key": "pair:sub-f1:sub-f2",
                            "prior_adjudication_ids": ["adj-cchkn", "adj-cchkp"],
                            "resolved_adjudication_id": "adj-cchkp",
                            "resolved_label": "copying_positive",
                            "definition_version": "homework-ontology/1",
                            "rationale": "Synthetic conflict resolution rationale.",
                            "resolved_on": "2026-12-21",
                        }
                    ]
                ),
                "invalid_conflict_history",
            ),
        ]
        for index, (mutate, code) in enumerate(cases):
            with self.subTest(index=index, code=code):
                root = self._mutate_package(f"annotation_{index}", "annotations.json", mutate)
                with self.assertRaises(PackageError) as context:
                    load_development_subset(root)
                self.assertEqual(context.exception.code, code)

    def test_rejects_content_manifest_gaps_duplicates_and_conflicts(self) -> None:
        cases = [
            (
                lambda content: content["entries"].pop(0),
                "missing_content_manifest_entry",
            ),
            (
                lambda content: content["entries"].append(dict(content["entries"][-1])),
                "duplicate_content_manifest_entry",
            ),
            (
                lambda content: content["entries"][0].update(content_sha256="0" * 64),
                "digest_mismatch",
            ),
            (
                lambda content: content.update(extra=True),
                "malformed_package",
            ),
        ]
        for index, (mutate, code) in enumerate(cases):
            with self.subTest(index=index, code=code):
                root = self._mutate_package(f"content_{index}", "content_manifest.json", mutate)
                with self.assertRaises(PackageError) as context:
                    load_development_subset(root)
                self.assertEqual(context.exception.code, code)

    def test_rejects_component_id_mismatch(self) -> None:
        root = self._mutate_package(
            "component_mismatch",
            "companion_metadata.json",
            lambda companion: companion["cchkp"].update(component_id="component-" + "0" * 64),
        )
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "component_id_mismatch")

    def test_rejects_stored_component_crossing_train_calibration_before_content(self) -> None:
        root = self._fresh("stored_crossing")

        def mutate(companion: dict[str, Any]) -> None:
            companion["tneg"]["component_id"] = companion["cchkp"]["component_id"]

        root = self._mutate_package("stored_crossing2", "companion_metadata.json", mutate)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before stored component check"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "split_leakage")

    def test_rejects_calibration_fit_check_component_crossing(self) -> None:
        rows = [list(row) for row in _DEFAULT_ROWS]
        rows[0][1] = "sub-f7"  # cchkp shares sub-f7 with cfitp, merging fit and check.
        rows[0][2] = "sub-f2"
        root = build_development_subset_package(
            Path(self._temp.name) / "cross_rows",
            rows=[tuple(row) for row in rows],
            parts={
                "cchkp": "check",
                "cchkn": "check",
                "cfitn": "fit",
                "cfitp": "fit",
            },
        )
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before stored component check"),
        ):
            with self.assertRaises(PackageError) as context:
                load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_crossing")

    def test_rejects_calibration_partition_mismatch(self) -> None:
        root = self._mutate_package(
            "wrong_part",
            "companion_metadata.json",
            lambda companion: companion["cchkp"].update(calibration_part="fit"),
        )
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "calibration_partition_mismatch")

    def test_rejects_synthetic_calibration_row(self) -> None:
        root = self._mutate_package(
            "synthetic_calibration",
            "companion_metadata.json",
            lambda companion: companion["cchkp"].update(synthetic=True),
        )
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "split_leakage")

    def test_rejects_superseded_live_row_with_conflict_resolution(self) -> None:
        rows = (
            ("e1", "sub-f1", "sub-f2", "copying_positive", "train", "g-s1"),
            ("e2", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-s2"),
        )
        root = build_development_subset_package(
            Path(self._temp.name) / "superseded", rows=rows
        )
        annotations = _read_json(root, "annotations.json")
        base_positive = annotations["annotations"]["adj-e1"]
        base_negative = annotations["annotations"]["adj-e2"]

        def record(source: dict[str, Any], adjudication_id: str, rationale: str) -> dict[str, Any]:
            copied = json.loads(json.dumps(source))
            copied["adjudication_id"] = adjudication_id
            copied["rationale"] = rationale
            return copied

        annotations["annotations"] = {
            "adj-prior-neg": record(base_negative, "adj-prior-neg", "Prior negative rationale."),
            "adj-prior-pos": record(base_positive, "adj-prior-pos", "Prior positive rationale."),
            "adj-resolved": record(base_positive, "adj-resolved", "Resolved synthetic pair rationale."),
        }
        annotations["conflict_resolutions"] = [
            {
                "conflict_key": "pair:sub-f1|sub-f2",
                "prior_adjudication_ids": ["adj-prior-neg", "adj-prior-pos"],
                "resolved_adjudication_id": "adj-resolved",
                "resolved_label": "copying_positive",
                "definition_version": "homework-ontology/1",
                "rationale": "Resolved synthetic pair rationale.",
            }
        ]
        write_json(root, "annotations.json", annotations)
        companion = _read_json(root, "companion_metadata.json")
        companion["e1"]["adjudication_id"] = "adj-resolved"
        companion["e2"]["adjudication_id"] = "adj-prior-neg"
        write_json(root, "companion_metadata.json", companion)
        reseal_package(root)
        with self.assertRaises(PackageError) as context:
            load_development_subset(root)
        self.assertEqual(context.exception.code, "invalid_conflict_history")

    def test_near_duplicate_replay_uses_frozen_unicode_tables(self) -> None:
        rows = (
            ("n1", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-u1"),
            ("n2", "sub-f3", "sub-f4", "unrelated_negative", "train", "g-u2"),
        )
        contents = {
            "sub-f1": (chr(0x1E030) * 20 + "\n").encode("utf-8"),
            "sub-f2": b"distinct second file for the first near-duplicate example\n",
            "sub-f3": (chr(0x0430) * 20 + "\n").encode("utf-8"),
            "sub-f4": b"distinct fourth file for the second near-duplicate example\n",
        }
        root = build_development_subset_package(
            Path(self._temp.name) / "unicode",
            rows=rows,
            file_contents=contents,
        )
        merged = _component_id({"n1", "n2"})
        companion = _read_json(root, "companion_metadata.json")
        companion["n1"]["component_id"] = merged
        companion["n2"]["component_id"] = merged
        write_json(root, "companion_metadata.json", companion)
        reseal_package(root)
        package = load_development_subset(root)
        self.assertEqual(package.companion_metadata["n1"].component_id, merged)
        self.assertEqual(package.companion_metadata["n2"].component_id, merged)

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
                (lambda entry: entry.update(file="../escape.json"), "invalid_artifact_path"),
            ]
            for mutate, code in cases:
                with self.subTest(code=code):
                    write_artifacts(built, out)
                    mutate_manifest(mutate)
                    with self.assertRaises(ArtifactError) as context:
                        verify_frozen_package(out)
                    self.assertEqual(context.exception.code, code)

    def test_development_export_does_not_read_markdown(self) -> None:
        result = run_markdown_free(
            """
import io
import tempfile
from contextlib import redirect_stdout
from pathlib import Path
from homework_model.debug import main as debug_main
from homework_model.handoff import verify_frozen_package

with tempfile.TemporaryDirectory() as directory:
    out = Path(directory) / "artifacts"
    output = io.StringIO()
    with redirect_stdout(output):
        code = debug_main(
            [
                "train-development-package",
                "--package",
                sys.argv[1],
                "--artifacts",
                str(out),
            ]
        )
    if code != 0:
        raise AssertionError("development export failed: " + output.getvalue())
    cli_result = json.loads(output.getvalue())
    if not cli_result.get("ok"):
        raise AssertionError("development export was not ok: " + output.getvalue())
    manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
    expected_files = {
        "encoder.json",
        "scorer.json",
        "calibrator.json",
        "calibration_report.json",
        "manifest.json",
    }
    actual_files = {path.name for path in out.iterdir()}
    if actual_files != expected_files:
        raise AssertionError("unexpected exported files: " + str(sorted(actual_files)))
    if "protocol_sha256" in manifest:
        raise AssertionError("obsolete protocol_sha256 field was emitted")
    verification = verify_frozen_package(out)
    if not verification["ok"] or not all(
        check["passed"] for check in verification["checks"]
    ):
        raise AssertionError("handoff verification failed")
    if "protocol_sha256" in verification["manifest"]:
        raise AssertionError("obsolete protocol_sha256 field remains in manifest")
    print(json.dumps({"cli": cli_result, "manifest": manifest, "verification": verification}))
""",
            self.root,
        )
        self.assertTrue(result["cli"]["ok"])
        self.assertNotIn("protocol_sha256", result["manifest"])
        self.assertTrue(result["verification"]["ok"])
        self.assertNotIn("protocol_sha256", result["verification"]["manifest"])

    def test_development_handoff_rejects_obsolete_protocol_sha256_field(self) -> None:
        built = build_development_artifacts(self.root)
        with tempfile.TemporaryDirectory() as directory:
            out = write_artifacts(built, Path(directory))
            result = verify_frozen_package(out)
            self.assertTrue(result["ok"])
            path = out / "manifest.json"
            manifest = json.loads(path.read_text(encoding="utf-8"))
            manifest["protocol_sha256"] = "unavailable"
            path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaises(ArtifactError) as context:
                verify_frozen_package(out)
            self.assertEqual(context.exception.code, "obsolete_manifest_field")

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

    def test_blank_documents_are_not_evaluated_on_train_or_calibration(self) -> None:
        # Blank documents normalize to an empty near-duplicate sequence, so a
        # blank train row and a blank calibration row cannot cross components;
        # verify each split on its own valid package.
        train_rows = list(_DEFAULT_ROWS) + [
            ("tblank", "sub-f13", "sub-f14", "copying_positive", "train", "g-t3"),
        ]
        train_root = build_development_subset_package(
            Path(self._temp.name) / "blank_train",
            rows=train_rows,
            seed=_DEFAULT_SEED,
            file_contents={
                "sub-f13": b" \n\t ",
                "sub-f14": b"Alpha beta unique content",
            },
        )
        train_package = load_development_subset(train_root)
        self.assertEqual(train_package.documents["sub-f13"].strip(), "")
        train_built = build_development_artifacts(train_root)
        self.assertEqual(train_built.exclusions.train["missing_required_signal"], 0)
        self.assertEqual(train_built.exclusions.train["not_evaluated"], 1)
        self.assertEqual(train_built.manifest["train_exclusions"]["not_evaluated"], 1)
        self.assertEqual(train_built.manifest["calibration_exclusions"]["not_evaluated"], 0)
        self.assertEqual(
            train_built.exclusions.not_evaluated_reasons,
            {"tblank": "required_signal_unavailable"},
        )
        self.assertNotIn("tblank", train_built.feature_map)
        self.assertFalse(train_built.report.quality_passed())
        self.assertEqual(train_built.report.threshold.status, "unavailable")

        calibration_rows = list(_DEFAULT_ROWS) + [
            ("cblank", "sub-f13", "sub-f14", "copying_positive", "calibration", "g-c5"),
        ]
        calibration_root = build_development_subset_package(
            Path(self._temp.name) / "blank_calibration",
            rows=calibration_rows,
            seed=_balanced_calibration_seed(
                calibration_rows, excluded_ids=frozenset({"cblank"})
            ),
            file_contents={
                "sub-f13": b" ",
                "sub-f14": b"Epsilon zeta other content",
            },
        )
        calibration_package = load_development_subset(calibration_root)
        self.assertEqual(calibration_package.documents["sub-f13"].strip(), "")
        calibration_built = build_development_artifacts(calibration_root)
        self.assertEqual(calibration_built.exclusions.train["missing_required_signal"], 0)
        self.assertEqual(calibration_built.exclusions.train["not_evaluated"], 0)
        self.assertEqual(calibration_built.manifest["calibration_exclusions"]["not_evaluated"], 1)
        self.assertEqual(calibration_built.exclusions.calibration["not_evaluated"], 1)
        self.assertEqual(
            calibration_built.exclusions.not_evaluated_reasons,
            {"cblank": "required_signal_unavailable"},
        )
        self.assertNotIn("cblank", calibration_built.feature_map)
        self.assertFalse(calibration_built.report.quality_passed())
        self.assertEqual(calibration_built.report.threshold.status, "unavailable")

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


if __name__ == "__main__":
    unittest.main()
