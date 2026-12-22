"""Read-only development_subset package ingestion for model training/calibration.

This path is deliberately separate from the synthetic ``freeze`` debug helper:
it accepts only lean ``package_kind == "development_subset"`` packages (manifest
``schema_version`` ``"2"``), rejects full packages, test rows, test content
references, and held-out trigger IDs before any content read, and recomputes
components, component IDs, and the calibration fit/check order from visible
package data.
"""

from __future__ import annotations

import json
from dataclasses import replace as _replace_dataclass
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from ._canonical import sha256_hex
from ._unicode import normalized_stripped_sequence
from .dataset import CompanionMetadata, DatasetExample, HardNegativeClass, Label, Split
from .errors import ArtifactError, FeatureError, PackageError, ValidationError
from .features import extract_pair_features_for_submissions
from .pilot_package import PilotPackageResolver
from .scoring import V1_FEATURE_NAMES, V1_FEATURE_SCHEMA_VERSION, V1_MISSINGNESS_RULE

__all__ = [
    "DevelopmentBuildExclusions",
    "DevelopmentSubsetPackage",
    "load_development_subset",
    "build_development_artifacts",
]

_STRATUM_KEYS = (
    "modality",
    "language",
    "length_regime",
    "cohort_size_regime",
    "group_size_regime",
    "assignment_family",
)
_CALIBRATION_STRATUM_KEYS = {
    "modality": "modality",
    "language": "language",
    "length_regime": "length",
    "cohort_size_regime": "cohort_size",
    "group_size_regime": "group_size",
    "assignment_family": "assignment_family",
}
_EXCHANGE_FIELDS = ("example_id", "left_id", "right_id", "label", "split", "source_group_id")
_CONTENT_ENTRY_FIELDS = (
    "example_id",
    "side",
    "file_id",
    "cohort_id",
    "content_sha256",
    "byte_length",
)
_COMPANION_FIELDS = (
    "hard_negative_class",
    "synthetic",
    "adjudication_id",
    "component_id",
    "leakage_units",
    "stratum",
    "calibration_part",
)
_LEAKAGE_UNIT_FIELDS = ("kind", "id")
_ALLOWED_LEAKAGE_UNIT_KINDS = ("Author", "CopyingCluster", "SharedSourceTemplate")
_SUBSET_PROOF_FIELDS = (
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
)
_ANNOTATIONS_FIELDS = ("schema_version", "ontology_version", "annotations", "conflict_resolutions")
_ANNOTATION_FIELDS = (
    "adjudication_id",
    "left_id",
    "right_id",
    "group_id",
    "label",
    "hard_negative_class",
    "definition_version",
    "rationale",
    "supporting_spans",
)
_SPAN_FIELDS = ("side", "file_id", "content_sha256", "start_byte", "end_byte")
_CONFLICT_RESOLUTION_FIELDS = (
    "conflict_key",
    "prior_adjudication_ids",
    "resolved_adjudication_id",
    "resolved_label",
    "definition_version",
    "rationale",
)
_HEX = set("0123456789abcdef")
_POLICY_VERSION = "grouped-split/1"
_NEAR_DUPLICATE_VERSION = "homework-datasets/near-duplicate/v1"


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and set(value) <= _HEX


def _is_nonempty_str(value: Any) -> bool:
    return isinstance(value, str) and bool(value)


def _utf8_bytes(value: str) -> bytes:
    return value.encode("utf-8")


def _utf8_sorted(values: list[str]) -> list[str]:
    return sorted(values, key=_utf8_bytes)


def _pair_conflict_key(left: str, right: str) -> str:
    if left <= right:
        return f"pair:{left}|{right}"
    return f"pair:{right}|{left}"


def _reject_duplicate_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def _reject_constant(value: str) -> Any:
    raise ValueError(f"non-finite JSON constant: {value}")


def _read_json_bytes(raw: bytes, name: str) -> Any:
    try:
        return json.loads(
            raw.decode("utf-8"),
            object_pairs_hook=_reject_duplicate_pairs,
            parse_constant=_reject_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as exc:
        raise PackageError(f"{name} is malformed", code="malformed_package") from exc


@dataclass(frozen=True, slots=True)
class DevelopmentSubsetPackage:
    package_id: str
    package_version: str
    resolver: PilotPackageResolver
    examples: tuple[DatasetExample, ...]
    companion_metadata: Mapping[str, CompanionMetadata]
    strata: Mapping[str, Mapping[str, str]]
    calibration_parts: Mapping[str, str]
    documents: Mapping[str, str]
    content_manifest: Mapping[str, Mapping[str, str]]
    split_proof: Mapping[str, Any]


@dataclass(frozen=True, slots=True)
class DevelopmentBuildExclusions:
    """Typed training/calibration exclusions recorded by the development builder."""

    train: Mapping[str, int] = field(default_factory=dict)
    calibration: Mapping[str, int] = field(default_factory=dict)
    not_evaluated_reasons: Mapping[str, str] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "train": dict(self.train),
            "calibration": dict(self.calibration),
            "not_evaluated_reasons": dict(self.not_evaluated_reasons),
        }


@dataclass(frozen=True, slots=True)
class _SubsetPreflight:
    manifest: Mapping[str, Any]
    examples: tuple[DatasetExample, ...]
    submissions: Mapping[str, Mapping[str, Any]]
    files_by_submission: Mapping[str, Mapping[str, Mapping[str, Any]]]
    file_entries: Mapping[str, Mapping[str, Any]]
    metadata: Mapping[str, CompanionMetadata]
    strata: Mapping[str, Mapping[str, str]]
    calibration_parts: Mapping[str, str]
    supplemental_units: Mapping[str, list[tuple[str, str]]]
    annotation_groups: Mapping[str, str | None]
    content_manifest: Mapping[str, Mapping[str, dict[str, Any]]]
    split_proof: Mapping[str, Any]
    visible_file_ids: tuple[str, ...]


class _DisjointSet:
    def __init__(self, size: int) -> None:
        self._parent = list(range(size))

    def find(self, item: int) -> int:
        root = item
        while self._parent[root] != root:
            root = self._parent[root]
        while self._parent[item] != item:
            self._parent[item], item = root, self._parent[item]
        return root

    def union(self, left: int, right: int) -> None:
        left_root = self.find(left)
        right_root = self.find(right)
        if left_root != right_root:
            self._parent[right_root] = left_root


