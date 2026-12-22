"""Read-only development_subset package ingestion for model training/calibration.

This path is deliberately separate from the synthetic ``freeze`` debug helper:
it accepts only ``package_kind == "development_subset"`` packages, refuses any
test-split row or test-keyed split proof, and never reads test labels/content.
"""

from __future__ import annotations

import json
from dataclasses import replace as _replace_dataclass
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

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


def _read_json(path: Path, name: str) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PackageError(f"{name} is malformed", code="malformed_package") from exc


def _contains_test_key(value: Any) -> bool:
    if isinstance(value, Mapping):
        if "test" in value:
            return True
        return any(_contains_test_key(item) for item in value.values())
    if isinstance(value, (list, tuple)):
        return any(_contains_test_key(item) for item in value)
    return False


def load_development_subset(package_dir: str | Path) -> DevelopmentSubsetPackage:
    """Validate and load one locked ``development_subset`` package."""
    resolver = PilotPackageResolver(package_dir)
    manifest = resolver.manifest
    if manifest.get("package_kind") != "development_subset":
        raise PackageError("model training accepts development_subset packages only", code="not_development_subset")
    root = Path(package_dir).resolve()
    exchange = _read_json(root / "exchange.json", "exchange.json")
    companion = _read_json(root / "companion_metadata.json", "companion_metadata.json")
    content_manifest = _read_json(root / "content_manifest.json", "content_manifest.json")
    split_proof = _read_json(root / "split_proof.json", "split_proof.json")
    if not isinstance(exchange, Mapping) or not isinstance(exchange.get("examples"), list):
        raise PackageError("exchange.json examples are missing", code="invalid_exchange")
    if not isinstance(companion, Mapping) or not isinstance(content_manifest, Mapping):
        raise PackageError("companion or content manifest is malformed", code="malformed_package")
    if not isinstance(split_proof, Mapping):
        raise PackageError("split proof is malformed", code="malformed_package")
    if _contains_test_key(split_proof):
        raise PackageError("development_subset split proof contains test keys", code="test_split_not_allowed")
    counts = split_proof.get("counts_by_split")
    if isinstance(counts, Mapping) and "test" in counts:
        raise PackageError("development_subset split proof includes test counts", code="test_split_not_allowed")
    if counts is not None and not isinstance(counts, Mapping):
        raise PackageError("split proof counts are malformed", code="malformed_package")

    submissions = {str(entry["submission_id"]): entry for entry in manifest["submissions"]}
    files_by_submission: dict[str, dict[str, Mapping[str, Any]]] = {
        submission_id: {str(f["file_id"]): f for f in entry["files"]}
        for submission_id, entry in submissions.items()
    }
    examples: list[DatasetExample] = []
    seen: set[str] = set()
    for row in exchange["examples"]:
        if not isinstance(row, Mapping) or set(row) != set(_EXCHANGE_FIELDS):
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
        if example.split not in (Split.TRAIN, Split.CALIBRATION):
            raise PackageError("exchange row is outside train/calibration", code="split_lock_violation")
        examples.append(example)
    if not examples:
        raise PackageError("development_subset has no examples", code="empty_exchange")

    metadata: dict[str, CompanionMetadata] = {}
    strata: dict[str, dict[str, str]] = {}
    calibration_parts: dict[str, str] = {}
    for example in examples:
        entry = companion.get(example.example_id)
        if not isinstance(entry, Mapping):
            raise PackageError("companion metadata missing for an example", code="missing_companion_metadata")
        for field in ("hard_negative_class", "synthetic", "adjudication_id", "component_id", "stratum", "calibration_part"):
            if field not in entry:
                raise PackageError("companion metadata is incomplete", code="invalid_companion_metadata")
        if not isinstance(entry["synthetic"], bool) or not isinstance(entry["adjudication_id"], str) or not entry["adjudication_id"]:
            raise PackageError("companion metadata fields are invalid", code="invalid_companion_metadata")
        if not isinstance(entry["component_id"], str) or not entry["component_id"]:
            raise PackageError("companion metadata requires component_id", code="missing_component_id")
        raw_class = entry["hard_negative_class"]
        try:
            hard = HardNegativeClass(raw_class) if raw_class is not None else None
        except ValueError as exc:
            raise PackageError("invalid hard_negative_class", code="invalid_companion_metadata") from exc
        metadata[example.example_id] = CompanionMetadata(hard, entry["synthetic"], entry["adjudication_id"], entry["component_id"])
        raw_stratum = entry["stratum"]
        if not isinstance(raw_stratum, Mapping) or set(raw_stratum) != set(_STRATUM_KEYS):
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

    fit_component_ids: set[str] = set()
    check_component_ids: set[str] = set()
    fit_example_count = 0
    check_example_count = 0
    for example in examples:
        if example.split != Split.CALIBRATION:
            continue
        component_id = metadata[example.example_id].component_id
        if calibration_parts[example.example_id] == "fit":
            fit_component_ids.add(component_id)
            fit_example_count += 1
        else:
            check_component_ids.add(component_id)
            check_example_count += 1
    if fit_component_ids & check_component_ids:
        raise PackageError(
            "calibration fit and check components cross", code="calibration_partition_crossing"
        )
    proof_fit_ids = split_proof.get("calibration_fit_component_ids")
    proof_check_ids = split_proof.get("calibration_check_component_ids")
    if not isinstance(proof_fit_ids, list) or not isinstance(proof_check_ids, list):
        raise PackageError(
            "split proof calibration component IDs are missing",
            code="calibration_partition_mismatch",
        )
    for values in (proof_fit_ids, proof_check_ids):
        if any(not isinstance(value, str) or not value for value in values):
            raise PackageError(
                "split proof calibration component IDs are malformed",
                code="malformed_package",
            )
        if len(set(values)) != len(values):
            raise PackageError(
                "split proof calibration component IDs contain duplicates",
                code="malformed_package",
            )
    if set(proof_fit_ids) & set(proof_check_ids):
        raise PackageError(
            "split proof calibration components cross", code="calibration_partition_crossing"
        )
    if set(proof_fit_ids) != fit_component_ids or set(proof_check_ids) != check_component_ids:
        raise PackageError(
            "split proof calibration components do not match rows",
            code="calibration_partition_mismatch",
        )
    proof_counts = {
        "calibration_fit_group_count": len(fit_component_ids),
        "calibration_check_group_count": len(check_component_ids),
        "calibration_fit_example_count": fit_example_count,
        "calibration_check_example_count": check_example_count,
    }
    for field, expected in proof_counts.items():
        if field in split_proof:
            value = split_proof[field]
            if isinstance(value, bool) or not isinstance(value, int) or value != expected:
                raise PackageError(
                    "split proof calibration counts do not match rows",
                    code="calibration_partition_mismatch",
                )

    entries = content_manifest.get("entries")
    if not isinstance(entries, list):
        raise PackageError("content manifest entries are missing", code="malformed_package")
    by_example: dict[str, dict[str, Mapping[str, Any]]] = {}
    for entry in entries:
        if not isinstance(entry, Mapping):
            raise PackageError("content manifest entry is malformed", code="malformed_package")
        for field in ("example_id", "side", "file_id", "cohort_id", "content_sha256", "byte_length"):
            if field not in entry:
                raise PackageError("content manifest entry is incomplete", code="malformed_package")
        if entry["side"] not in ("left", "right"):
            raise PackageError("content manifest side is invalid", code="malformed_package")
        by_example.setdefault(entry["example_id"], {})[entry["side"] + ":" + entry["file_id"]] = entry
    documents: dict[str, str] = {}
    content_by_example: dict[str, Mapping[str, Mapping[str, Any]]] = {}
    for example in examples:
        side_entries = by_example.get(example.example_id, {})
        content_by_example[example.example_id] = side_entries
        for side, submission_id in (("left", example.left_id), ("right", example.right_id)):
            if submission_id not in submissions:
                raise PackageError("exchange references an unknown submission", code="out_of_scope_submission")
            manifest_files = files_by_submission[submission_id]
            pieces: list[str] = []
            for file_id, manifest_file in manifest_files.items():
                key = side + ":" + file_id
                content_entry = side_entries.get(key)
                if content_entry is None:
                    raise PackageError("content manifest lacks an example side/file entry", code="missing_content_manifest_entry")
                if content_entry["content_sha256"] != manifest_file["content_sha256"] or content_entry["byte_length"] != manifest_file["byte_length"]:
                    raise PackageError("content manifest conflicts with manifest file entry", code="digest_mismatch")
                try:
                    raw = resolver.resolve(file_id)
                    pieces.append(raw.decode("utf-8"))
                except (PackageError, UnicodeDecodeError, OSError) as exc:
                    raise PackageError("development package content is unreadable", code="resolver_failure") from exc
            documents[submission_id] = "\n".join(pieces)
    return DevelopmentSubsetPackage(
        package_id=str(manifest["package_id"]),
        package_version=str(manifest["package_version"]),
        resolver=resolver,
        examples=tuple(examples),
        companion_metadata=metadata,
        strata=strata,
        calibration_parts=calibration_parts,
        documents=documents,
        content_manifest={key: dict(value) for key, value in content_by_example.items()},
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
