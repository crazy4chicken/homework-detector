"""Local, train-only orchestration of the frozen-base and LoRA candidate arms.

The orchestrator composes existing, independently verified components:
read-only package access, the preregistered inner-validation partition,
optional offline LoRA training, v1 regularized logistic scoring, tie-grouped
average precision, frozen inference-cost records, and the deterministic
selection rule.

Every output is deliberately marked ``synthetic_structural_only``. This
module produces no formal M3 selection claim: real runs remain gated on the
M2 grouped split lock, the real train package, and maintainer confirmation of
the proposed LoRA configuration.
"""

from __future__ import annotations

import copy
import json
import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, replace
from pathlib import Path
from types import MappingProxyType
from typing import Any

from ._canonical import canonical_json, sha256_hex
from .boundary import MediaType
from .dataset import CompanionMetadata, DatasetExample, Label, Split
from .errors import ArtifactError, FeatureError, SplitLeakageError, TrainingError, ValidationError
from .evaluation import _average_precision, _rows_for
from .features import (
    FEATURE_NAMES,
    PairFeatureInput,
    extract_pair_features_batch,
    normalize_for_features,
)
from .formal_selection import (
    SELECTION_DECISION_SCHEMA,
    CandidateValidation,
    InferenceCostMeasurement,
    InnerValidationPartition,
    SelectionProtocol,
    build_inner_validation_partition,
    load_inference_cost_measurement,
    measure_inference_cost,
    save_inference_cost_measurement,
    select_deployment_candidate,
)
from .lora import LoraTrainingConfig, LoraTrainingExample, LoraTrainingResult, train_lora_adapter
from .pilot_package import PilotPackageResolver
from .pretrained import load_pretrained_encoder
from .scoring import (
    V1_FEATURE_SCHEMA_VERSION,
    V1_MISSINGNESS_RULE,
    LinearScorer,
)
from .selection import _exact_hash_score, _lexical_fuzzy_score
from .training import LinearTrainer, TrainingConfig

__all__ = [
    "CANDIDATE_EXPERIMENT_SCHEMA",
    "CANDIDATE_EXPERIMENT_SCOPE",
    "FROZEN_BASE_CANDIDATE_ID",
    "LORA_CANDIDATE_ID",
    "CandidateExperimentPlan",
    "CandidateExperimentRun",
    "capture_and_measure_candidate",
    "LockedTrainRows",
    "TrainedCandidateEncoders",
    "load_locked_train_rows",
    "measure_and_select_candidate",
    "measure_candidate_inference_costs",
    "plan_candidate_experiment",
    "run_candidate_experiment",
    "select_candidate_experiment",
    "train_candidate_encoders",
]

CANDIDATE_EXPERIMENT_SCHEMA = "homework-model.candidate-experiment-orchestrator/1"
CANDIDATE_EXPERIMENT_SCOPE = "synthetic_structural_only"
FROZEN_BASE_CANDIDATE_ID = "frozen-base-logistic-v1"
LORA_CANDIDATE_ID = "lora-logistic-v1"

_TRAIN_DATA_SCHEMA = "homework-model.locked-train-rows/1"
_WORKLOAD_SCHEMA = "homework-model.candidate-inference-workload/1"
_PAIR_BATCH_SIZE = 16
_CHUNK_BATCH_SIZE = 16
_SIMPLE_BASELINE_IDS = ("exact_hash_baseline", "lexical_fuzzy_baseline")
_COMPLETE_STATUS = "structural_orchestration_complete_not_formal_selection"
_VALIDATION_ONLY_STATUS = "structural_validation_complete_cost_not_measured"


def _hex64(value: object) -> bool:
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(character in "0123456789abcdef" for character in value)
    )


def _media_value(value: object) -> str:
    if isinstance(value, MediaType):
        return value.value
    try:
        return MediaType(str(value)).value
    except ValueError as exc:
        raise ValidationError("train submission media_type is invalid", code="invalid_locked_train_rows") from exc


def _train_data_body(
    examples: Sequence[DatasetExample],
    metadata: Mapping[str, CompanionMetadata],
    documents: Mapping[str, str],
    media_types: Mapping[str, str],
) -> dict[str, Any]:
    return {
        "schema": _TRAIN_DATA_SCHEMA,
        "examples": [
            {
                "example_id": example.example_id,
                "left_id": example.left_id,
                "right_id": example.right_id,
                "label": example.label.value,
                "split": example.split.value,
                "source_group_id": example.source_group_id,
                "hard_negative_class": (
                    metadata[example.example_id].hard_negative_class.value
                    if metadata[example.example_id].hard_negative_class is not None
                    else None
                ),
                "synthetic": metadata[example.example_id].synthetic,
                "adjudication_id": metadata[example.example_id].adjudication_id,
                "component_id": metadata[example.example_id].component_id,
            }
            for example in examples
        ],
        "documents": {key: documents[key] for key in sorted(documents)},
        "media_types": {key: media_types[key] for key in sorted(media_types)},
    }