def _parse_exchange_preflight(
    exchange: Any,
    submissions: Mapping[str, Mapping[str, Any]],
) -> list[DatasetExample]:
    if not isinstance(exchange, Mapping) or list(exchange.keys()) != ["examples"]:
        raise PackageError("exchange.json must contain only examples", code="invalid_exchange")
    rows = exchange["examples"]
    if not isinstance(rows, list):
        raise PackageError("exchange.json examples are missing", code="invalid_exchange")
    examples: list[DatasetExample] = []
    seen: set[str] = set()
    for row in rows:
        if not isinstance(row, Mapping) or list(row.keys()) != list(_EXCHANGE_FIELDS):
            raise PackageError("exchange row has an invalid shape", code="invalid_exchange")
        if any(not isinstance(row[field], str) or not row[field] for field in _EXCHANGE_FIELDS):
            raise PackageError("exchange row fields must be non-empty strings", code="invalid_exchange")
        example_id = row["example_id"]
        if example_id in seen:
            raise PackageError("duplicate example_id in exchange", code="duplicate_example_id")
        seen.add(example_id)
        if row["split"] == "test":
            raise PackageError("development_subset must not contain test rows", code="test_split_not_allowed")
        try:
            example = DatasetExample(
                example_id,
                row["left_id"],
                row["right_id"],
                Label(row["label"]),
                Split(row["split"]),
                row["source_group_id"],
            )
        except ValueError as exc:
            raise PackageError("exchange row has an invalid label or split", code="invalid_exchange") from exc
        if example.left_id == example.right_id:
            raise PackageError("exchange row pairs a submission with itself", code="invalid_exchange")
        if example.split not in (Split.TRAIN, Split.CALIBRATION):
            raise PackageError("exchange row is outside train/calibration", code="split_lock_violation")
        if example.left_id not in submissions or example.right_id not in submissions:
            raise PackageError("exchange references an unknown submission", code="out_of_scope_submission")
        examples.append(example)
    if not examples:
        raise PackageError("development_subset has no examples", code="empty_exchange")
    example_ids = [example.example_id for example in examples]
    if example_ids != _utf8_sorted(example_ids):
        raise PackageError("exchange rows must be sorted by example_id", code="invalid_exchange")
    return examples


def _validate_subset_proof(
    split_proof: Any,
    manifest: Mapping[str, Any],
    artifact_bytes: Mapping[str, bytes],
) -> None:
    if not isinstance(split_proof, Mapping) or list(split_proof.keys()) != list(_SUBSET_PROOF_FIELDS):
        raise PackageError("development_subset split proof has invalid keys or member order", code="invalid_split_proof")
    if split_proof["policy_version"] != _POLICY_VERSION:
        raise PackageError("unsupported split policy version", code="invalid_split_proof")
    if not _is_nonempty_str(split_proof["seed"]):
        raise PackageError("split proof seed must be a non-empty string", code="invalid_split_proof")
    if split_proof["ontology_version"] != manifest["ontology_version"]:
        raise PackageError("split proof ontology version does not match manifest", code="invalid_split_proof")
    if split_proof["near_duplicate_version"] != _NEAR_DUPLICATE_VERSION:
        raise PackageError("unsupported near-duplicate version", code="invalid_split_proof")
    held_out_kind = split_proof["held_out_unit_kind"]
    if held_out_kind is not None and held_out_kind not in ("Time", "Offering"):
        raise PackageError("invalid held_out_unit_kind", code="invalid_split_proof")
    if split_proof["immutable_version"] != f"split-proof/{manifest['package_version']}":
        raise PackageError("immutable_version does not match package version", code="invalid_split_proof")
    if split_proof["package_kind"] != manifest["package_kind"] or split_proof["package_kind"] != "development_subset":
        raise PackageError("split proof package_kind does not match manifest", code="invalid_split_proof")
    for field in ("exchange_sha256", "metadata_sha256", "adjudication_sha256", "content_manifest_sha256"):
        if not _is_sha256(split_proof[field]):
            raise PackageError("split proof artifact digest is malformed", code="invalid_split_proof")
    for field in ("source_package_sha256", "source_split_proof_sha256"):
        value = split_proof[field]
        if not _is_sha256(value):
            raise PackageError("development_subset proof requires lowercase SHA-256 source bindings", code="invalid_split_proof")
    expected = {
        "exchange_sha256": "exchange.json",
        "metadata_sha256": "companion_metadata.json",
        "adjudication_sha256": "annotations.json",
        "content_manifest_sha256": "content_manifest.json",
    }
    for field, artifact_name in expected.items():
        if split_proof[field] != sha256_hex(artifact_bytes[artifact_name]):
            raise PackageError("split proof artifact digest mismatch", code="digest_mismatch")


