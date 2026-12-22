"""Preregistered train-internal selection records and deterministic selection (REQ-044).

This module implements the model-owned selection *protocol* pieces:

* a preregistered ``SelectionProtocol`` with a canonical digest;
* deterministic component-disjoint inner-train/inner-validation construction
  from locked ``train`` rows only;
* a frozen inference-cost measurement record with raw repeats and dispersion;
* deterministic selection from validation AP plus frozen comparable cost
  evidence.

It performs no fitting and no evaluation of a real model. The selection
function never reads a clock; clock readings occur only inside the dedicated
inference-cost measurement function.
"""

from __future__ import annotations

import json
import math
import re
import statistics
import time
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, sha256_hex
from .dataset import CompanionMetadata, DatasetExample, Label, Split
from .errors import ArtifactError, SplitLeakageError, ValidationError

__all__ = [
    "COST_MEASUREMENT_SCHEMA",
    "INNER_VALIDATION_PARTITION_SCHEMA",
    "SELECTION_DECISION_SCHEMA",
    "SELECTION_PROTOCOL_SCHEMA",
    "CandidateValidation",
    "InferenceCostMeasurement",
    "InnerValidationPartition",
    "SelectionProtocol",
    "build_inner_validation_partition",
    "load_inference_cost_measurement",
    "measure_inference_cost",
    "save_inference_cost_measurement",
    "select_deployment_candidate",
]

SELECTION_PROTOCOL_SCHEMA = "homework-model.selection-protocol/1"
INNER_VALIDATION_PARTITION_SCHEMA = "homework-model.inner-validation-partition/1"
COST_MEASUREMENT_SCHEMA = "homework-model.inference-cost-measurement/1"
SELECTION_DECISION_SCHEMA = "homework-model.selection-decision/1"

_INNER_HASH_DOMAIN = "homework-model/inner-validation/1"
_PAIR_BATCH_SIZE = 16
_ENCODER_CHUNK_BATCH_SIZE = 16
_WARMUP_ITERATIONS = 3
_TIMED_REPEATS = 7
_COST_TIMER = "perf_counter_ns"
_COST_AGGREGATION = "median"
_COST_METRIC = "median_end_to_end_inference_latency_per_eligible_inner_validation_pair"
_COST_UNIT = "ms/pair"
_DISPERSION_KEYS = ("minimum_ms_per_pair", "maximum_ms_per_pair", "population_stdev_ms_per_pair")
_HEX64 = re.compile(r"^[0-9a-f]{64}$")
_PYTHON_312 = re.compile(r"^3\.12\.\d+$")


def _is_hex64(value: object) -> bool:
    return isinstance(value, str) and _HEX64.fullmatch(value) is not None


def _is_positive_int(value: object) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and value >= 1


def _is_plain_number(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value))


@dataclass(frozen=True, slots=True)
class SelectionProtocol:
    """Preregistered construction rule and inference-cost comparison protocol.

    The inference-cost settings are the frozen formal protocol values. The
    inner-validation rule is a deterministic component-hash ranking: unique
    companion ``component_id`` values are ordered by
    ``sha256("homework-model/inner-validation/1\\n{seed}\\n{component_id}")``
    ascending, and the first ``validation_components`` components are assigned
    to inner validation. ``validation_components`` is
    ``max(1, floor(fraction * component_count + 0.5))`` capped at
    ``component_count - 1`` so both partitions remain nonempty.
    """

    protocol_id: str = "homework-model.formal-selection-protocol@1.0.0"
    inner_validation_fraction: float = 0.2
    inner_validation_seed: int = 42
    cost_precision_decimals: int = 6
    schema: str = SELECTION_PROTOCOL_SCHEMA

    def __post_init__(self) -> None:
        if self.schema != SELECTION_PROTOCOL_SCHEMA:
            raise ValidationError("unsupported selection protocol schema", code="invalid_selection_protocol")
        if not isinstance(self.protocol_id, str) or not self.protocol_id.strip():
            raise ValidationError("protocol_id must be a non-empty string", code="invalid_selection_protocol")
        if isinstance(self.inner_validation_fraction, bool) or not isinstance(
            self.inner_validation_fraction, (int, float)
        ):
            raise ValidationError(
                "inner_validation_fraction must be a finite number in (0, 1)", code="invalid_selection_protocol"
            )
        if not math.isfinite(float(self.inner_validation_fraction)) or not (
            0.0 < float(self.inner_validation_fraction) < 1.0
        ):
            raise ValidationError(
                "inner_validation_fraction must be a finite number in (0, 1)", code="invalid_selection_protocol"
            )
        if not isinstance(self.inner_validation_seed, int) or isinstance(self.inner_validation_seed, bool):
            raise ValidationError("inner_validation_seed must be an integer", code="invalid_selection_protocol")
        if (
            not isinstance(self.cost_precision_decimals, int)
            or isinstance(self.cost_precision_decimals, bool)
            or not 0 <= self.cost_precision_decimals <= 12
        ):
            raise ValidationError(
                "cost_precision_decimals must be an integer in [0, 12]", code="invalid_selection_protocol"
            )

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "protocol_id": self.protocol_id,
            "inner_validation": {
                "rule": "component-sha256-rank-v1",
                "hash_domain": _INNER_HASH_DOMAIN,
                "fraction": float(self.inner_validation_fraction),
                "seed": self.inner_validation_seed,
                "validation_component_count": "max(1, floor(fraction * n + 0.5)) capped at n - 1",
                "row_assignment": (
                    "all train rows follow companion component_id; synthetic rows are never validation "
                    "evidence and are excluded when their component is assigned validation; uncertain rows "
                    "are excluded from fitting and metric denominators"
                ),
            },
            "inference_cost": {
                "metric": _COST_METRIC,
                "unit": _COST_UNIT,
                "timer": _COST_TIMER,
                "pair_batch_size": _PAIR_BATCH_SIZE,
                "encoder_chunk_batch_size": _ENCODER_CHUNK_BATCH_SIZE,
                "warmup_iterations": _WARMUP_ITERATIONS,
                "timed_repeats": _TIMED_REPEATS,
                "aggregation": _COST_AGGREGATION,
                "median_precision_decimals": self.cost_precision_decimals,
                "median_rounding": "round_half_even_to_decimal_digits",
                "dispersion": "population_stdev_min_max_over_raw_timed_repeats",
                "tie_break_order": [
                    "highest_inner_validation_average_precision",
                    "lower_frozen_matched_inference_cost",
                    "ascending_stable_candidate_id_after_valid_equal_measured_cost",
                ],
            },
        }

    @property
    def protocol_sha256(self) -> str:
        return sha256_hex(canonical_json(self.to_dict()))

    def artifact(self) -> dict[str, Any]:
        return {**self.to_dict(), "protocol_sha256": self.protocol_sha256}