@dataclass(frozen=True, slots=True)
class LockedTrainRows:
    """Validated train-only rows, companion metadata and train-side content.

    ``load_locked_train_rows`` is the trusted package boundary. The public
    constructor also accepts explicit typed synthetic rows for structural tests.
    Calibration/test records are never fields of this object.
    """

    package_id: str
    package_version: str
    manifest_sha256: str
    split_proof_sha256: str
    examples: tuple[DatasetExample, ...]
    companion_metadata: Mapping[str, CompanionMetadata]
    documents: Mapping[str, str]
    media_types: Mapping[str, str]
    training_data_sha256: str = ""

    def __post_init__(self) -> None:
        for field in ("package_id", "package_version"):
            if not isinstance(getattr(self, field), str) or not getattr(self, field).strip():
                raise ValidationError(f"{field} must be a non-empty string", code="invalid_locked_train_rows")
        if not _hex64(self.manifest_sha256) or not _hex64(self.split_proof_sha256):
            raise ValidationError(
                "package manifest and split-proof digests must be lowercase SHA-256 values",
                code="invalid_locked_train_rows",
            )
        if isinstance(self.examples, (str, bytes, bytearray)) or not isinstance(self.examples, Sequence):
            raise ValidationError("examples must be typed train rows", code="invalid_locked_train_rows")
        examples = tuple(self.examples)
        if not examples:
            raise ValidationError("locked train rows are empty", code="empty_locked_train_rows")
        if not isinstance(self.companion_metadata, Mapping):
            raise ValidationError("companion_metadata must be a mapping", code="invalid_locked_train_rows")
        if not isinstance(self.documents, Mapping) or not isinstance(self.media_types, Mapping):
            raise ValidationError("train documents and media types must be mappings", code="invalid_locked_train_rows")
        seen: set[str] = set()
        side_ids: set[str] = set()
        for example in examples:
            if not isinstance(example, DatasetExample):
                raise ValidationError("examples must contain DatasetExample records", code="invalid_locked_train_rows")
            if example.split != Split.TRAIN:
                raise SplitLeakageError("candidate experiments accept locked train rows only", code="split_lock_violation")
            if example.example_id in seen:
                raise ValidationError("duplicate train example_id", code="duplicate_example_id")
            seen.add(example.example_id)
            side_ids.update((example.left_id, example.right_id))
            metadata = self.companion_metadata.get(example.example_id)
            if not isinstance(metadata, CompanionMetadata):
                raise ValidationError("train companion metadata is missing or invalid", code="invalid_locked_train_rows")
            if not isinstance(metadata.synthetic, bool):
                raise ValidationError("train synthetic flag must be boolean", code="invalid_locked_train_rows")
        if set(self.companion_metadata) != seen:
            raise ValidationError(
                "companion metadata must cover exactly the locked train rows", code="invalid_locked_train_rows"
            )
        if set(self.documents) != side_ids or set(self.media_types) != side_ids:
            raise ValidationError(
                "documents and media types must cover exactly the train-side submissions",
                code="invalid_locked_train_rows",
            )
        for side_id in side_ids:
            if not isinstance(self.documents[side_id], str):
                raise ValidationError("train documents must be strings", code="invalid_locked_train_rows")
            _media_value(self.media_types[side_id])
        ordered = tuple(sorted(examples, key=lambda example: example.example_id))
        metadata_copy = MappingProxyType(
            {example.example_id: self.companion_metadata[example.example_id] for example in ordered}
        )
        documents_copy = MappingProxyType({key: self.documents[key] for key in sorted(self.documents)})
        media_copy = MappingProxyType({key: _media_value(self.media_types[key]) for key in sorted(self.media_types)})
        digest = sha256_hex(canonical_json(_train_data_body(ordered, metadata_copy, documents_copy, media_copy)))
        object.__setattr__(self, "examples", ordered)
        object.__setattr__(self, "companion_metadata", metadata_copy)
        object.__setattr__(self, "documents", documents_copy)
        object.__setattr__(self, "media_types", media_copy)
        object.__setattr__(self, "training_data_sha256", digest)


def load_locked_train_rows(package_dir: str | Path) -> LockedTrainRows:
    """Validate a read-only subset and resolve content for train rows only.

    Package preflight validates the visible metadata of all rows without
    reading their content. This function then resolves only files used by
    ``train`` rows; calibration-only files are never opened and calibration or
    test examples are never returned.
    """
    from .development_package import preflight_development_subset

    resolver = PilotPackageResolver(package_dir)
    preflight = preflight_development_subset(resolver)
    manifest = preflight.manifest
    rows = tuple(example for example in preflight.examples if example.split == Split.TRAIN)
    if not rows:
        raise ValidationError("development subset has no train rows", code="empty_locked_train_rows")
    metadata = {example.example_id: preflight.metadata[example.example_id] for example in rows}
    side_ids = sorted({side for example in rows for side in (example.left_id, example.right_id)})
    documents: dict[str, str] = {}
    media_types: dict[str, str] = {}
    for submission_id in side_ids:
        entries = preflight.files_by_submission[submission_id]
        # Resolve in manifest file order and join with newlines, exactly as the
        # existing full development loader joins each submission's files.
        ordered_entries = list(entries.values())
        pieces: list[str] = []
        for entry in ordered_entries:
            raw = resolver.resolve(str(entry["file_id"]))
            try:
                pieces.append(raw.decode("utf-8"))
            except UnicodeDecodeError as exc:
                raise ValidationError("train document is not valid UTF-8", code="invalid_locked_train_rows") from exc
        documents[submission_id] = "\n".join(pieces)
        declared = {str(entry["media_type"]) for entry in ordered_entries}
        if len(declared) == 1:
            media_types[submission_id] = _media_value(next(iter(declared)))
        else:
            media_types[submission_id] = MediaType.MIXED.value
    return LockedTrainRows(
        package_id=str(manifest["package_id"]),
        package_version=str(manifest["package_version"]),
        manifest_sha256=sha256_hex(canonical_json(dict(manifest))),
        split_proof_sha256=sha256_hex(canonical_json(dict(preflight.split_proof))),
        examples=rows,
        companion_metadata=metadata,
        documents=documents,
        media_types=media_types,
    )


@dataclass(frozen=True, slots=True)
class CandidateExperimentPlan:
    """Data, preregistered protocol, and the inner-validation partition fixed first."""

    protocol: SelectionProtocol
    partition: InnerValidationPartition
    data: LockedTrainRows

    def to_dict(self) -> dict[str, Any]:
        return {
            "protocol": self.protocol.artifact(),
            "partition": self.partition.to_dict(),
            "data": {
                "package_id": self.data.package_id,
                "package_version": self.data.package_version,
                "manifest_sha256": self.data.manifest_sha256,
                "split_proof_sha256": self.data.split_proof_sha256,
                "training_data_sha256": self.data.training_data_sha256,
            },
        }