def _validate_content_manifest(
    content_manifest: Any,
    examples: list[DatasetExample],
    submissions: Mapping[str, Mapping[str, Any]],
    files_by_submission: Mapping[str, Mapping[str, Mapping[str, Any]]],
) -> Mapping[str, Mapping[str, dict[str, Any]]]:
    if not isinstance(content_manifest, Mapping) or list(content_manifest.keys()) != ["entries"]:
        raise PackageError("content manifest is malformed", code="malformed_package")
    entries = content_manifest["entries"]
    if not isinstance(entries, list):
        raise PackageError("content manifest entries are missing", code="malformed_package")
    visible_ids = {example.example_id for example in examples}
    by_key: dict[tuple[str, str, str], Mapping[str, Any]] = {}
    row_keys: list[tuple[str, str, str]] = []
    for entry in entries:
        if not isinstance(entry, Mapping):
            raise PackageError("content manifest entry is malformed", code="malformed_package")
        raw_example_id = entry.get("example_id")
        if isinstance(raw_example_id, str) and raw_example_id not in visible_ids:
            raise PackageError("content manifest references a non-visible example", code="test_split_not_allowed")
        if list(entry.keys()) != list(_CONTENT_ENTRY_FIELDS):
            raise PackageError("content manifest entry is malformed", code="malformed_package")
        if any(not isinstance(entry[field], str) or not entry[field] for field in ("example_id", "side", "file_id", "cohort_id")):
            raise PackageError("content manifest entry is malformed", code="malformed_package")
        if entry["side"] not in ("left", "right"):
            raise PackageError("content manifest side is invalid", code="malformed_package")
        if not _is_sha256(entry["content_sha256"]):
            raise PackageError("content manifest digest is malformed", code="malformed_package")
        if isinstance(entry["byte_length"], bool) or not isinstance(entry["byte_length"], int) or entry["byte_length"] < 0:
            raise PackageError("content manifest byte length is malformed", code="malformed_package")
        key = (entry["example_id"], entry["side"], entry["file_id"])
        if key in by_key:
            raise PackageError("duplicate content manifest entry", code="duplicate_content_manifest_entry")
        by_key[key] = entry
        row_keys.append(key)
    sorted_keys = sorted(row_keys, key=lambda item: (item[0].encode(), item[1].encode(), item[2].encode()))
    if row_keys != sorted_keys:
        raise PackageError("content manifest entries are not sorted", code="malformed_package")
    referenced_submissions = {example.left_id for example in examples} | {example.right_id for example in examples}
    for submission_id in submissions:
        if submission_id not in referenced_submissions:
            raise PackageError("manifest contains an unreferenced submission", code="test_split_not_allowed")
    expected_keys: set[tuple[str, str, str]] = set()
    for example in examples:
        for side, submission_id in (("left", example.left_id), ("right", example.right_id)):
            submission = submissions[submission_id]
            for file_id, manifest_file in files_by_submission[submission_id].items():
                key = (example.example_id, side, file_id)
                expected_keys.add(key)
                entry = by_key.get(key)
                if entry is None:
                    raise PackageError("content manifest lacks an example side/file entry", code="missing_content_manifest_entry")
                if entry["cohort_id"] != submission["cohort_id"]:
                    raise PackageError("content manifest cohort conflicts with manifest", code="malformed_package")
                if (
                    entry["content_sha256"] != manifest_file["content_sha256"]
                    or entry["byte_length"] != manifest_file["byte_length"]
                ):
                    raise PackageError("content manifest conflicts with manifest file entry", code="digest_mismatch")
    for key in by_key:
        if key not in expected_keys:
            raise PackageError("content manifest references an unknown example side/file", code="malformed_package")
    content_by_example: dict[str, dict[str, dict[str, Any]]] = {}
    for entry in entries:
        content_by_example.setdefault(entry["example_id"], {})[entry["side"] + ":" + entry["file_id"]] = dict(entry)
    return content_by_example