@dataclass(frozen=True, slots=True)
class InnerValidationPartition:
    """Deterministic component-disjoint partition derived from locked train rows."""

    protocol_sha256: str
    inner_train_component_ids: tuple[str, ...]
    inner_validation_component_ids: tuple[str, ...]
    inner_train_example_ids: tuple[str, ...]
    inner_validation_example_ids: tuple[str, ...]
    exclusions: Mapping[str, tuple[str, ...]]
    schema: str = INNER_VALIDATION_PARTITION_SCHEMA

    def _body(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "protocol_sha256": self.protocol_sha256,
            "inner_train_component_ids": list(self.inner_train_component_ids),
            "inner_validation_component_ids": list(self.inner_validation_component_ids),
            "inner_train_example_ids": list(self.inner_train_example_ids),
            "inner_validation_example_ids": list(self.inner_validation_example_ids),
            "exclusions": {reason: list(self.exclusions[reason]) for reason in sorted(self.exclusions)},
        }

    @property
    def partition_sha256(self) -> str:
        return sha256_hex(canonical_json(self._body()))

    def to_dict(self) -> dict[str, Any]:
        return {**self._body(), "partition_sha256": self.partition_sha256}


def build_inner_validation_partition(
    examples: Sequence[DatasetExample],
    companion_metadata: Mapping[str, CompanionMetadata],
    *,
    protocol: SelectionProtocol | None = None,
) -> InnerValidationPartition:
    """Build a deterministic component-disjoint inner validation partition.

    Only ``train`` rows are accepted. Any calibration or test row raises
    ``SplitLeakageError`` with code ``split_lock_violation`` before its
    metadata is read. All rows from one companion ``component_id`` stay in one
    partition. ``uncertain`` rows are excluded from fitting and metric
    denominators. Synthetic rows are allowed only as inner-train fitting
    supplements: synthetic rows whose component is assigned validation are
    excluded from both partitions rather than crossing the boundary.
    """

    proto = protocol or SelectionProtocol()
    if not isinstance(proto, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    if isinstance(examples, (str, bytes, bytearray)) or not isinstance(examples, Sequence):
        raise ValidationError("examples must be a sequence of DatasetExample", code="invalid_inner_validation_input")
    if not isinstance(companion_metadata, Mapping):
        raise ValidationError("companion_metadata must be a mapping", code="invalid_inner_validation_input")

    seen: set[str] = set()
    rows: list[tuple[DatasetExample, CompanionMetadata, str]] = []
    for example in examples:
        if not isinstance(example, DatasetExample):
            raise ValidationError("examples must contain DatasetExample records", code="invalid_inner_validation_input")
        if example.split != Split.TRAIN:
            raise SplitLeakageError(
                "inner validation may be formed only from locked train rows",
                code="split_lock_violation",
            )
        if example.example_id in seen:
            raise ValidationError("duplicate train example_id", code="duplicate_example_id")
        seen.add(example.example_id)
        metadata = companion_metadata.get(example.example_id)
        if metadata is None:
            raise ValidationError(
                "companion metadata is missing for a train row", code="missing_companion_metadata"
            )
        if not isinstance(metadata, CompanionMetadata):
            raise ValidationError(
                "companion metadata has an invalid type", code="invalid_companion_metadata"
            )
        if not isinstance(metadata.synthetic, bool):
            raise ValidationError(
                "companion metadata synthetic flag must be boolean", code="invalid_companion_metadata"
            )
        if metadata.hard_negative_class is not None and example.label in (
            Label.COPYING_POSITIVE,
            Label.UNCERTAIN,
        ):
            raise ValidationError(
                "hard-negative class conflicts with the adjudicated exchange label",
                code="conflicting_companion_metadata",
            )
        component_id = metadata.component_id
        if not isinstance(component_id, str) or not component_id.strip():
            raise ValidationError(
                "train rows require a non-empty companion component_id", code="missing_component_id"
            )
        rows.append((example, metadata, component_id))

    components = sorted({component_id for _, _, component_id in rows})
    if len(components) < 2:
        raise ValidationError(
            "inner validation requires at least two distinct train components", code="insufficient_components"
        )
    validation_count = max(1, int(math.floor(len(components) * float(proto.inner_validation_fraction) + 0.5)))
    validation_count = min(validation_count, len(components) - 1)

    def _rank(component_id: str) -> tuple[str, str]:
        payload = f"{_INNER_HASH_DOMAIN}\n{proto.inner_validation_seed}\n{component_id}".encode("utf-8")
        return sha256_hex(payload), component_id

    validation_components = set(sorted(components, key=_rank)[:validation_count])
    train_components = [component_id for component_id in components if component_id not in validation_components]

    inner_train: list[str] = []
    inner_validation: list[str] = []
    exclusions: dict[str, list[str]] = {
        "uncertain_in_train_component": [],
        "uncertain_in_validation_component": [],
        "synthetic_in_validation_component": [],
    }
    for example, metadata, component_id in rows:
        assigned_validation = component_id in validation_components
        if example.label == Label.UNCERTAIN:
            reason = "uncertain_in_validation_component" if assigned_validation else "uncertain_in_train_component"
            exclusions[reason].append(example.example_id)
        elif assigned_validation and metadata.synthetic:
            exclusions["synthetic_in_validation_component"].append(example.example_id)
        elif assigned_validation:
            inner_validation.append(example.example_id)
        else:
            inner_train.append(example.example_id)

    if not inner_validation:
        raise ValidationError(
            "inner validation partition has no eligible adjudicated rows", code="empty_inner_validation"
        )
    if not inner_train:
        raise ValidationError("inner train partition has no fitting rows", code="empty_inner_train")
    return InnerValidationPartition(
        protocol_sha256=proto.protocol_sha256,
        inner_train_component_ids=tuple(train_components),
        inner_validation_component_ids=tuple(sorted(validation_components)),
        inner_train_example_ids=tuple(sorted(inner_train)),
        inner_validation_example_ids=tuple(sorted(inner_validation)),
        exclusions={reason: tuple(sorted(ids)) for reason, ids in sorted(exclusions.items())},
    )


_ENVIRONMENT_KEYS = frozenset(
    {
        "python_implementation",
        "python_version",
        "os",
        "cpu_model",
        "cpu_count",
        "memory_bytes",
        "gpu_model",
        "gpu_count",
        "accelerator_device",
        "accelerator_driver",
        "precision",
        "thread_settings",
        "blas_settings",
        "uv_lock_sha256",
        "environment_lock_sha256",
        "concurrent_workload",
    }
)


def _environment_problem(environment: object) -> str | None:
    """Return a deterministic reason when environment provenance is incomplete."""
    if not isinstance(environment, Mapping):
        return "environment must be a mapping"
    if set(environment) != _ENVIRONMENT_KEYS:
        return "environment fields are missing or unknown"
    if environment["python_implementation"] != "CPython":
        return "environment must record CPython"
    if not isinstance(environment["python_version"], str) or _PYTHON_312.fullmatch(
        environment["python_version"]
    ) is None:
        return "environment must record a CPython 3.12 version"
    for field in ("os", "cpu_model", "accelerator_device", "precision"):
        value = environment[field]
        if not isinstance(value, str) or not value.strip():
            return f"environment field {field} must be a non-empty string"
    if not _is_positive_int(environment["cpu_count"]):
        return "environment cpu_count must be a positive integer"
    if not _is_positive_int(environment["memory_bytes"]):
        return "environment memory_bytes must be a positive integer"
    gpu_count = environment["gpu_count"]
    if not isinstance(gpu_count, int) or isinstance(gpu_count, bool) or gpu_count < 0:
        return "environment gpu_count must be a non-negative integer"
    gpu_model = environment["gpu_model"]
    driver = environment["accelerator_driver"]
    if gpu_count == 0:
        if gpu_model is not None or driver is not None:
            return "environment gpu_model and accelerator_driver must be null when gpu_count is zero"
    else:
        if not isinstance(gpu_model, str) or not gpu_model.strip():
            return "environment gpu_model must be recorded when gpu_count is positive"
        if not isinstance(driver, str) or not driver.strip():
            return "environment accelerator_driver must be recorded when gpu_count is positive"
    for field in ("thread_settings", "blas_settings"):
        value = environment[field]
        if not isinstance(value, Mapping) or not value:
            return f"environment {field} must be a non-empty mapping"
    if not _is_hex64(environment["uv_lock_sha256"]):
        return "environment uv_lock_sha256 must be a lowercase SHA-256"
    if not _is_hex64(environment["environment_lock_sha256"]):
        return "environment environment_lock_sha256 must be a lowercase SHA-256"
    if environment["concurrent_workload"] is not False:
        return "environment must record no concurrent workload"
    try:
        canonical_json(dict(environment))
    except (TypeError, ValueError):
        return "environment must be canonical JSON serializable"
    return None


def _protocol_setting_problem(body: Mapping[str, Any], proto: SelectionProtocol) -> tuple[str, str] | None:
    """Check strict types and exact values for fixed protocol settings."""
    for field in ("warmup_iterations", "timed_repeats", "pair_batch_size", "encoder_chunk_batch_size"):
        value = body[field]
        if not isinstance(value, int) or isinstance(value, bool):
            return f"inference cost measurement {field} must be an integer", "invalid_inference_cost_measurement"
    for field in ("timer", "aggregation", "protocol_sha256"):
        if not isinstance(body[field], str):
            return f"inference cost measurement {field} must be a string", "invalid_inference_cost_measurement"
    for field, expected in (
        ("protocol_sha256", proto.protocol_sha256),
        ("warmup_iterations", _WARMUP_ITERATIONS),
        ("timed_repeats", _TIMED_REPEATS),
        ("pair_batch_size", _PAIR_BATCH_SIZE),
        ("encoder_chunk_batch_size", _ENCODER_CHUNK_BATCH_SIZE),
        ("timer", _COST_TIMER),
        ("aggregation", _COST_AGGREGATION),
    ):
        if body[field] != expected:
            return (
                f"inference cost measurement {field} does not match the preregistered protocol",
                "inference_cost_protocol_mismatch",
            )
    return None


def _normalized_environment(environment: Mapping[str, Any]) -> dict[str, Any]:
    return json.loads(canonical_json(dict(environment)).decode("utf-8"))


def _dispersion(values: Sequence[float]) -> dict[str, float]:
    return {
        "minimum_ms_per_pair": min(values),
        "maximum_ms_per_pair": max(values),
        "population_stdev_ms_per_pair": float(statistics.pstdev(values)),
    }


@dataclass(frozen=True, slots=True)
class InferenceCostMeasurement:
    """Frozen versioned candidate inference-cost measurement record."""

    candidate_id: str
    encoder_artifact_id: str
    encoder_sha256: str
    scorer_sha256: str
    protocol_sha256: str
    workload_digest: str
    eligible_pair_count: int
    environment: Mapping[str, Any]
    warmup_iterations: int
    timed_repeats: int
    pair_batch_size: int
    encoder_chunk_batch_size: int
    timer: str
    aggregation: str
    raw_repeat_elapsed_ns: tuple[int, ...]
    raw_repeat_ms_per_pair: tuple[float, ...]
    median_ms_per_pair: float
    dispersion: Mapping[str, float]
    adapter_artifact_id: str | None = None
    adapter_sha256: str | None = None
    frozen: bool = True
    schema: str = COST_MEASUREMENT_SCHEMA

    def _body(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "candidate_id": self.candidate_id,
            "encoder_artifact_id": self.encoder_artifact_id,
            "encoder_sha256": self.encoder_sha256,
            "adapter_artifact_id": self.adapter_artifact_id,
            "adapter_sha256": self.adapter_sha256,
            "scorer_sha256": self.scorer_sha256,
            "protocol_sha256": self.protocol_sha256,
            "workload_digest": self.workload_digest,
            "eligible_pair_count": self.eligible_pair_count,
            "environment": _normalized_environment(self.environment),
            "environment_sha256": sha256_hex(canonical_json(dict(self.environment))),
            "warmup_iterations": self.warmup_iterations,
            "timed_repeats": self.timed_repeats,
            "pair_batch_size": self.pair_batch_size,
            "encoder_chunk_batch_size": self.encoder_chunk_batch_size,
            "timer": self.timer,
            "aggregation": self.aggregation,
            "raw_repeat_elapsed_ns": list(self.raw_repeat_elapsed_ns),
            "raw_repeat_ms_per_pair": list(self.raw_repeat_ms_per_pair),
            "median_ms_per_pair": self.median_ms_per_pair,
            "dispersion": dict(self.dispersion),
            "frozen": self.frozen,
        }

    @property
    def artifact_sha256(self) -> str:
        return sha256_hex(canonical_json(self._body()))

    @property
    def environment_sha256(self) -> str:
        return sha256_hex(canonical_json(_normalized_environment(self.environment)))

    def to_dict(self) -> dict[str, Any]:
        return {**self._body(), "artifact_sha256": self.artifact_sha256}


def _validate_adapter_fields(adapter_id: object, adapter_sha: object, *, error_type: type[Exception]) -> None:
    if adapter_id is None and adapter_sha is None:
        return
    if not isinstance(adapter_id, str) or not adapter_id.strip() or not _is_hex64(adapter_sha):
        raise error_type("adapter identity and sha256 must be recorded together", code="invalid_inference_cost_request")


def _validate_workload_scores(scores: object, eligible_pair_count: int) -> None:
    if isinstance(scores, (str, bytes, bytearray)) or not isinstance(scores, Sequence):
        raise ValidationError("workload must return an ordered score sequence", code="invalid_inference_cost_workload")
    if len(scores) != eligible_pair_count:
        raise ValidationError(
            "workload scores must cover every eligible inner-validation pair exactly once",
            code="invalid_inference_cost_workload",
        )
    if any(not _is_plain_number(score) for score in scores):
        raise ValidationError(
            "workload scores must be finite numbers", code="invalid_inference_cost_workload"
        )


def measure_inference_cost(
    *,
    candidate_id: str,
    encoder_artifact_id: str,
    encoder_sha256: str,
    scorer_sha256: str,
    workload_digest: str,
    eligible_pair_count: int,
    environment: Mapping[str, Any],
    score_workload: Callable[[], Sequence[float]],
    adapter_artifact_id: str | None = None,
    adapter_sha256: str | None = None,
    protocol: SelectionProtocol | None = None,
    clock_ns: Callable[[], int] | None = None,
) -> InferenceCostMeasurement:
    """Measure the preregistered end-to-end workload latency into a frozen record.

    ``score_workload`` must execute the complete frozen ordered workload of all
    eligible inner-validation pairs through the candidate's shared encoding,
    feature extraction and scoring, without caching or reusing results, using
    16 pairs per inference batch and encoder chunks batched 16 at a time.
    Artifact loading, training, calibration, evaluation, serialization and IO
    must stay outside the callback. The callback is invoked 3 times untimed
    and then 7 times individually timed with ``perf_counter_ns`` or the
    injected ``clock_ns`` test seam. Each timed repeat yields
    ``elapsed_ns / eligible_pair_count`` converted to milliseconds per pair;
    the recorded value is the median rounded to the protocol's decimal digits.
    """
    proto = protocol or SelectionProtocol()
    if not isinstance(proto, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    if not isinstance(candidate_id, str) or not candidate_id.strip():
        raise ValidationError("candidate_id must be a non-empty string", code="invalid_inference_cost_request")
    if not isinstance(encoder_artifact_id, str) or not encoder_artifact_id.strip():
        raise ValidationError(
            "encoder_artifact_id must be a non-empty string", code="invalid_inference_cost_request"
        )
    if not _is_hex64(encoder_sha256) or not _is_hex64(scorer_sha256):
        raise ValidationError(
            "encoder and scorer sha256 must be lowercase SHA-256 digests", code="invalid_inference_cost_request"
        )
    _validate_adapter_fields(adapter_artifact_id, adapter_sha256, error_type=ValidationError)
    if not _is_hex64(workload_digest):
        raise ValidationError("workload_digest must be a lowercase SHA-256", code="invalid_inference_cost_request")
    if not _is_positive_int(eligible_pair_count):
        raise ValidationError("eligible_pair_count must be a positive integer", code="invalid_inference_cost_request")
    environment_problem = _environment_problem(environment)
    if environment_problem is not None:
        raise ValidationError(environment_problem, code="invalid_inference_cost_environment")
    if not callable(score_workload):
        raise ValidationError("score_workload must be callable", code="invalid_inference_cost_request")
    if clock_ns is not None and not callable(clock_ns):
        raise ValidationError("clock_ns must be callable", code="invalid_inference_cost_request")
    clock = clock_ns if clock_ns is not None else time.perf_counter_ns
    normalized_environment = _normalized_environment(environment)

    for _ in range(_WARMUP_ITERATIONS):
        try:
            warmup_scores = score_workload()
        except ValidationError:
            raise
        except Exception as exc:
            raise ValidationError(
                "workload evaluation failed during warm-up before timed repeats",
                code="inference_cost_workload_failed",
            ) from exc
        _validate_workload_scores(warmup_scores, eligible_pair_count)

    elapsed_values: list[int] = []
    latency_values: list[float] = []
    for _ in range(_TIMED_REPEATS):
        try:
            start = clock()
        except Exception as exc:
            raise ValidationError(
                "clock failed before a timed repeat", code="invalid_inference_cost_measurement"
            ) from exc
        try:
            scores = score_workload()
        except ValidationError:
            raise
        except Exception as exc:
            raise ValidationError(
                "workload evaluation failed before a complete timed repeat",
                code="inference_cost_workload_failed",
            ) from exc
        try:
            end = clock()
        except Exception as exc:
            raise ValidationError(
                "clock failed after a timed repeat", code="invalid_inference_cost_measurement"
            ) from exc
        _validate_workload_scores(scores, eligible_pair_count)
        if not isinstance(start, int) or isinstance(start, bool) or not isinstance(end, int) or isinstance(end, bool):
            raise ValidationError(
                "clock must return integer nanosecond readings", code="invalid_inference_cost_measurement"
            )
        elapsed = end - start
        if elapsed <= 0:
            raise ValidationError(
                "timed repeat must have a positive monotonic elapsed duration",
                code="invalid_inference_cost_measurement",
            )
        elapsed_values.append(elapsed)
        latency_values.append(elapsed / eligible_pair_count / 1_000_000.0)
    return InferenceCostMeasurement(
        candidate_id=candidate_id,
        encoder_artifact_id=encoder_artifact_id,
        encoder_sha256=encoder_sha256,
        scorer_sha256=scorer_sha256,
        adapter_artifact_id=adapter_artifact_id,
        adapter_sha256=adapter_sha256,
        protocol_sha256=proto.protocol_sha256,
        workload_digest=workload_digest,
        eligible_pair_count=eligible_pair_count,
        environment=normalized_environment,
        warmup_iterations=_WARMUP_ITERATIONS,
        timed_repeats=_TIMED_REPEATS,
        pair_batch_size=_PAIR_BATCH_SIZE,
        encoder_chunk_batch_size=_ENCODER_CHUNK_BATCH_SIZE,
        timer=_COST_TIMER,
        aggregation=_COST_AGGREGATION,
        raw_repeat_elapsed_ns=tuple(elapsed_values),
        raw_repeat_ms_per_pair=tuple(latency_values),
        median_ms_per_pair=round(float(statistics.median(latency_values)), proto.cost_precision_decimals),
        dispersion=_dispersion(latency_values),
        frozen=True,
    )


_MEASUREMENT_BODY_KEYS = frozenset(
    {
        "schema",
        "candidate_id",
        "encoder_artifact_id",
        "encoder_sha256",
        "adapter_artifact_id",
        "adapter_sha256",
        "scorer_sha256",
        "protocol_sha256",
        "workload_digest",
        "eligible_pair_count",
        "environment",
        "environment_sha256",
        "warmup_iterations",
        "timed_repeats",
        "pair_batch_size",
        "encoder_chunk_batch_size",
        "timer",
        "aggregation",
        "raw_repeat_elapsed_ns",
        "raw_repeat_ms_per_pair",
        "median_ms_per_pair",
        "dispersion",
        "frozen",
    }
)


def _invalid_measurement(message: str, code: str = "invalid_inference_cost_measurement") -> ArtifactError:
    return ArtifactError(message, code=code)


def _parse_cost_measurement(
    data: object,
    *,
    protocol: SelectionProtocol | None = None,
    expected_artifact_sha256: str | None = None,
) -> InferenceCostMeasurement:
    """Strictly validate a canonical frozen inference-cost record mapping."""
    proto = protocol or SelectionProtocol()
    if not isinstance(proto, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    if not isinstance(data, Mapping):
        raise _invalid_measurement("inference cost measurement must be a JSON object")
    supplied_digest = data.get("artifact_sha256")
    if not _is_hex64(supplied_digest):
        raise _invalid_measurement("inference cost measurement is missing a canonical artifact_sha256")
    body = dict(data)
    del body["artifact_sha256"]
    if set(body) != _MEASUREMENT_BODY_KEYS:
        raise _invalid_measurement("inference cost measurement fields are missing or unknown")
    try:
        computed_digest = sha256_hex(canonical_json(body))
    except (TypeError, ValueError) as exc:
        raise _invalid_measurement("inference cost measurement is not canonical JSON") from exc
    if supplied_digest != computed_digest:
        raise _invalid_measurement(
            "inference cost measurement digest does not match its content", code="artifact_hash_mismatch"
        )
    if expected_artifact_sha256 is not None:
        if not _is_hex64(expected_artifact_sha256):
            raise _invalid_measurement(
                "expected artifact digest must be a lowercase SHA-256", code="invalid_expected_sha256"
            )
        if supplied_digest != expected_artifact_sha256:
            raise _invalid_measurement(
                "inference cost measurement does not match the frozen trusted digest", code="artifact_hash_mismatch"
            )
    if body["schema"] != COST_MEASUREMENT_SCHEMA:
        raise _invalid_measurement("unsupported inference cost measurement schema")
    if body["frozen"] is not True:
        raise _invalid_measurement(
            "inference cost measurement is not frozen", code="unfrozen_inference_cost_measurement"
        )
    for field in ("candidate_id", "encoder_artifact_id"):
        if not isinstance(body[field], str) or not body[field].strip():
            raise _invalid_measurement(f"{field} must be a non-empty string")
    for field in ("encoder_sha256", "scorer_sha256", "workload_digest"):
        if not _is_hex64(body[field]):
            raise _invalid_measurement(f"{field} must be a lowercase SHA-256")
    adapter_id, adapter_sha = body["adapter_artifact_id"], body["adapter_sha256"]
    if not (
        (adapter_id is None and adapter_sha is None)
        or (isinstance(adapter_id, str) and adapter_id.strip() and _is_hex64(adapter_sha))
    ):
        raise _invalid_measurement("adapter identity and sha256 must be recorded together")
    protocol_problem = _protocol_setting_problem(body, proto)
    if protocol_problem is not None:
        message, code = protocol_problem
        raise _invalid_measurement(message, code=code)
    environment = body["environment"]
    environment_problem = _environment_problem(environment)
    if environment_problem is not None:
        raise _invalid_measurement(environment_problem)
    normalized_environment = _normalized_environment(environment)
    environment_sha256 = sha256_hex(canonical_json(normalized_environment))
    if body["environment_sha256"] != environment_sha256:
        raise _invalid_measurement("environment_sha256 does not match recorded environment")
    pair_count = body["eligible_pair_count"]
    if not _is_positive_int(pair_count):
        raise _invalid_measurement("eligible_pair_count must be a positive integer")
    raw_elapsed = body["raw_repeat_elapsed_ns"]
    raw_latency = body["raw_repeat_ms_per_pair"]
    if not isinstance(raw_elapsed, list) or not isinstance(raw_latency, list):
        raise _invalid_measurement("raw repeat values must be recorded as lists")
    if len(raw_elapsed) != _TIMED_REPEATS or len(raw_latency) != _TIMED_REPEATS:
        raise _invalid_measurement("all seven raw timed repeats must be recorded")
    if any(not _is_positive_int(value) for value in raw_elapsed):
        raise _invalid_measurement("raw elapsed nanosecond values must be positive integers")
    derived_ms = [value / pair_count / 1_000_000.0 for value in raw_elapsed]
    if any(not _is_plain_number(value) or float(value) != derived for value, derived in zip(raw_latency, derived_ms)):
        raise _invalid_measurement("recorded raw latency values do not match elapsed nanoseconds and pair count")
    expected_median = round(float(statistics.median(derived_ms)), proto.cost_precision_decimals)
    recorded_median = body["median_ms_per_pair"]
    if not _is_plain_number(recorded_median) or float(recorded_median) != expected_median:
        raise _invalid_measurement("recorded median does not match raw repeats at recorded precision")
    expected_dispersion = _dispersion(derived_ms)
    recorded_dispersion = body["dispersion"]
    if not isinstance(recorded_dispersion, Mapping) or set(recorded_dispersion) != set(_DISPERSION_KEYS):
        raise _invalid_measurement("dispersion summary fields are incomplete or unknown")
    if any(
        not _is_plain_number(recorded_dispersion[key]) or float(recorded_dispersion[key]) != expected_dispersion[key]
        for key in _DISPERSION_KEYS
    ):
        raise _invalid_measurement("dispersion summary does not match raw timed repeats")
    return InferenceCostMeasurement(
        candidate_id=body["candidate_id"],
        encoder_artifact_id=body["encoder_artifact_id"],
        encoder_sha256=body["encoder_sha256"],
        adapter_artifact_id=adapter_id,
        adapter_sha256=adapter_sha,
        scorer_sha256=body["scorer_sha256"],
        protocol_sha256=body["protocol_sha256"],
        workload_digest=body["workload_digest"],
        eligible_pair_count=pair_count,
        environment=normalized_environment,
        warmup_iterations=_WARMUP_ITERATIONS,
        timed_repeats=_TIMED_REPEATS,
        pair_batch_size=_PAIR_BATCH_SIZE,
        encoder_chunk_batch_size=_ENCODER_CHUNK_BATCH_SIZE,
        timer=_COST_TIMER,
        aggregation=_COST_AGGREGATION,
        raw_repeat_elapsed_ns=tuple(raw_elapsed),
        raw_repeat_ms_per_pair=tuple(float(value) for value in raw_latency),
        median_ms_per_pair=float(recorded_median),
        dispersion=expected_dispersion,
        frozen=True,
        schema=COST_MEASUREMENT_SCHEMA,
    )


def load_inference_cost_measurement(
    path: str | Path,
    *,
    expected_sha256: str | None = None,
    protocol: SelectionProtocol | None = None,
) -> InferenceCostMeasurement:
    """Load a canonical frozen measurement artifact after digest validation.

    The artifact digest is the SHA-256 of the canonical JSON body excluding
    the embedded ``artifact_sha256`` field. Noncanonical file bytes (for
    example pretty-printed JSON) are rejected even if their parsed content
    would validate. ``expected_sha256`` is compared with this artifact digest.
    """
    artifact_path = Path(path)
    try:
        raw = artifact_path.read_bytes()
    except OSError as exc:
        raise ArtifactError("inference cost measurement file is not readable", code="missing_artifact") from exc
    if expected_sha256 is not None and not _is_hex64(expected_sha256):
        raise ArtifactError("expected_sha256 must be a lowercase SHA-256", code="invalid_expected_sha256")
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise _invalid_measurement("inference cost measurement is not valid UTF-8 JSON") from exc
    if not isinstance(data, Mapping):
        raise _invalid_measurement("inference cost measurement must be a JSON object")
    try:
        canonical = canonical_json(data)
    except (TypeError, ValueError) as exc:
        raise _invalid_measurement("inference cost measurement is not canonical JSON") from exc
    if raw != canonical:
        raise _invalid_measurement("inference cost measurement file must use canonical JSON bytes")
    measurement = _parse_cost_measurement(data, protocol=protocol)
    if expected_sha256 is not None and measurement.artifact_sha256 != expected_sha256:
        raise ArtifactError(
            "inference cost measurement hash does not match expected digest", code="artifact_hash_mismatch"
        )
    return measurement


def save_inference_cost_measurement(
    measurement: InferenceCostMeasurement,
    path: str | Path,
    *,
    protocol: SelectionProtocol | None = None,
    overwrite: bool = False,
) -> str:
    """Validate and write a measurement as canonical UTF-8 JSON bytes.

    Frozen measurement artifacts are write-once by default: writing over an
    existing file requires ``overwrite=True`` explicitly. Returns the record's
    canonical artifact digest (SHA-256 of the JSON body excluding the embedded
    ``artifact_sha256`` field).
    """
    if not isinstance(measurement, InferenceCostMeasurement):
        raise ValidationError(
            "measurement must be an InferenceCostMeasurement", code="invalid_inference_cost_measurement"
        )
    proto = protocol or SelectionProtocol()
    validated = _parse_cost_measurement(measurement.to_dict(), protocol=proto)
    target = Path(path)
    if target.exists() and not overwrite:
        raise ArtifactError(
            "frozen inference cost measurement already exists; refusing to replace it without explicit overwrite",
            code="inference_cost_artifact_exists",
        )
    raw = canonical_json(validated.to_dict())
    try:
        target.write_bytes(raw)
    except OSError as exc:
        raise ArtifactError("inference cost measurement could not be written", code="unwritable_artifact") from exc
    return validated.artifact_sha256


@dataclass(frozen=True, slots=True)
class CandidateValidation:
    """One validated candidate arm's identity and inner-validation AP."""

    candidate_id: str
    encoder_artifact_id: str
    encoder_sha256: str
    scorer_sha256: str
    status: str = "ok"
    average_precision: float | None = None
    adapter_artifact_id: str | None = None
    adapter_sha256: str | None = None

    def __post_init__(self) -> None:
        for field in ("candidate_id", "encoder_artifact_id", "status"):
            value = getattr(self, field)
            if not isinstance(value, str) or not value.strip():
                raise ValidationError(
                    f"candidate validation {field} must be a non-empty string", code="invalid_candidate_validation"
                )
        if not _is_hex64(self.encoder_sha256) or not _is_hex64(self.scorer_sha256):
            raise ValidationError(
                "candidate encoder and scorer sha256 must be lowercase SHA-256 digests",
                code="invalid_candidate_validation",
            )
        if not (
            (self.adapter_artifact_id is None and self.adapter_sha256 is None)
            or (
                isinstance(self.adapter_artifact_id, str)
                and self.adapter_artifact_id.strip()
                and _is_hex64(self.adapter_sha256)
            )
        ):
            raise ValidationError(
                "candidate adapter identity and sha256 must be recorded together",
                code="invalid_candidate_validation",
            )
        if self.average_precision is not None:
            if not _is_plain_number(self.average_precision) or not (
                0.0 <= float(self.average_precision) <= 1.0
            ):
                raise ValidationError(
                    "candidate average_precision must be a finite number in [0, 1] or null",
                    code="invalid_candidate_validation",
                )

    def to_dict(self) -> dict[str, Any]:
        return {
            "candidate_id": self.candidate_id,
            "encoder_artifact_id": self.encoder_artifact_id,
            "encoder_sha256": self.encoder_sha256,
            "adapter_artifact_id": self.adapter_artifact_id,
            "adapter_sha256": self.adapter_sha256,
            "scorer_sha256": self.scorer_sha256,
            "status": self.status,
            "average_precision": self.average_precision,
        }


def _matching_issues(
    candidate: CandidateValidation,
    record: InferenceCostMeasurement,
    *,
    expected_workload_digest: str,
    eligible_pair_count: int,
    expected_environment: Mapping[str, Any],
) -> list[str]:
    issues: list[str] = []
    if (
        record.encoder_artifact_id != candidate.encoder_artifact_id
        or record.encoder_sha256 != candidate.encoder_sha256
        or record.adapter_artifact_id != candidate.adapter_artifact_id
        or record.adapter_sha256 != candidate.adapter_sha256
        or record.scorer_sha256 != candidate.scorer_sha256
    ):
        issues.append("candidate_identity_mismatch")
    if record.workload_digest != expected_workload_digest:
        issues.append("workload_digest_mismatch")
    if record.eligible_pair_count != eligible_pair_count:
        issues.append("eligible_pair_count_mismatch")
    if canonical_json(dict(record.environment)) != canonical_json(dict(expected_environment)):
        issues.append("environment_mismatch")
    return issues


def select_deployment_candidate(
    candidates: Sequence[CandidateValidation],
    *,
    expected_workload_digest: str,
    eligible_pair_count: int,
    expected_environment: Mapping[str, Any],
    cost_measurements: Sequence[InferenceCostMeasurement | Mapping[str, Any]] = (),
    protocol: SelectionProtocol | None = None,
) -> dict[str, Any]:
    """Select by inner-validation AP then valid frozen cost then stable ID.

    This function is deterministic and reads no clock. Only ``status == "ok"``
    candidates with finite AP in [0, 1] are eligible. A unique highest AP wins
    without consulting cost. On an AP tie, every tied arm must have exactly
    one valid frozen cost measurement matching the protocol, candidate
    identity, frozen workload digest and eligible-pair count, and expected
    environment. Any missing, incomplete, malformed, unfrozen or mismatching
    measurement leaves the tie unresolved with ``selected_candidate=None``;
    no proxy is substituted. Ascending stable candidate ID applies only after
    all tied measurements are valid and their recorded medians at protocol
    precision are equal for the lowest-cost arms.
    """
    proto = protocol or SelectionProtocol()
    if not isinstance(proto, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    if isinstance(candidates, (str, bytes, bytearray)) or not isinstance(candidates, Sequence):
        raise ValidationError("candidates must be a sequence of CandidateValidation", code="invalid_selection_request")
    validated: dict[str, CandidateValidation] = {}
    for candidate in candidates:
        if not isinstance(candidate, CandidateValidation):
            raise ValidationError(
                "candidates must contain CandidateValidation records", code="invalid_selection_request"
            )
        if candidate.candidate_id in validated:
            raise ValidationError("candidate IDs must be unique", code="duplicate_candidate_id")
        validated[candidate.candidate_id] = candidate
    if not validated:
        raise ValidationError("at least one candidate is required", code="invalid_selection_request")
    if not _is_hex64(expected_workload_digest):
        raise ValidationError(
            "expected_workload_digest must be a lowercase SHA-256", code="invalid_selection_request"
        )
    if not _is_positive_int(eligible_pair_count):
        raise ValidationError("eligible_pair_count must be a positive integer", code="invalid_selection_request")
    environment_problem = _environment_problem(expected_environment)
    if environment_problem is not None:
        raise ValidationError(environment_problem, code="invalid_inference_cost_environment")
    normalized_expected_environment = _normalized_environment(expected_environment)
    if isinstance(cost_measurements, (str, bytes, bytearray)) or not isinstance(cost_measurements, Sequence):
        raise ValidationError(
            "cost_measurements must be a sequence of frozen measurements", code="invalid_selection_request"
        )

    summaries = [validated[candidate_id].to_dict() for candidate_id in sorted(validated)]
    available = [
        (candidate_id, float(candidate.average_precision))
        for candidate_id, candidate in sorted(validated.items())
        if candidate.status == "ok" and candidate.average_precision is not None
    ]
    decision: dict[str, Any] = {
        "schema": SELECTION_DECISION_SCHEMA,
        "protocol_id": proto.protocol_id,
        "protocol_sha256": proto.protocol_sha256,
        "primary_metric": "inner_validation_average_precision",
        "candidates": summaries,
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
    if not available:
        return decision
    highest = max(value for _, value in available)
    leaders = [candidate_id for candidate_id, value in available if value == highest]
    decision["highest_average_precision"] = highest
    if len(leaders) == 1:
        decision["selected_candidate"] = leaders[0]
        decision["selection_status"] = "unique_highest_average_precision"
        return decision

    decision["tied_candidate_ids"] = sorted(leaders)
    measurements_by_candidate: dict[str, list[InferenceCostMeasurement | Mapping[str, Any]]] = {}
    for item in cost_measurements:
        if isinstance(item, Mapping):
            candidate_id = item.get("candidate_id")
            if isinstance(candidate_id, str):
                measurements_by_candidate.setdefault(candidate_id, []).append(item)
        elif isinstance(item, InferenceCostMeasurement):
            measurements_by_candidate.setdefault(item.candidate_id, []).append(item)

    evidence: dict[str, dict[str, Any]] = {}
    issues_by_candidate: dict[str, list[str]] = {}
    for candidate_id in sorted(leaders):
        entries = measurements_by_candidate.get(candidate_id, [])
        if not entries:
            issues_by_candidate[candidate_id] = ["missing_frozen_measurement"]
            continue
        if len(entries) != 1:
            issues_by_candidate[candidate_id] = ["ambiguous_frozen_measurement"]
            continue
        entry = entries[0]
        try:
            if isinstance(entry, InferenceCostMeasurement):
                # Revalidate from the canonical serialization to reject mutated or forged dataclasses.
                record = _parse_cost_measurement(entry.to_dict(), protocol=proto)
            else:
                record = _parse_cost_measurement(entry, protocol=proto)
        except ArtifactError as exc:
            issues_by_candidate[candidate_id] = [exc.code]
            continue
        issues = _matching_issues(
            validated[candidate_id],
            record,
            expected_workload_digest=expected_workload_digest,
            eligible_pair_count=eligible_pair_count,
            expected_environment=normalized_expected_environment,
        )
        if issues:
            issues_by_candidate[candidate_id] = issues
            continue
        evidence[candidate_id] = {
            "measurement_artifact_sha256": record.artifact_sha256,
            "median_ms_per_pair": record.median_ms_per_pair,
            "eligible_pair_count": record.eligible_pair_count,
            "workload_digest": record.workload_digest,
            "environment_sha256": record.environment_sha256,
            "protocol_sha256": record.protocol_sha256,
        }

    if issues_by_candidate:
        decision["selection_status"] = "average_precision_tie_unresolved"
        decision["cost_evidence"] = evidence
        decision["cost_evidence_issues"] = {key: issues_by_candidate[key] for key in sorted(issues_by_candidate)}
        return decision

    medians = {candidate_id: evidence[candidate_id]["median_ms_per_pair"] for candidate_id in leaders}
    minimum = min(medians.values())
    lowest = [candidate_id for candidate_id in sorted(leaders) if medians[candidate_id] == minimum]
    decision["cost_evidence"] = evidence
    decision["minimum_recorded_median_ms_per_pair"] = minimum
    if len(lowest) == 1:
        decision["selected_candidate"] = lowest[0]
        decision["selection_status"] = "average_precision_tie_broken_by_lower_frozen_inference_cost"
    else:
        decision["selected_candidate"] = lowest[0]
        decision["selection_status"] = "average_precision_tie_broken_by_stable_candidate_id"
    return decision