def plan_candidate_experiment(
    data: LockedTrainRows, *, protocol: SelectionProtocol | None = None
) -> CandidateExperimentPlan:
    """Fix the component-disjoint inner split before loading or fitting any arm."""
    if not isinstance(data, LockedTrainRows):
        raise ValidationError("data must be LockedTrainRows", code="invalid_candidate_experiment_data")
    proto = protocol if protocol is not None else SelectionProtocol()
    if not isinstance(proto, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    partition = build_inner_validation_partition(data.examples, data.companion_metadata, protocol=proto)
    return CandidateExperimentPlan(protocol=proto, partition=partition, data=data)


@dataclass(frozen=True, slots=True)
class TrainedCandidateEncoders:
    """Loaded frozen base and the matched LoRA encoder for scoring.

    Dependency-free structural tests may inject deterministic encoder doubles
    with ``lora_training=None``. The public training entry point always fills
    the real LoRA result and its frozen training provenance.
    """

    base_encoder: Any
    lora_encoder: Any
    lora_training: LoraTrainingResult | None = None


def train_candidate_encoders(
    plan: CandidateExperimentPlan,
    snapshot: str | Path,
    *,
    lora_config: LoraTrainingConfig | None = None,
    adapter_dir: str | Path | None = None,
    model_id: str | None = None,
    revision: str | None = None,
    expected_base_sha256: str | None = None,
    device: str = "auto",
) -> TrainedCandidateEncoders:
    """Load the base using the shared device policy, then train LoRA on that resolved device."""
    if not isinstance(plan, CandidateExperimentPlan):
        raise ValidationError("plan must be a CandidateExperimentPlan", code="invalid_candidate_experiment_plan")
    cfg = lora_config if lora_config is not None else LoraTrainingConfig()
    if not isinstance(cfg, LoraTrainingConfig):
        raise ValidationError("lora_config must be a LoraTrainingConfig", code="invalid_lora_config")
    base = load_pretrained_encoder(
        snapshot,
        model_id=model_id,
        revision=revision,
        expected_artifact_sha256=expected_base_sha256,
        device=device,
    )
    data = plan.data
    train_components = set(plan.partition.inner_train_component_ids)
    rows: list[LoraTrainingExample] = []
    for example in data.examples:
        component_id = data.companion_metadata[example.example_id].component_id
        if component_id not in train_components:
            continue
        assert component_id is not None
        rows.append(
            LoraTrainingExample(
                example_id=example.example_id,
                left_text=data.documents[example.left_id],
                right_text=data.documents[example.right_id],
                label=example.label,
                split=example.split,
                component_id=component_id,
                synthetic=data.companion_metadata[example.example_id].synthetic,
            )
        )
    result = train_lora_adapter(
        snapshot,
        rows,
        plan.partition,
        config=cfg,
        protocol=plan.protocol,
        adapter_dir=adapter_dir,
        model_id=model_id,
        revision=revision,
        expected_base_sha256=base.artifact_sha256,
        # Resolve once when loading the control, then train the treatment on
        # that same concrete device; no second auto selection or fallback.
        device=base.device,
    )
    if (
        result.encoder.base_artifact_id != base.artifact_id
        or result.encoder.base_artifact_sha256 != base.artifact_sha256
    ):
        raise ArtifactError("LoRA arm does not share the frozen base identity", code="experiment_base_encoder_mismatch")
    if result.encoder.device != base.device:
        raise ArtifactError(
            "LoRA training resolved a different device than the frozen-base control",
            code="experiment_device_mismatch",
        )
    return TrainedCandidateEncoders(base_encoder=base, lora_encoder=result.encoder, lora_training=result)


def _pair_media_type(data: LockedTrainRows, example: DatasetExample) -> MediaType:
    left = data.media_types[example.left_id]
    right = data.media_types[example.right_id]
    if left == right and left != MediaType.MIXED.value:
        return MediaType(left)
    return MediaType.MIXED


def _pair_input(data: LockedTrainRows, example: DatasetExample) -> PairFeatureInput:
    return PairFeatureInput(
        left_submission_id=example.left_id,
        left_text=data.documents[example.left_id],
        right_submission_id=example.right_id,
        right_text=data.documents[example.right_id],
        media_type=_pair_media_type(data, example),
    )


@dataclass(frozen=True, slots=True)
class _ValidationItem:
    example: DatasetExample
    left_text: str
    right_text: str


@dataclass(frozen=True, slots=True)
class _ValidationWorkload:
    items: tuple[_ValidationItem, ...]
    digest: str
    missing_required_signal_ids: tuple[str, ...]

    def summary(self) -> dict[str, Any]:
        return {
            "ordered": True,
            "eligible_pair_count": len(self.items),
            "workload_digest": self.digest,
            "ordered_example_ids": [item.example.example_id for item in self.items],
            "not_evaluated_missing_required_signal": list(self.missing_required_signal_ids),
            "synthetic_rows": 0,
            "calibration_rows": 0,
            "test_rows": 0,
        }


def _build_workload(plan: CandidateExperimentPlan) -> _ValidationWorkload:
    data = plan.data
    by_id = {example.example_id: example for example in data.examples}
    items: list[_ValidationItem] = []
    missing: list[str] = []
    for example_id in plan.partition.inner_validation_example_ids:
        example = by_id[example_id]
        metadata = data.companion_metadata[example_id]
        if example.label == Label.UNCERTAIN or metadata.synthetic:
            raise ValidationError(
                "inner-validation partition contains an ineligible row", code="invalid_inner_validation_partition"
            )
        left_text = data.documents[example.left_id]
        right_text = data.documents[example.right_id]
        if not normalize_for_features(left_text) or not normalize_for_features(right_text):
            missing.append(example_id)
            continue
        items.append(_ValidationItem(example=example, left_text=left_text, right_text=right_text))
    records = [
        {
            "example_id": item.example.example_id,
            "left_id": item.example.left_id,
            "right_id": item.example.right_id,
            "left_text": item.left_text,
            "right_text": item.right_text,
            "label": item.example.label.value,
        }
        for item in items
    ]
    digest = sha256_hex(
        canonical_json(
            {
                "schema": _WORKLOAD_SCHEMA,
                "partition_sha256": plan.partition.partition_sha256,
                "protocol_sha256": plan.protocol.protocol_sha256,
                "ordered_pairs": records,
            }
        )
    )
    return _ValidationWorkload(items=tuple(items), digest=digest, missing_required_signal_ids=tuple(missing))


def _score_workload(
    encoder: Any, scorer: LinearScorer, workload: _ValidationWorkload, data: LockedTrainRows
) -> tuple[float, ...]:
    """Score every frozen ordered workload pair afresh in groups of 16 pairs.

    Intended to be called inside the frozen cost-measurement callback. Nothing
    is cached between group, arm, warm-up or repeat evaluations. Each group
    flattens eligible pair sides into shared encoder calls of at most 16
    chunks, scatters each vector back to its pair by position, and computes
    every pair's fixed features from that pair alone.
    """
    scores: list[float] = []
    for start in range(0, len(workload.items), _PAIR_BATCH_SIZE):
        group = workload.items[start : start + _PAIR_BATCH_SIZE]
        batch_features = extract_pair_features_batch(
            encoder, [_pair_input(data, item.example) for item in group], batch_size=_CHUNK_BATCH_SIZE
        )
        for features in batch_features:
            if tuple(features) != FEATURE_NAMES:
                raise FeatureError("feature extraction changed the fixed feature set", code="feature_contract_violation")
            scores.append(float(scorer.score(features)))
    return tuple(scores)


def _training_config(config: TrainingConfig | None) -> TrainingConfig:
    if config is None:
        # Reuse the fixed synthetic logistic settings, but declare the approved
        # v1 feature/missingness contract instead of leaving a parity-only shape.
        from .debug import TRAINING_CONFIG

        return replace(
            TRAINING_CONFIG,
            feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
            missingness_rule=V1_MISSINGNESS_RULE,
        )
    if not isinstance(config, TrainingConfig):
        raise ValidationError("training_config must be a TrainingConfig", code="invalid_candidate_training_config")
    if (
        config.feature_schema_version != V1_FEATURE_SCHEMA_VERSION
        or config.missingness_rule != V1_MISSINGNESS_RULE
    ):
        raise TrainingError(
            "candidate scorers must declare the exact v1 feature and missingness contract",
            code="invalid_candidate_training_config",
        )
    return config


def _config_dict(config: TrainingConfig) -> dict[str, Any]:
    return {
        "recipe": "regularized_logistic_regression_v1",
        "learning_rate": float(config.learning_rate),
        "iterations": config.iterations,
        "l2": float(config.l2),
        "artifact_id": config.artifact_id,
        "version": config.version,
        "feature_schema_version": config.feature_schema_version,
        "missingness_rule": config.missingness_rule,
        "features": list(FEATURE_NAMES),
        "status": "structural recipe; formal recipe confirmation remains gated",
    }


@dataclass(frozen=True, slots=True)
class _PreparedArm:
    candidate_id: str
    role: str
    encoder: Any
    encoder_artifact_id: str
    encoder_sha256: str
    composed_encoder_artifact_id: str
    composed_encoder_sha256: str
    adapter_artifact_id: str | None
    adapter_sha256: str | None
    scorer: LinearScorer
    validation: CandidateValidation

    def measurement_identity(self) -> dict[str, Any]:
        return {
            "candidate_id": self.candidate_id,
            "encoder_artifact_id": self.encoder_artifact_id,
            "encoder_sha256": self.encoder_sha256,
            "adapter_artifact_id": self.adapter_artifact_id,
            "adapter_sha256": self.adapter_sha256,
            "scorer_sha256": self.scorer.artifact_sha256,
        }


def _normalized_exclusions(trainer: LinearTrainer) -> dict[str, list[str]]:
    return {reason: list(trainer.excluded_example_ids[reason]) for reason in sorted(trainer.excluded_example_ids)}


def _train_features(
    encoder: Any, plan: CandidateExperimentPlan
) -> tuple[dict[str, dict[str, float]], list[DatasetExample]]:
    data = plan.data
    train_components = set(plan.partition.inner_train_component_ids)
    # Include the uncertain rows from inner-train components so the scorer
    # trainer records the same exclusions as adapter training. They are never
    # feature-extracted or fitted.
    examples = [
        example
        for example in data.examples
        if example.example_id in set(plan.partition.inner_train_example_ids)
        or data.companion_metadata[example.example_id].component_id in train_components
    ]
    features: dict[str, dict[str, float]] = {}
    eligible = [example for example in examples if example.label != Label.UNCERTAIN]
    for start in range(0, len(eligible), _PAIR_BATCH_SIZE):
        group = eligible[start : start + _PAIR_BATCH_SIZE]
        try:
            batch_features = extract_pair_features_batch(
                encoder, [_pair_input(data, example) for example in group], batch_size=_CHUNK_BATCH_SIZE
            )
        except FeatureError as exc:
            if exc.code != "required_signal_unavailable":
                raise
            # Preserve the exact trainer-recorded exclusions if one row in the
            # group lacks a required signal: no partial batch is assigned.
            for example in group:
                try:
                    features[example.example_id] = extract_pair_features_batch(
                        encoder, [_pair_input(data, example)], batch_size=_CHUNK_BATCH_SIZE
                    )[0]
                except FeatureError as single_exc:
                    if single_exc.code != "required_signal_unavailable":
                        raise
            continue
        for example, item_features in zip(group, batch_features, strict=True):
            features[example.example_id] = item_features
    # The trainer receives the locked inner-train-component rows, including
    # uncertain and missing-signal rows, so it records the exclusions itself.
    return features, examples


def _fit_arm_scorer(
    plan: CandidateExperimentPlan, encoder: Any, config: TrainingConfig
) -> tuple[LinearScorer, dict[str, list[str]]]:
    features, examples = _train_features(encoder, plan)
    trainer = LinearTrainer(features, config=config)
    scorer = trainer.train(examples)
    if not scorer.is_v1_compatible:
        raise TrainingError("fitted scorer does not declare the v1 contract", code="invalid_candidate_scorer_contract")
    return scorer, _normalized_exclusions(trainer)


def _identity(value: object, name: str, *, hex_value: bool = False) -> str:
    if hex_value:
        if not _hex64(value):
            raise ValidationError(f"{name} must be a lowercase SHA-256 digest", code="invalid_experiment_encoder_identity")
        return str(value)
    if not isinstance(value, str) or not value.strip():
        raise ValidationError(f"{name} must be a non-empty string", code="invalid_experiment_encoder_identity")
    return value


@dataclass(frozen=True, slots=True)
class CandidateExperimentRun:
    """Deterministic validation report plus in-memory arms for the cost stage."""

    report: Mapping[str, Any]
    plan: CandidateExperimentPlan
    arms: tuple[_PreparedArm, ...]
    workload: _ValidationWorkload

    def to_dict(self) -> dict[str, Any]:
        return json.loads(canonical_json(dict(self.report)).decode("utf-8"))


def _lora_training_report(result: LoraTrainingResult) -> dict[str, Any]:
    provenance = dict(result.encoder.provenance)
    return {
        "adapter_artifact_id": result.adapter_id,
        "adapter_sha256": result.adapter_sha256,
        "encoder_artifact_id": result.encoder_artifact_id,
        "encoder_artifact_sha256": result.encoder_artifact_sha256,
        "training_data_sha256": result.training_data_sha256,
        "training_partition_sha256": provenance.get("training_partition_sha256"),
        "training_protocol_sha256": provenance.get("training_protocol_sha256"),
        "included_example_ids": list(result.included_example_ids),
        "exclusions": {reason: list(ids) for reason, ids in sorted(result.exclusions.items())},
        "counts": dict(result.counts),
        "epoch_mean_losses": [float(loss) for loss in result.epoch_mean_losses],
        "training_summary": {
            key: value
            for key, value in sorted(result.compute_cost.items())
            if key != "training_wall_seconds"
        },
        "wall_clock_seconds_included": False,
        "training_config": dict(provenance.get("training_config", {})),
        "status": "structural local adapter training; not real-data evidence",
    }


def run_candidate_experiment(
    plan: CandidateExperimentPlan,
    *,
    trained_encoders: TrainedCandidateEncoders,
    training_config: TrainingConfig | None = None,
) -> CandidateExperimentRun:
    """Fit matched scorers, compute inner-validation AP, and record baselines.

    The partition is already fixed in ``plan`` before this function loads or
    fits anything. Fitting uses inner-train only. Inner-validation raw scores
    are computed fresh from frozen artifacts and never used to fit or tune.
    """
    if not isinstance(plan, CandidateExperimentPlan):
        raise ValidationError("plan must be a CandidateExperimentPlan", code="invalid_candidate_experiment_plan")
    if not isinstance(trained_encoders, TrainedCandidateEncoders):
        raise ValidationError("trained_encoders must be TrainedCandidateEncoders", code="invalid_trained_candidate_encoders")
    config = _training_config(training_config)
    base = trained_encoders.base_encoder
    lora = trained_encoders.lora_encoder
    if not callable(getattr(base, "encode", None)) or not callable(getattr(lora, "encode", None)):
        raise ValidationError("candidate encoders must implement encode", code="invalid_experiment_encoder")
    base_id = _identity(getattr(base, "artifact_id", None), "base encoder artifact_id")
    base_sha = _identity(getattr(base, "artifact_sha256", None), "base encoder artifact_sha256", hex_value=True)
    lora_base_id = _identity(getattr(lora, "base_artifact_id", None), "LoRA base_artifact_id")
    lora_base_sha = _identity(getattr(lora, "base_artifact_sha256", None), "LoRA base_artifact_sha256", hex_value=True)
    adapter_id = _identity(getattr(lora, "adapter_artifact_id", None), "LoRA adapter_artifact_id")
    adapter_sha = _identity(getattr(lora, "adapter_sha256", None), "LoRA adapter_sha256", hex_value=True)
    composed_id = _identity(getattr(lora, "artifact_id", None), "LoRA composed artifact_id")
    composed_sha = _identity(getattr(lora, "artifact_sha256", None), "LoRA composed artifact_sha256", hex_value=True)
    if lora_base_id != base_id or lora_base_sha != base_sha:
        raise ValidationError("LoRA arm is not matched to the frozen base identity", code="experiment_base_encoder_mismatch")
    if composed_id != base_id + "+" + adapter_id:
        raise ValidationError("LoRA composed identity does not bind base and adapter", code="invalid_experiment_lora_identity")
    if composed_sha == base_sha:
        raise ValidationError("LoRA composed digest must differ from the base digest", code="invalid_experiment_lora_identity")
    base_device = getattr(base, "device", None)
    lora_device = getattr(lora, "device", None)
    if (base_device is None) != (lora_device is None) or (
        base_device is not None and base_device != lora_device
    ):
        raise ValidationError(
            "frozen-base and LoRA encoders are not on the same resolved runtime device",
            code="experiment_device_mismatch",
        )

    data = plan.data
    # Fit both arms with the same recipe and the same locked inner-train rows.
    base_scorer, base_exclusions = _fit_arm_scorer(plan, base, config)
    lora_scorer, lora_exclusions = _fit_arm_scorer(plan, lora, config)
    if base_exclusions != lora_exclusions:
        raise TrainingError(
            "frozen-base and LoRA scorer fits excluded different inner-train rows",
            code="matched_training_exclusions_mismatch",
        )
    fixed_features = tuple(sorted(FEATURE_NAMES))
    if (
        tuple(sorted(base_scorer.feature_names)) != fixed_features
        or tuple(sorted(lora_scorer.feature_names)) != fixed_features
    ):
        raise TrainingError(
            "candidate scorer features differ from the fixed five-feature set", code="invalid_candidate_scorer_contract"
        )
    lora_training = trained_encoders.lora_training
    lora_training_report: dict[str, Any]
    if lora_training is not None:
        if not isinstance(lora_training, LoraTrainingResult):
            raise ValidationError("lora_training must be a LoraTrainingResult", code="invalid_trained_candidate_encoders")
        provenance = lora_training.encoder.provenance
        if (
            lora_training.encoder.artifact_id != composed_id
            or lora_training.encoder_artifact_sha256 != composed_sha
            or lora_training.adapter_id != adapter_id
            or lora_training.adapter_sha256 != adapter_sha
            or lora_training.encoder is not lora
        ):
            raise ValidationError(
                "LoRA training provenance does not match the supplied adapted encoder",
                code="invalid_experiment_lora_identity",
            )
        if (
            provenance.get("training_partition_sha256") != plan.partition.partition_sha256
            or provenance.get("training_protocol_sha256") != plan.protocol.protocol_sha256
        ):
            raise ValidationError(
                "LoRA training provenance belongs to a different locked partition or protocol",
                code="invalid_experiment_lora_partition",
            )
        if lora_training.compute_cost.get("device") != lora_device:
            raise ValidationError(
                "LoRA training compute cost does not record the adapted encoder's resolved device",
                code="experiment_device_mismatch",
            )
        base_uncertain = tuple(base_exclusions.get("uncertain", []))
        base_missing = tuple(
            sorted(
                [
                    *base_exclusions.get("missing_required_signal", []),
                    *base_exclusions.get("not_evaluated", []),
                ]
            )
        )
        if (
            tuple(lora_training.exclusions.get("uncertain", ())) != base_uncertain
            or tuple(lora_training.exclusions.get("invalid_missing_text", ())) != base_missing
        ):
            raise TrainingError(
                "LoRA adapter training and the frozen-base control excluded different rows",
                code="matched_training_exclusions_mismatch",
            )
        component_rows = [
            example
            for example in data.examples
            if data.companion_metadata[example.example_id].component_id in set(plan.partition.inner_train_component_ids)
        ]
        expected_uncertain = {
            example.example_id for example in component_rows if example.label == Label.UNCERTAIN
        }
        if set(base_uncertain) != expected_uncertain:
            raise TrainingError(
                "scorer and LoRA exclude different uncertain inner-train rows",
                code="matched_training_exclusions_mismatch",
            )
        inner_train_component_rows = {
            example.example_id
            for example in component_rows
            if example.label != Label.UNCERTAIN
        }
        included = inner_train_component_rows - set(base_missing)
        if set(lora_training.included_example_ids) != included:
            raise TrainingError(
                "LoRA included examples differ from the matched control's fitted rows",
                code="matched_training_exclusions_mismatch",
            )
        lora_training_report = _lora_training_report(lora_training)
    else:
        lora_training_report = {
            "training_provenance_available": False,
            "status": "no LoRA training was performed by this call; injected structural encoders only",
        }

    workload = _build_workload(plan)
    eligible_examples = [item.example for item in workload.items]
    metadata = data.companion_metadata
    arms: list[_PreparedArm] = []
    details: list[dict[str, Any]] = []
    arm_specs = (
        (
            FROZEN_BASE_CANDIDATE_ID,
            "frozen_pretrained_base_control",
            base,
            base_scorer,
            base_id,
            base_sha,
            None,
            None,
            base_id,
            base_sha,
        ),
        (
            LORA_CANDIDATE_ID,
            "lora_adapter_treatment",
            lora,
            lora_scorer,
            base_id,
            base_sha,
            adapter_id,
            adapter_sha,
            composed_id,
            composed_sha,
        ),
    )
    for (
        candidate_id,
        role,
        encoder,
        scorer,
        arm_base_id,
        arm_base_sha,
        arm_adapter_id,
        arm_adapter_sha,
        arm_composed_id,
        arm_composed_sha,
    ) in arm_specs:
        raw_scores = _score_workload(encoder, scorer, workload, data)
        scores_by_id = {item.example.example_id: score for item, score in zip(workload.items, raw_scores, strict=True)}
        average_precision: float | None = None
        average_precision_reason: str | None = None
        eligible_targets = [example.label for example in eligible_examples]
        if (
            Label.COPYING_POSITIVE in eligible_targets
            and any(label != Label.COPYING_POSITIVE for label in eligible_targets)
        ):
            rows = _rows_for(eligible_examples, scores_by_id, metadata)
            average_precision = _average_precision(rows)
            if average_precision is not None and not math.isfinite(average_precision):
                raise TrainingError("average precision is not finite", code="non_finite_average_precision")
        if average_precision is None and eligible_targets:
            average_precision_reason = (
                "inner-validation eligible rows lack a class; raw AP is not reported as a discrimination metric"
            )
        elif average_precision is None:
            average_precision_reason = "no eligible inner-validation pairs"
        status = "ok" if average_precision is not None else "average_precision_unavailable"
        validation = CandidateValidation(
            candidate_id=candidate_id,
            encoder_artifact_id=arm_base_id,
            encoder_sha256=arm_base_sha,
            scorer_sha256=scorer.artifact_sha256,
            status=status,
            average_precision=average_precision,
            adapter_artifact_id=arm_adapter_id,
            adapter_sha256=arm_adapter_sha,
        )
        arm = _PreparedArm(
            candidate_id=candidate_id,
            role=role,
            encoder=encoder,
            encoder_artifact_id=arm_base_id,
            encoder_sha256=arm_base_sha,
            composed_encoder_artifact_id=arm_composed_id,
            composed_encoder_sha256=arm_composed_sha,
            adapter_artifact_id=arm_adapter_id,
            adapter_sha256=arm_adapter_sha,
            scorer=scorer,
            validation=validation,
        )
        arms.append(arm)
        details.append(
            {
                "candidate_id": candidate_id,
                "role": role,
                "deployment_candidate_in_structural_decision": True,
                "status": status,
                "average_precision_unavailable_reason": (
                    None if average_precision is not None else average_precision_reason
                ),
                "average_precision": average_precision,
                "average_precision_kind": (
                    "raw-score tie-grouped step-wise inner-validation average precision; not a probability"
                ),
                "encoder": {
                    "composed_artifact_id": arm_composed_id,
                    "composed_artifact_sha256": arm_composed_sha,
                    "base_artifact_id": arm_base_id,
                    "base_artifact_sha256": arm_base_sha,
                    "adapter_artifact_id": arm_adapter_id,
                    "adapter_sha256": arm_adapter_sha,
                },
                "selection_identity": {
                    "encoder_artifact_id": arm_base_id,
                    "encoder_sha256": arm_base_sha,
                    "adapter_artifact_id": arm_adapter_id,
                    "adapter_sha256": arm_adapter_sha,
                    "scorer_sha256": scorer.artifact_sha256,
                },
                "scorer_artifact": scorer.artifact.to_dict(),
                "scorer_artifact_sha256": scorer.artifact_sha256,
                "training_exclusion_ids": base_exclusions if candidate_id == FROZEN_BASE_CANDIDATE_ID else lora_exclusions,
                "validation_raw_scores": scores_by_id,
                "validation": validation.to_dict(),
            }
        )
    arms_tuple = tuple(arms)
    # Simple baselines keep their fixed definitions and are never deployment
    # candidates or cost-record owners.
    raw_baseline_scores: dict[str, dict[str, float]] = {name: {} for name in _SIMPLE_BASELINE_IDS}
    for item in workload.items:
        example_id = item.example.example_id
        raw_baseline_scores["exact_hash_baseline"][example_id] = _exact_hash_score(
            item.left_text, item.right_text, MediaType.MIXED.value
        )
        raw_baseline_scores["lexical_fuzzy_baseline"][example_id] = _lexical_fuzzy_score(
            item.left_text, item.right_text, MediaType.MIXED.value
        )
    baselines = []
    for baseline_id in _SIMPLE_BASELINE_IDS:
        ap_value: float | None = None
        if (
            Label.COPYING_POSITIVE in eligible_targets
            and any(label != Label.COPYING_POSITIVE for label in eligible_targets)
        ):
            ap_value = _average_precision(_rows_for(eligible_examples, raw_baseline_scores[baseline_id], metadata))
        baselines.append(
            {
                "baseline_id": baseline_id,
                "deployment_eligible": False,
                "uses_encoder": False,
                "uses_trained_scorer": False,
                "status": "ok" if ap_value is not None else "average_precision_unavailable",
                "average_precision": ap_value,
                "raw_scores": raw_baseline_scores[baseline_id],
            }
        )
    plan_summary = plan.to_dict()
    report: dict[str, Any] = {
        "schema": CANDIDATE_EXPERIMENT_SCHEMA,
        "evidence_scope": CANDIDATE_EXPERIMENT_SCOPE,
        "status": _VALIDATION_ONLY_STATUS,
        "formal_selection_claim": False,
        "real_data_effectiveness_claim": False,
        "formal_cost_measurement_claim": False,
        "selection_authority": "none; local structural decision record only, never an M3 freeze or deployment decision",
        "scope_statement": (
            "Synthetic/structural orchestration only. This is not a real-data LoRA run, not formal AP/cost evidence, "
            "and not a formal selection or claim that formal gates passed."
        ),
        "protocol": plan_summary["protocol"],
        "protocol_sha256": plan.protocol.protocol_sha256,
        "partition": plan_summary["partition"],
        "partition_sha256": plan.partition.partition_sha256,
        "data_provenance": plan_summary["data"],
        "candidate_ids_in_stable_order": [arm.candidate_id for arm in arms_tuple],
        "training_config": _config_dict(config),
        "input_schedule": {
            "normalization": "frozen-nfkc-casefold-whitespace-v1-no-instruction",
            "normalized_scalars_per_chunk": 256,
            "overlap_scalars": 64,
            "encoder_call_chunk_cap": _CHUNK_BATCH_SIZE,
            "pair_group_cap_for_cost_callback": _PAIR_BATCH_SIZE,
            "multi_pair_shared_chunk_batching_implemented": True,
            "fused_neural_kernel_implemented": False,
            "multi_pair_batch_encoder_calls": (
                "flatten ordered eligible pair sides in group order; encode up to 16 chunks per shared encoder call; "
                "scatter returned vectors to their own pair by position"
            ),
            "cross_pair_vector_mixing": False,
            "deduplicates_equal_pair_texts": False,
            "pair_text_order": "ascending opaque submission ID; IDs never enter predictive features",
        },
        "matched_comparison": {
            "base_and_lora_share_partition": True,
            "partition_sha256": plan.partition.partition_sha256,
            "protocol_sha256": plan.protocol.protocol_sha256,
            "training_data_sha256": data.training_data_sha256,
            "same_locked_inner_train_rows": True,
            "same_scorer_recipe": True,
            "scorer_training_exclusion_ids": base_exclusions,
            "scorer_exclusions_identical": base_exclusions == lora_exclusions,
            "lora_training": lora_training_report,
            "control_uses_frozen_pretrained_weights": True,
            "frozen_base_snapshot_provenance": (
                {
                    "base_artifact_id": base_id,
                    "base_artifact_sha256": base_sha,
                    "snapshot_sha256": getattr(base, "provenance", {}).get("snapshot_sha256"),
                    "model_id": getattr(base, "provenance", {}).get("model_id"),
                    "model_revision": getattr(base, "provenance", {}).get("model_revision"),
                    "dimension": getattr(base, "dimension", None),
                    "max_tokens": getattr(base, "max_tokens", None),
                }
                if isinstance(getattr(base, "provenance", None), Mapping)
                else {"base_artifact_id": base_id, "base_artifact_sha256": base_sha}
            ),
            "runtime_device_evidence": {
                "base_encoder_device": base_device,
                "lora_encoder_device": lora_device,
                "training_compute_cost_device": (
                    lora_training.compute_cost.get("device")
                    if isinstance(lora_training, LoraTrainingResult)
                    else None
                ),
                "included_in_artifact_identities_or_content_hashes": False,
                "status": (
                    "resolved encoders on the same device"
                    if base_device is not None
                    else "injected structural encoders expose no resolved runtime device"
                ),
            },
            "selection_identity_rule": (
                "encoder_artifact_id/encoder_sha256 bind the base encoder for both arms; a LoRA arm also binds "
                "adapter_artifact_id/adapter_sha256. The combined LoRA encoder identity (base + adapter + training "
                "provenance) is reported separately under each arm's encoder and is not substituted for the base "
                "identity in CandidateValidation or frozen cost records."
            ),
        },
        "deployment_candidates": [arm.validation.to_dict() for arm in arms_tuple],
        "arms": details,
        "simple_baselines": baselines,
        "validation_workload": workload.summary(),
        "synthetic_rows_in_validation_metrics": 0,
        "calibration_rows_used_for_fitting_or_selection": False,
        "test_rows_used_for_fitting_or_selection": False,
        "cohort_anomaly_available": False,
        "structural_limitations": {
            "cohort_anomaly": (
                "No trusted cohort peer reference is produced here. Extraction is called without a peer reference, "
                "so the v1-compatible model receives robust_cohort_anomaly=0 with missingness_flag=1 for every pair. "
                "This preserves the declared missing-anomaly contract; it is not evidence that the anomaly feature "
                "was available or formally evaluated."
            ),
            "pair_batching": (
                "The preregistered cost protocol specifies 16 pairs per inference batch and encoder chunks batched "
                "16 at a time. A cost callback now slices the frozen ordered workload into groups of at most 16 "
                "eligible pairs, flattens those pair sides into shared encoder batches of at most 16 chunks, and "
                "scatters vectors to each pair by position before computing that pair's features. This implements "
                "structured shared batching over the existing encoder call boundary, not a fused neural kernel or "
                "guarantee of zero padding/waste; each pair remains isolated for features. Automatic environment "
                "capture is available separately; no real-data evidence or formal measurement has been produced "
                "by this structural composition."
            ),
            "runtime_environment": (
                "The orchestrator does not infer hardware provenance from validation AP or timings. Automatic "
                "environment capture reads loaded encoder/runtime/process evidence and requires an explicit "
                "no-concurrent-workload acknowledgement; incomplete or non-CPython-3.12 observations fail typed. "
                "Measured device and precision must match the selected loaded arms and cost records remain frozen. "
                "Use capture_and_measure_candidate for automatic capture; measure_candidate_inference_costs still "
                "accepts only an explicit complete environment mapping."
            ),
            "training_configuration": (
                "LoRA defaults are the proposed configuration awaiting maintainer confirmation; the logistic "
                "structural recipe is not a confirmed formal recipe. No formal training, fitting, cost evidence, "
                "selection, calibration, or test evaluation is authorized or claimed by this report."
            ),
        },
        "cost_measurements": {},
        "runtime_environment_capture": None,
        "selection": None,
    }
    canonical_json(report)
    return CandidateExperimentRun(report=report, plan=plan, arms=arms_tuple, workload=workload)


def _cost_filename(candidate_id: str) -> str:
    allowed = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._+-")
    if not candidate_id or not set(candidate_id) <= allowed:
        raise ValidationError("candidate_id cannot be used for a frozen cost artifact name", code="invalid_candidate_id")
    return f"inference-cost-{candidate_id}.json"


def measure_candidate_inference_costs(
    run: CandidateExperimentRun,
    *,
    output_dir: str | Path,
    environment: Mapping[str, Any],
    clock_ns: Any | None = None,
) -> tuple[InferenceCostMeasurement, ...]:
    """Measure every deployment arm and reload its write-once frozen record.

    ``clock_ns`` is the same explicit test seam as the lower-level protocol
    function. Production callers omit it and use ``perf_counter_ns``. The
    callback always scores the same frozen ordered workload afresh; timings
    are selection-only and never enter scoring or AP.

    A caller that wants automatic capture first calls
    ``capture_and_measure_candidate`` (or ``capture_runtime_environment``),
    then passes the captured mapping here explicitly. This function never
    invents environment facts or reads them on the caller's behalf.
    """
    if not isinstance(run, CandidateExperimentRun):
        raise ValidationError("run must be a CandidateExperimentRun", code="invalid_candidate_experiment_run")
    if not run.workload.items:
        raise ValidationError(
            "no eligible inner-validation pairs are available for inference cost", code="empty_inference_cost_workload"
        )
    target_dir = Path(output_dir)
    targets = {arm.candidate_id: target_dir / _cost_filename(arm.candidate_id) for arm in run.arms}
    for target in targets.values():
        if target.exists():
            raise ArtifactError(
                "frozen inference cost measurement already exists; refusing to replace it",
                code="inference_cost_artifact_exists",
            )
    try:
        target_dir.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise ArtifactError("cost artifact directory could not be created", code="unwritable_artifact") from exc

    measured: list[InferenceCostMeasurement] = []
    for arm in run.arms:
        workload = run.workload
        encoder = arm.encoder
        scorer = arm.scorer

        def score_workload(
            encoder: Any = encoder, scorer: LinearScorer = scorer, workload: Any = workload
        ) -> Sequence[float]:
            return _score_workload(encoder, scorer, workload, run.plan.data)

        record = measure_inference_cost(
            candidate_id=arm.candidate_id,
            encoder_artifact_id=arm.encoder_artifact_id,
            encoder_sha256=arm.encoder_sha256,
            scorer_sha256=arm.scorer.artifact_sha256,
            adapter_artifact_id=arm.adapter_artifact_id,
            adapter_sha256=arm.adapter_sha256,
            workload_digest=run.workload.digest,
            eligible_pair_count=len(run.workload.items),
            environment=environment,
            score_workload=score_workload,
            protocol=run.plan.protocol,
            clock_ns=clock_ns,
        )
        measured.append(record)
    reloaded: list[InferenceCostMeasurement] = []
    for arm, record in zip(run.arms, measured, strict=True):
        target = targets[arm.candidate_id]
        try:
            digest = save_inference_cost_measurement(
                record, target, protocol=run.plan.protocol, overwrite=False
            )
        except ArtifactError:
            raise
        except OSError as exc:
            raise ArtifactError("frozen inference cost record could not be written", code="unwritable_artifact") from exc
        if digest != record.artifact_sha256:
            raise ArtifactError("frozen cost digest differs from its measurement", code="artifact_hash_mismatch")
        reloaded.append(
            load_inference_cost_measurement(target, expected_sha256=digest, protocol=run.plan.protocol)
        )
    return tuple(reloaded)


def capture_and_measure_candidate(
    run: CandidateExperimentRun,
    *,
    output_dir: str | Path,
    concurrent_workload_confirmed: bool,
    repo_root: str | Path | None = None,
    clock_ns: Any | None = None,
) -> dict[str, Any]:
    """Automatically capture real runtime provenance, freeze costs, and select.

    Capture occurs before creating the output directory, timing any callback,
    or writing anything. It validates the actually loaded encoder arms, and
    requires an explicit caller acknowledgement of no concurrent workload.
    The captured mapping is passed to the existing freeze path and reloaded
    records drive the deterministic decision; the returned capture evidence is
    separate provenance and is not part of any artifact identity or cost digest.
    """
    if not isinstance(run, CandidateExperimentRun):
        raise ValidationError("run must be a CandidateExperimentRun", code="invalid_candidate_experiment_run")
    from .runtime_environment import capture_runtime_environment

    captured = capture_runtime_environment(
        run, repo_root=repo_root, concurrent_workload_confirmed=concurrent_workload_confirmed
    )
    environment = captured.environment
    records = measure_candidate_inference_costs(
        run, output_dir=output_dir, environment=environment, clock_ns=clock_ns
    )
    decision = select_candidate_experiment(run, cost_measurements=records, expected_environment=environment)
    report = _cost_report(run, records, decision)
    report["runtime_environment_capture"] = json.loads(canonical_json(captured.to_dict()).decode("utf-8"))
    return json.loads(canonical_json(report).decode("utf-8"))


def select_candidate_experiment(
    run: CandidateExperimentRun,
    *,
    cost_measurements: Sequence[InferenceCostMeasurement | Mapping[str, Any]] = (),
    expected_environment: Mapping[str, Any],
) -> dict[str, Any]:
    """Delegate to the deterministic protocol rule using validation and frozen cost only."""
    if not isinstance(run, CandidateExperimentRun):
        raise ValidationError("run must be a CandidateExperimentRun", code="invalid_candidate_experiment_run")
    if isinstance(cost_measurements, (str, bytes, bytearray)) or not isinstance(cost_measurements, Sequence):
        raise ValidationError("cost_measurements must be a sequence", code="invalid_candidate_experiment_costs")
    candidates = [arm.validation for arm in run.arms]
    proto = run.plan.protocol
    if not run.workload.items:
        return {
            "schema": SELECTION_DECISION_SCHEMA,
            "protocol_id": proto.protocol_id,
            "protocol_sha256": proto.protocol_sha256,
            "primary_metric": "inner_validation_average_precision",
            "candidates": [candidate.to_dict() for candidate in sorted(candidates, key=lambda item: item.candidate_id)],
            "highest_average_precision": None,
            "tied_candidate_ids": [],
            "cost_evidence": {},
            "cost_evidence_issues": {},
            "minimum_recorded_median_ms_per_pair": None,
            "selected_candidate": None,
            "selection_status": "average_precision_unavailable",
            "calibration_rows_used": False,
            "test_rows_used": False,
            "live_timing_at_selection": False,
            "cost_proxy_used": False,
        }
    return copy.deepcopy(
        select_deployment_candidate(
            candidates,
            expected_workload_digest=run.workload.digest,
            eligible_pair_count=len(run.workload.items),
            expected_environment=expected_environment,
            cost_measurements=tuple(cost_measurements),
            protocol=proto,
        )
    )


def measure_and_select_candidate(
    run: CandidateExperimentRun,
    *,
    output_dir: str | Path,
    environment: Mapping[str, Any],
    clock_ns: Any | None = None,
) -> dict[str, Any]:
    """Freeze matched cost records, then select from the reloaded records.

    All measurements and writes finish before the selection call, which itself
    receives only frozen records and never reads the clock.
    """
    records = measure_candidate_inference_costs(
        run, output_dir=output_dir, environment=environment, clock_ns=clock_ns
    )
    decision = select_candidate_experiment(run, cost_measurements=records, expected_environment=environment)
    return _cost_report(run, records, decision)


def _cost_report(
    run: CandidateExperimentRun,
    records: Sequence[InferenceCostMeasurement],
    decision: Mapping[str, Any],
) -> dict[str, Any]:
    report = run.to_dict()
    summaries: dict[str, dict[str, Any]] = {}
    for arm, record in zip(run.arms, records, strict=True):
        identity = arm.measurement_identity()
        if (
            record.candidate_id != arm.candidate_id
            or record.encoder_artifact_id != identity["encoder_artifact_id"]
            or record.encoder_sha256 != identity["encoder_sha256"]
            or record.adapter_artifact_id != identity["adapter_artifact_id"]
            or record.adapter_sha256 != identity["adapter_sha256"]
            or record.scorer_sha256 != identity["scorer_sha256"]
        ):
            raise ArtifactError(
                "reloaded cost record identity differs from its candidate arm", code="artifact_hash_mismatch"
            )
        summaries[arm.candidate_id] = {
            "file": _cost_filename(arm.candidate_id),
            "artifact_sha256": record.artifact_sha256,
            "candidate_id": record.candidate_id,
            "protocol_sha256": record.protocol_sha256,
            "workload_digest": record.workload_digest,
            "eligible_pair_count": record.eligible_pair_count,
            "environment_sha256": record.environment_sha256,
            "median_ms_per_pair": record.median_ms_per_pair,
        }
    report["cost_measurements"] = summaries
    report["selection"] = json.loads(canonical_json(dict(decision)).decode("utf-8"))
    report["status"] = _COMPLETE_STATUS
    canonical_json(report)
    return json.loads(canonical_json(report).decode("utf-8"))