def _validate_annotations(
    annotations: Any,
    manifest: Mapping[str, Any],
    submissions: Mapping[str, Mapping[str, Any]],
    files_by_submission: Mapping[str, Mapping[str, Mapping[str, Any]]],
    file_entries: Mapping[str, Mapping[str, Any]],
) -> tuple[dict[str, Mapping[str, Any]], dict[str, tuple[str, Label]]]:
    if not isinstance(annotations, Mapping) or list(annotations.keys()) != list(_ANNOTATIONS_FIELDS):
        raise PackageError("annotations.json has invalid keys or member order", code="invalid_annotations")
    if annotations["schema_version"] != "1":
        raise PackageError("unsupported annotations schema version", code="invalid_annotations")
    if annotations["ontology_version"] != manifest["ontology_version"]:
        raise PackageError("annotations ontology version does not match manifest", code="invalid_annotations")
    annotation_map = annotations["annotations"]
    resolutions = annotations["conflict_resolutions"]
    if not isinstance(annotation_map, Mapping) or not isinstance(resolutions, list):
        raise PackageError("annotations records are malformed", code="invalid_annotations")
    annotation_keys = list(annotation_map.keys())
    if any(not isinstance(key, str) for key in annotation_keys) or annotation_keys != _utf8_sorted(annotation_keys):
        raise PackageError("annotations map must be sorted by adjudication_id", code="invalid_annotations")
    parsed: dict[str, Mapping[str, Any]] = {}
    for adjudication_id, record in annotation_map.items():
        if not isinstance(record, Mapping) or list(record.keys()) != list(_ANNOTATION_FIELDS):
            raise PackageError("annotation record has an invalid shape", code="invalid_annotations")
        if record["adjudication_id"] != adjudication_id:
            raise PackageError("annotation map key does not match adjudication_id", code="invalid_annotations")
        for field in ("adjudication_id", "left_id", "right_id", "definition_version", "rationale"):
            if not _is_nonempty_str(record[field]):
                raise PackageError("annotation record fields must be non-empty", code="invalid_annotations")
        if record["left_id"] == record["right_id"]:
            raise PackageError("annotation record pairs a submission with itself", code="invalid_annotations")
        if record["left_id"] not in submissions or record["right_id"] not in submissions:
            raise PackageError("annotation references a submission outside the subset", code="test_split_not_allowed")
        if record["group_id"] is not None and not _is_nonempty_str(record["group_id"]):
            raise PackageError("annotation group_id must be null or non-empty", code="invalid_annotations")
        try:
            label = Label(record["label"])
        except (ValueError, TypeError) as exc:
            raise PackageError("annotation label is invalid", code="invalid_annotations") from exc
        raw_class = record["hard_negative_class"]
        try:
            hard = HardNegativeClass(raw_class) if raw_class is not None else None
        except (ValueError, TypeError) as exc:
            raise PackageError("annotation hard_negative_class is invalid", code="invalid_annotations") from exc
        if hard is not None and label in (Label.COPYING_POSITIVE, Label.UNCERTAIN):
            raise PackageError("hard_negative_class conflicts with annotation label", code="invalid_annotations")
        if record["definition_version"] != manifest["ontology_version"]:
            raise PackageError("annotation definition_version does not match ontology", code="invalid_annotations")
        spans = record["supporting_spans"]
        if not isinstance(spans, list) or not spans:
            raise PackageError("annotation requires supporting spans", code="invalid_annotations")
        sort_keys: list[tuple[str, str, int, int]] = []
        for span in spans:
            if not isinstance(span, Mapping) or list(span.keys()) != list(_SPAN_FIELDS):
                raise PackageError("supporting span has an invalid shape", code="invalid_annotations")
            if span["side"] not in ("left", "right"):
                raise PackageError("supporting span side is invalid", code="invalid_annotations")
            if not _is_nonempty_str(span["file_id"]):
                raise PackageError("supporting span file_id must be non-empty", code="invalid_annotations")
            if not _is_sha256(span["content_sha256"]):
                raise PackageError("supporting span content hash is invalid", code="invalid_annotations")
            start_byte = span["start_byte"]
            end_byte = span["end_byte"]
            if (
                isinstance(start_byte, bool)
                or isinstance(end_byte, bool)
                or not isinstance(start_byte, int)
                or not isinstance(end_byte, int)
                or start_byte < 0
                or start_byte >= end_byte
            ):
                raise PackageError("supporting span byte offsets are invalid", code="invalid_annotations")
            manifest_file = file_entries.get(span["file_id"])
            if manifest_file is None:
                raise PackageError("supporting span references a file outside the subset", code="test_split_not_allowed")
            side_submission = record["left_id"] if span["side"] == "left" else record["right_id"]
            if span["file_id"] not in files_by_submission[side_submission]:
                raise PackageError("supporting span file does not belong to its side", code="invalid_annotations")
            if (
                span["content_sha256"] != manifest_file["content_sha256"]
                or end_byte > manifest_file["byte_length"]
            ):
                raise PackageError("supporting span does not match manifest file", code="invalid_annotations")
            sort_keys.append((span["side"], span["file_id"], start_byte, end_byte))
        if sort_keys != sorted(sort_keys, key=lambda item: (item[0].encode(), item[1].encode(), item[2], item[3])):
            raise PackageError("supporting spans must be sorted", code="invalid_annotations")
        parsed[adjudication_id] = record

    labels_by_pair: dict[str, set[str]] = {}
    labels_by_group: dict[str, set[str]] = {}
    for record in parsed.values():
        labels_by_pair.setdefault(
            _pair_conflict_key(str(record["left_id"]), str(record["right_id"])), set()
        ).add(str(record["label"]))
        if record["group_id"] is not None:
            labels_by_group.setdefault(str(record["group_id"]), set()).add(str(record["label"]))

    resolution_keys: list[str] = []
    resolution_targets: dict[str, tuple[str, Label]] = {}
    for resolution in resolutions:
        if not isinstance(resolution, Mapping) or list(resolution.keys()) != list(_CONFLICT_RESOLUTION_FIELDS):
            raise PackageError("conflict resolution has an invalid shape", code="invalid_conflict_history")
        for field in ("conflict_key", "resolved_adjudication_id", "definition_version", "rationale"):
            if not _is_nonempty_str(resolution[field]):
                raise PackageError("conflict resolution fields must be non-empty", code="invalid_conflict_history")
        try:
            resolved_label = Label(resolution["resolved_label"])
        except (ValueError, TypeError) as exc:
            raise PackageError("conflict resolution label is invalid", code="invalid_conflict_history") from exc
        if resolution["definition_version"] != manifest["ontology_version"]:
            raise PackageError("conflict resolution definition_version mismatch", code="invalid_conflict_history")
        prior_ids = resolution["prior_adjudication_ids"]
        if (
            not isinstance(prior_ids, list)
            or len(prior_ids) < 2
            or any(not _is_nonempty_str(item) for item in prior_ids)
            or len(set(prior_ids)) != len(prior_ids)
            or prior_ids != _utf8_sorted(prior_ids)
        ):
            raise PackageError("conflict resolution prior history is invalid", code="invalid_conflict_history")
        for prior_id in prior_ids:
            if prior_id not in parsed:
                raise PackageError("conflict resolution is missing prior adjudication history", code="invalid_conflict_history")
        resolved_id = resolution["resolved_adjudication_id"]
        if resolved_id not in parsed or resolved_id in prior_ids:
            raise PackageError("conflict resolution references an unknown resolved adjudication", code="invalid_conflict_history")
        annotation = parsed[resolved_id]
        expected_pair_key = _pair_conflict_key(str(annotation["left_id"]), str(annotation["right_id"]))
        is_pair_key = resolution["conflict_key"] == expected_pair_key
        annotation_group = annotation["group_id"]
        is_group_key = annotation_group is not None and resolution["conflict_key"] == f"group:{annotation_group}"
        if not is_pair_key and not is_group_key:
            raise PackageError("conflict resolution key does not match resolved record", code="invalid_conflict_history")
        prior_labels: set[str] = set()
        for prior_id in prior_ids:
            prior = parsed[prior_id]
            if prior["definition_version"] != annotation["definition_version"]:
                raise PackageError("conflict resolution prior history version mismatch", code="invalid_conflict_history")
            if is_pair_key:
                if _pair_conflict_key(str(prior["left_id"]), str(prior["right_id"])) != expected_pair_key:
                    raise PackageError("conflict resolution prior pair mismatch", code="invalid_conflict_history")
            elif prior["group_id"] != annotation_group:
                raise PackageError("conflict resolution prior group mismatch", code="invalid_conflict_history")
            prior_labels.add(str(prior["label"]))
        if len(prior_labels) < 2:
            raise PackageError("conflict resolution prior records do not disagree", code="invalid_conflict_history")
        conflicting_labels = (
            labels_by_pair.get(expected_pair_key, set())
            if is_pair_key
            else labels_by_group.get(str(annotation_group), set())
        )
        if len(conflicting_labels) < 2:
            raise PackageError("conflict resolution has no recorded conflict", code="invalid_conflict_history")
        if Label(annotation["label"]) != resolved_label:
            raise PackageError("conflict resolution label does not match resolved record", code="invalid_conflict_history")
        if (
            annotation["definition_version"] != resolution["definition_version"]
            or annotation["rationale"] != resolution["rationale"]
        ):
            raise PackageError("conflict resolution provenance does not match resolved record", code="invalid_conflict_history")
        resolution_keys.append(str(resolution["conflict_key"]))
        resolution_targets[str(resolution["conflict_key"])] = (str(resolved_id), resolved_label)
    if resolution_keys != _utf8_sorted(resolution_keys) or len(set(resolution_keys)) != len(resolution_keys):
        raise PackageError("conflict resolutions must be sorted by conflict_key", code="invalid_conflict_history")
    return parsed, resolution_targets


def _validate_companion(
    companion: Any,
    examples: list[DatasetExample],
    annotations: Mapping[str, Mapping[str, Any]],
    resolution_targets: Mapping[str, tuple[str, Label]],
) -> tuple[
    dict[str, CompanionMetadata],
    dict[str, dict[str, str]],
    dict[str, str],
    dict[str, list[tuple[str, str]]],
    dict[str, str | None],
]:
    if not isinstance(companion, Mapping):
        raise PackageError("companion metadata is malformed", code="malformed_package")
    visible_ids = {example.example_id for example in examples}
    for example_id in companion:
        if not isinstance(example_id, str) or example_id not in visible_ids:
            raise PackageError("companion metadata references a non-visible example", code="test_split_not_allowed")
    keys = list(companion.keys())
    if keys != _utf8_sorted(keys):
        raise PackageError("companion metadata must be sorted by example_id", code="invalid_companion_metadata")

    metadata: dict[str, CompanionMetadata] = {}
    strata: dict[str, dict[str, str]] = {}
    calibration_parts: dict[str, str] = {}
    supplemental_units: dict[str, list[tuple[str, str]]] = {}
    annotation_groups: dict[str, str | None] = {}
    live_pair_labels: dict[str, set[str]] = {}
    live_group_labels: dict[str, set[str]] = {}
    for example in examples:
        entry = companion.get(example.example_id)
        if entry is None:
            raise PackageError("companion metadata missing for an example", code="missing_companion_metadata")
        if not isinstance(entry, Mapping) or list(entry.keys()) != list(_COMPANION_FIELDS):
            raise PackageError("companion metadata is incomplete or has removed fields", code="invalid_companion_metadata")
        raw_class = entry["hard_negative_class"]
        try:
            hard = HardNegativeClass(raw_class) if raw_class is not None else None
        except (ValueError, TypeError) as exc:
            raise PackageError("invalid hard_negative_class", code="invalid_companion_metadata") from exc
        if hard is not None and example.label in (Label.COPYING_POSITIVE, Label.UNCERTAIN):
            raise PackageError("hard_negative_class conflicts with the exchange label", code="conflicting_companion_metadata")
        synthetic = entry["synthetic"]
        if not isinstance(synthetic, bool):
            raise PackageError("companion synthetic must be a boolean", code="invalid_companion_metadata")
        if not _is_nonempty_str(entry["adjudication_id"]):
            raise PackageError("companion adjudication_id must be non-empty", code="invalid_companion_metadata")
        component_id = entry["component_id"]
        if not isinstance(component_id, str) or not component_id:
            raise PackageError("companion metadata requires component_id", code="missing_component_id")
        leakage_units = entry["leakage_units"]
        if not isinstance(leakage_units, list):
            raise PackageError("companion leakage_units must be an array", code="invalid_leakage_units")
        units: list[tuple[str, str]] = []
        seen_units: set[tuple[str, str]] = set()
        for unit in leakage_units:
            if not isinstance(unit, Mapping) or list(unit.keys()) != list(_LEAKAGE_UNIT_FIELDS):
                raise PackageError("leakage unit has an invalid shape", code="invalid_leakage_units")
            kind = unit["kind"]
            unit_id = unit["id"]
            if kind not in _ALLOWED_LEAKAGE_UNIT_KINDS or not _is_nonempty_str(unit_id):
                raise PackageError("leakage unit kind or id is invalid", code="invalid_leakage_units")
            key = (kind, unit_id)
            if key in seen_units:
                raise PackageError("leakage units must be unique", code="invalid_leakage_units")
            seen_units.add(key)
            units.append(key)
        if units != sorted(units, key=lambda item: (item[0].encode(), item[1].encode())):
            raise PackageError("leakage units must be sorted", code="invalid_leakage_units")
        raw_stratum = entry["stratum"]
        if not isinstance(raw_stratum, Mapping) or list(raw_stratum.keys()) != list(_STRATUM_KEYS):
            raise PackageError("invalid stratum mapping", code="invalid_strata")
        present: dict[str, str] = {}
        for key in _STRATUM_KEYS:
            value = raw_stratum[key]
            if value is not None and (not isinstance(value, str) or not value):
                raise PackageError("invalid stratum value", code="invalid_strata")
            if value is not None:
                present[_CALIBRATION_STRATUM_KEYS[key]] = value
        if present:
            strata[example.example_id] = present
        part = entry["calibration_part"]
        if example.split == Split.CALIBRATION:
            if part not in ("fit", "check"):
                raise PackageError("calibration row requires fit/check partition", code="invalid_calibration_partition")
            calibration_parts[example.example_id] = part
        elif part is not None:
            raise PackageError("train row must have null calibration_part", code="invalid_calibration_partition")
        if synthetic and example.split != Split.TRAIN:
            raise PackageError("synthetic examples must be train-only", code="split_leakage")
        adjudication_id = entry["adjudication_id"]
        annotation = annotations.get(adjudication_id)
        if annotation is None:
            raise PackageError("companion adjudication_id does not resolve in annotations", code="invalid_annotations")
        if annotation["label"] != example.label:
            raise PackageError("annotation label conflicts with exchange row", code="invalid_annotations")
        if annotation["hard_negative_class"] != raw_class:
            raise PackageError("annotation hard_negative_class conflicts with companion", code="conflicting_companion_metadata")
        if {annotation["left_id"], annotation["right_id"]} != {example.left_id, example.right_id}:
            raise PackageError("annotation pair conflicts with exchange row", code="invalid_annotations")
        annotation_group = annotation["group_id"]
        live_keys = [_pair_conflict_key(example.left_id, example.right_id)]
        live_pair_labels.setdefault(live_keys[0], set()).add(example.label.value)
        if annotation_group is not None:
            group_key = f"group:{annotation_group}"
            live_keys.append(group_key)
            live_group_labels.setdefault(group_key, set()).add(example.label.value)
        for live_key in live_keys:
            target = resolution_targets.get(live_key)
            if target is None:
                continue
            resolved_adjudication_id, resolved_label = target
            if example.label != resolved_label:
                raise PackageError(
                    "live row label does not match the conflict resolution",
                    code="invalid_conflict_history",
                )
            if adjudication_id != resolved_adjudication_id:
                raise PackageError(
                    "live row references a superseded adjudication",
                    code="invalid_conflict_history",
                )
        annotation_groups[example.example_id] = annotation_group
        supplemental_units[example.example_id] = units
        metadata[example.example_id] = CompanionMetadata(hard, synthetic, adjudication_id, component_id)

    for live_labels in list(live_pair_labels.values()) + list(live_group_labels.values()):
        if len(live_labels) > 1:
            raise PackageError("live rows have conflicting labels", code="invalid_conflict_history")

    stored_splits: dict[str, set[Split]] = {}
    stored_parts: dict[str, set[str]] = {}
    for example in examples:
        stored_component = metadata[example.example_id].component_id
        stored_splits.setdefault(stored_component, set()).add(example.split)
        if example.split == Split.CALIBRATION:
            stored_parts.setdefault(stored_component, set()).add(calibration_parts[example.example_id])
    for splits in stored_splits.values():
        if len(splits) > 1:
            raise PackageError("stored component crosses train/calibration splits", code="split_leakage")
    for parts in stored_parts.values():
        if len(parts) > 1:
            raise PackageError("calibration fit and check components cross", code="calibration_partition_crossing")
    return metadata, strata, calibration_parts, supplemental_units, annotation_groups


def _shingles(sequence: str) -> frozenset[str]:
    if len(sequence) < 5:
        return frozenset()
    return frozenset(sequence[index : index + 5] for index in range(len(sequence) - 4))


def _pairs_are_near(
    left: list[tuple[str, frozenset[str]]],
    right: list[tuple[str, frozenset[str]]],
) -> bool:
    for left_sequence, left_grams in left:
        for right_sequence, right_grams in right:
            if not left_grams and not right_grams:
                if left_sequence == right_sequence:
                    return True
                continue
            intersection = len(left_grams & right_grams)
            union = len(left_grams) + len(right_grams) - intersection
            if intersection * 10 >= union * 9:
                return True
    return False


def _component_id(member_ids: list[str]) -> str:
    sorted_ids = _utf8_sorted(member_ids)
    pieces: list[bytes] = [b"homework-datasets/component-id/v1\n"]
    for example_id in sorted_ids:
        encoded = example_id.encode("utf-8")
        pieces.append(str(len(encoded)).encode("ascii"))
        pieces.append(b":")
        pieces.append(encoded)
        pieces.append(b"\n")
    return "component-" + sha256_hex(b"".join(pieces))


def _fnv1a_priority(policy_version: str, seed: str, canonical_key: str) -> int:
    value = 0xCBF29CE484222325
    chunks = (
        b"homework-datasets/split/components/v1",
        b"\x00",
        policy_version.encode("utf-8"),
        b"\xff",
        seed.encode("utf-8"),
        b"\xfe",
        canonical_key.encode("utf-8"),
    )
    for chunk in chunks:
        for byte in chunk:
            value ^= byte
            value = (value * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return value


def _canonical_component_key(member_ids: list[str]) -> str:
    return "".join(f"{len(example_id.encode('utf-8'))}:{example_id}|" for example_id in _utf8_sorted(member_ids))


def preflight_development_subset(resolver: PilotPackageResolver) -> _SubsetPreflight:
    """Validate all visible subset metadata and side/file coverage without reading content."""
    manifest = resolver.manifest
    if manifest.get("package_kind") != "development_subset" or manifest.get("schema_version") != "2":
        raise PackageError("model training accepts development_subset packages only", code="not_development_subset")

    artifact_bytes = {
        name: resolver.artifact_bytes(name)
        for name in (
            "exchange.json",
            "companion_metadata.json",
            "content_manifest.json",
            "split_proof.json",
            "annotations.json",
        )
    }
    submissions = {str(entry["submission_id"]): entry for entry in manifest["submissions"]}
    files_by_submission: dict[str, dict[str, Mapping[str, Any]]] = {
        submission_id: {str(file_entry["file_id"]): file_entry for file_entry in entry["files"]}
        for submission_id, entry in submissions.items()
    }
    file_entries: dict[str, Mapping[str, Any]] = {
        file_id: file_entry
        for files in files_by_submission.values()
        for file_id, file_entry in files.items()
    }

    exchange = _read_json_bytes(artifact_bytes["exchange.json"], "exchange.json")
    examples = _parse_exchange_preflight(exchange, submissions)
    visible_ids = {example.example_id for example in examples}

    content_manifest = _read_json_bytes(artifact_bytes["content_manifest.json"], "content_manifest.json")
    if isinstance(content_manifest, Mapping) and isinstance(content_manifest.get("entries"), list):
        for entry in content_manifest["entries"]:
            if isinstance(entry, Mapping):
                example_id = entry.get("example_id")
                if isinstance(example_id, str) and example_id not in visible_ids:
                    raise PackageError("content manifest references a non-visible example", code="test_split_not_allowed")

    split_proof = _read_json_bytes(artifact_bytes["split_proof.json"], "split_proof.json")
    if not isinstance(split_proof, Mapping):
        raise PackageError("split proof is malformed", code="invalid_split_proof")
    if "held_out_example_ids" in split_proof:
        raise PackageError("development_subset split proof must omit held_out_example_ids", code="test_split_not_allowed")

    companion = _read_json_bytes(artifact_bytes["companion_metadata.json"], "companion_metadata.json")
    if isinstance(companion, Mapping):
        for example_id in companion:
            if not isinstance(example_id, str) or example_id not in visible_ids:
                raise PackageError("companion metadata references a non-visible example", code="test_split_not_allowed")

    annotations = _read_json_bytes(artifact_bytes["annotations.json"], "annotations.json")

    _validate_subset_proof(split_proof, manifest, artifact_bytes)
    content_by_example = _validate_content_manifest(content_manifest, examples, submissions, files_by_submission)
    parsed_annotations, resolution_targets = _validate_annotations(
        annotations,
        manifest,
        submissions,
        files_by_submission,
        file_entries,
    )
    metadata, strata, calibration_parts, supplemental_units, annotation_groups = _validate_companion(
        companion, examples, parsed_annotations, resolution_targets
    )
    visible_file_ids: list[str] = []
    for example in examples:
        for side_submission in (example.left_id, example.right_id):
            visible_file_ids.extend(files_by_submission[side_submission])
    return _SubsetPreflight(
        manifest=manifest,
        examples=tuple(examples),
        submissions=submissions,
        files_by_submission=files_by_submission,
        file_entries=file_entries,
        metadata=metadata,
        strata=strata,
        calibration_parts=calibration_parts,
        supplemental_units=supplemental_units,
        annotation_groups=annotation_groups,
        content_manifest=content_by_example,
        split_proof=split_proof,
        visible_file_ids=tuple(_utf8_sorted(list(set(visible_file_ids)))),
    )


def load_development_subset(package_dir: str | Path) -> DevelopmentSubsetPackage:
    """Validate and load one locked ``development_subset`` package."""
    resolver = PilotPackageResolver(package_dir)
    preflight = preflight_development_subset(resolver)
    manifest = preflight.manifest
    examples = list(preflight.examples)
    submissions = preflight.submissions
    metadata = preflight.metadata
    strata = preflight.strata
    calibration_parts = preflight.calibration_parts
    supplemental_units = preflight.supplemental_units
    annotation_groups = preflight.annotation_groups
    content_by_example = preflight.content_manifest
    split_proof = preflight.split_proof

    file_texts_by_submission: dict[str, list[str]] = {}
    documents: dict[str, str] = {}
    for submission_id, submission in submissions.items():
        pieces: list[str] = []
        for manifest_file in submission["files"]:
            raw = resolver.resolve(manifest_file["file_id"])
            try:
                pieces.append(raw.decode("utf-8"))
            except UnicodeDecodeError as exc:
                raise PackageError("development package content is not valid UTF-8", code="invalid_utf8") from exc
        documents[submission_id] = "\n".join(pieces)
        file_texts_by_submission[submission_id] = pieces

    example_variants: dict[str, list[tuple[str, frozenset[str]]]] = {}
    for example in examples:
        texts = file_texts_by_submission[example.left_id] + file_texts_by_submission[example.right_id]
        variants: list[tuple[str, frozenset[str]]] = []
        for text in texts:
            stripped = normalized_stripped_sequence(text)
            variants.append((stripped, _shingles(stripped)))
        example_variants[example.example_id] = variants

    units = _DisjointSet(len(examples))
    first_submission: dict[str, int] = {}
    first_source_group: dict[str, int] = {}
    first_annotation_group: dict[str, int] = {}
    first_unit: dict[tuple[str, str], int] = {}
    first_content_hash: dict[str, int] = {}

    def record(first: dict[Any, int], key: Any, index: int) -> None:
        if key in first:
            units.union(first[key], index)
        else:
            first[key] = index

    for index, example in enumerate(examples):
        record(first_submission, example.left_id, index)
        record(first_submission, example.right_id, index)
        record(first_source_group, example.source_group_id, index)
        annotation_group = annotation_groups.get(example.example_id)
        if annotation_group is not None:
            record(first_annotation_group, annotation_group, index)
        effective_units = set(supplemental_units[example.example_id])
        for side_submission in (example.left_id, example.right_id):
            author_key = submissions[side_submission].get("author_key")
            if isinstance(author_key, str) and author_key:
                effective_units.add(("Author", author_key))
        for unit_key in effective_units:
            record(first_unit, unit_key, index)
        for side_submission in (example.left_id, example.right_id):
            for manifest_file in submissions[side_submission]["files"]:
                record(first_content_hash, manifest_file["content_sha256"], index)

    for left_index in range(len(examples)):
        left_id = examples[left_index].example_id
        for right_index in range(left_index + 1, len(examples)):
            right_id = examples[right_index].example_id
            if _pairs_are_near(example_variants[left_id], example_variants[right_id]):
                units.union(left_index, right_index)

    grouped: dict[int, list[DatasetExample]] = {}
    for index, example in enumerate(examples):
        grouped.setdefault(units.find(index), []).append(example)

    recomputed_ids: dict[str, str] = {}
    calibration_components: list[tuple[int, bytes, bytes, str, list[DatasetExample]]] = []
    for members in grouped.values():
        member_ids = [example.example_id for example in members]
        splits = {example.split for example in members}
        if len(splits) > 1:
            raise PackageError("recomputed component crosses train/calibration splits", code="split_leakage")
        if any(metadata[example.example_id].synthetic for example in members) and any(
            example.split != Split.TRAIN for example in members
        ):
            raise PackageError("synthetic examples must be train-only", code="split_leakage")
        component_id = _component_id(member_ids)
        for example in members:
            recomputed_ids[example.example_id] = component_id
        if splits == {Split.CALIBRATION}:
            parts = {calibration_parts[example.example_id] for example in members}
            if len(parts) > 1:
                raise PackageError("calibration fit and check components cross", code="calibration_partition_crossing")
            priority = _fnv1a_priority(
                str(split_proof["policy_version"]),
                str(split_proof["seed"]),
                _canonical_component_key(member_ids),
            )
            min_source_group = min((example.source_group_id for example in members), key=_utf8_bytes)
            min_example_id = min(member_ids, key=_utf8_bytes)
            calibration_components.append(
                (
                    priority,
                    min_source_group.encode("utf-8"),
                    min_example_id.encode("utf-8"),
                    component_id,
                    members,
                )
            )

    for example in examples:
        if metadata[example.example_id].component_id != recomputed_ids[example.example_id]:
            raise PackageError("companion component_id does not match recomputed component", code="component_id_mismatch")

    calibration_components.sort(key=lambda item: (item[0], item[1], item[2]))
    fit_group_count = (len(calibration_components) + 1) // 2
    for position, component in enumerate(calibration_components):
        expected_part = "fit" if position < fit_group_count else "check"
        for example in component[4]:
            if calibration_parts[example.example_id] != expected_part:
                raise PackageError(
                    "calibration_part does not match recomputed calibration order",
                    code="calibration_partition_mismatch",
                )

    return DevelopmentSubsetPackage(
        package_id=str(manifest["package_id"]),
        package_version=str(manifest["package_version"]),
        resolver=resolver,
        examples=tuple(examples),
        companion_metadata=metadata,
        strata=strata,
        calibration_parts=calibration_parts,
        documents=documents,
        content_manifest=content_by_example,
        split_proof=split_proof,
    )


def build_development_artifacts(package_dir: str | Path, *, training_config: Any | None = None) -> Any:
    """Train/calibrate from a development_subset package without test access.

    Returns the debug-compatible ``_Built`` carrier so callers can persist it
    with ``write_artifacts``; no test split, labels, or gold spans are read.
    """
    from . import debug as _debug
    from ._canonical import sha256_hex
    from .calibration import (
        CALIBRATION_REPORT_SCHEMA,
        calibration_report_bytes,
        fit_calibrator,
    )
    from .training import LinearTrainer

    package = load_development_subset(package_dir)
    encoder_artifact = _debug._encoder_artifact()
    encoder_bytes = _debug.canonical_json(encoder_artifact.to_dict())

    encoder = _debug.HashingEncoder(encoder_artifact, sha256_hex(encoder_bytes))
    feature_map: dict[str, dict[str, float]] = {}
    not_evaluated: dict[str, bool] = {}
    not_evaluated_reasons: dict[str, str] = {}
    for example in package.examples:
        try:
            feature_map[example.example_id] = extract_pair_features_for_submissions(
                encoder,
                example.left_id,
                package.documents[example.left_id],
                example.right_id,
                package.documents[example.right_id],
            )
        except FeatureError as exc:
            if exc.code != "required_signal_unavailable":
                raise
            not_evaluated[example.example_id] = True
            not_evaluated_reasons[example.example_id] = exc.code
    train_examples = [example for example in package.examples if example.split == Split.TRAIN]
    # The default development scorer is trained here on the approved v1 feature
    # names and explicitly declares the versioned contract/missingness rule
    # accepted by Core v1. The committed parity fixture is kept unchanged and
    # remains declaration-free parity-only. This hashed-encoder development
    # artifact still supplies no real-data or production evidence.
    effective_training_config = training_config or _replace_dataclass(
        _debug.TRAINING_CONFIG,
        feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
        missingness_rule=V1_MISSINGNESS_RULE,
    )
    trainer = LinearTrainer(
        {
            example.example_id: feature_map[example.example_id]
            for example in train_examples
            if example.example_id in feature_map
        },
        config=effective_training_config,
    )
    scorer = trainer.train(train_examples, not_evaluated=not_evaluated)
    if effective_training_config.feature_schema_version is not None or effective_training_config.missingness_rule is not None:
        if not scorer.is_v1_compatible or tuple(sorted(scorer.feature_names)) != V1_FEATURE_NAMES:
            raise ArtifactError(
                "declared development scorer does not match the fixed v1 feature contract",
                code="feature_schema_mismatch",
            )
    train_exclusions = dict(trainer.exclusions)
    scorer_bytes = _debug.canonical_json(scorer.artifact.to_dict())
    scorer_file_sha256 = sha256_hex(scorer_bytes)
    if scorer_file_sha256 != scorer.artifact_sha256:
        raise ArtifactError(
            "scorer artifact bytes do not match the scorer hash",
            code="artifact_hash_mismatch",
        )
    calibration_examples = [example for example in package.examples if example.split == Split.CALIBRATION]
    calibration_synthetic = {
        example.example_id: package.companion_metadata[example.example_id].synthetic
        for example in calibration_examples
    }
    # Synthetic and not_evaluated calibration rows are excluded before scoring:
    # no score is computed for rows that can never enter fitting or denominators.
    calibration_scores = {
        example.example_id: scorer.score(feature_map[example.example_id])
        for example in calibration_examples
        if not not_evaluated.get(example.example_id, False)
        and not calibration_synthetic.get(example.example_id, False)
        and example.label != Label.UNCERTAIN
    }
    calibrator, report = fit_calibrator(
        calibration_examples,
        calibration_scores,
        strata=package.strata,
        calibration_parts=package.calibration_parts,
        synthetic=calibration_synthetic,
        not_evaluated=not_evaluated,
        component_ids={example.example_id: package.companion_metadata[example.example_id].component_id or "" for example in calibration_examples},
        artifact_id=_debug.CALIBRATOR_ARTIFACT_ID,
        version="1.1.0",
        scorer_artifact_id=scorer.artifact_id,
        scorer_artifact_sha256=scorer_file_sha256,
        scorer_schema=scorer.artifact.schema,
        scorer_features=scorer.feature_names,
    )
    calibrator_bytes = _debug.canonical_json(calibrator.artifact.to_dict())
    calibrator_file_sha256 = sha256_hex(calibrator_bytes)
    if (
        calibrator_file_sha256 != calibrator.artifact_sha256
        or report.artifact_id != calibrator.artifact_id
        or report.artifact_sha256 != calibrator_file_sha256
        or report.scorer is None
        or report.scorer.artifact_id != scorer.artifact_id
        or report.scorer.artifact_sha256 != scorer_file_sha256
        or report.scorer.schema != scorer.artifact.schema
        or report.scorer.features != scorer.feature_names
    ):
        raise ArtifactError(
            "calibration report is not bound to the original artifact and scorer bytes",
            code="calibration_report_artifact_mismatch",
        )
    report_bytes = calibration_report_bytes(report)
    report_sha256 = sha256_hex(report_bytes)
    exclusions = DevelopmentBuildExclusions(
        train=train_exclusions,
        calibration=dict(report.excluded),
        not_evaluated_reasons=not_evaluated_reasons,
    )
    lock_hash = _debug.normalized_text_sha256((_debug._package_root() / "uv.lock").read_bytes())
    protocol_hash = _debug.normalized_text_sha256((_debug._package_root() / "evaluation-protocol.md").read_bytes())
    default_config = _debug.EvaluationConfig()
    manifest = {
        "schema": "homework-model.artifact-manifest/1",
        "manifest_version": "1.0.0",
        "fixture_id": package.package_id,
        "scope": "development_subset package train/calibration only; not a locked-test evaluation",
        "evaluator_version": _debug.EVALUATOR_VERSION,
        "artifacts": {
            "encoder": {"file": "encoder.json", "artifact_id": encoder.artifact_id, "sha256": encoder.artifact_sha256},
            "scorer": {"file": "scorer.json", "artifact_id": scorer.artifact_id, "sha256": scorer.artifact_sha256},
            "calibrator": {"file": "calibrator.json", "artifact_id": calibrator.artifact_id, "sha256": calibrator_file_sha256},
            "calibration_report": {
                "file": "calibration_report.json",
                "schema": CALIBRATION_REPORT_SCHEMA,
                "sha256": report_sha256,
                "artifact_id": report.artifact_id,
                "artifact_sha256": report.artifact_sha256,
            },
        },
        "seeds": {"training": 0, "evaluation_bootstrap": default_config.bootstrap_seed},
        "tolerance": dict(_debug.TOLERANCE),
        "python_requires": ">=3.11",
        "parity_python": "3.12",
        "runtime": "python-stdlib-only",
        "uv_lock_sha256": lock_hash,
        "protocol_version": "1.1.0",
        "protocol_sha256": protocol_hash,
        "ablation_families": list(_debug.REQUIRED_ABLATION_FAMILIES),
        "evaluation_config": {
            "bootstrap_resamples": default_config.bootstrap_resamples,
            "bootstrap_seed": default_config.bootstrap_seed,
            "confidence_level": default_config.confidence_level,
            "review_budget_k": default_config.review_budget_k,
            "review_capacity": default_config.review_capacity,
            "fixed_precision": default_config.fixed_precision,
            "min_group_size": default_config.min_group_size,
        },
        "calibration_quality_status": report.quality.status,
        "train_exclusions": dict(train_exclusions),
        "calibration_exclusions": dict(report.excluded),
        "supported_strata": list(report.supported_strata),
        "unsupported_strata": list(report.unsupported_strata),
    }
    return _debug._Built(
        encoder=encoder,
        scorer=scorer,
        calibrator=calibrator,
        report=report,
        exclusions=exclusions,
        manifest=manifest,
        file_bytes={
            "encoder.json": encoder_bytes,
            "scorer.json": scorer_bytes,
            "calibrator.json": calibrator_bytes,
            "calibration_report.json": report_bytes,
            "manifest.json": _debug.canonical_json(manifest),
        },
        examples=list(package.examples),
        metadata=dict(package.companion_metadata),
        feature_map=feature_map,
    )
