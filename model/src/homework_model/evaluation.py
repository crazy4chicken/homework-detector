"""Evaluation protocol and frozen-model evaluator (REQ-041–REQ-045, REQ-066).

The evaluator never fits, selects, calibrates, or tunes on the split it
evaluates. Every metric is accompanied by its evaluation count, status, and
slice/coverage context; unknown quantities are reported as missing rather than
fabricated.
"""

from __future__ import annotations

import math
import random
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any, Protocol, TypeVar, runtime_checkable

from ._canonical import sha256_hex, to_jsonable
from .calibration import Calibrator, CalibrationReport, verify_frozen_threshold
from .dataset import (
    CompanionMetadata,
    CompanionMetadataMap,
    DatasetExample,
    HardNegativeClass,
    Label,
)
from .errors import EvaluationError, FeatureError
from .exclusions import EXCLUSION_REASONS, empty_exclusion_counts
from .scoring import (
    LinearScorer,
    V1_FEATURE_NAMES,
    V1_FEATURE_SCHEMA_VERSION,
    V1_MISSINGNESS_RULE,
)

__all__ = [
    "ABLATION_FAMILIES",
    "EVALUATOR_VERSION",
    "EvaluationConfig",
    "EvaluationContext",
    "EvaluationReport",
    "Evaluator",
    "EvidenceSpan",
    "FrozenThreshold",
    "MetricEstimate",
    "ModelEvaluator",
    "REQUIRED_ABLATION_FAMILIES",
    "ablation_config_name",
]

ReportT = TypeVar("ReportT", covariant=True)
EVALUATOR_VERSION = "1.1.0"
_REQUIRED_NON_ANOMALY_SIGNALS = frozenset(
    {"bilateral_min_coverage", "max_char5_jaccard", "max_cosine"}
)
_ANOMALY_SIGNALS = frozenset(V1_FEATURE_NAMES) - _REQUIRED_NON_ANOMALY_SIGNALS
_MISSING_SIGNAL_REASON = "required_signal_unavailable"

LABEL_DEFINITIONS: Mapping[str, str] = {
    Label.COPYING_POSITIVE.value: "adjudicated copying positive (ranking target class 1)",
    Label.SHARED_SOURCE_NEGATIVE.value: "fully explained shared-source negative",
    Label.PERMITTED_COLLABORATION_NEGATIVE.value: "fully explained permitted-collaboration negative",
    Label.UNRELATED_NEGATIVE.value: "unrelated negative (target class 0)",
    Label.UNCERTAIN.value: "uncertain; excluded from metric aggregation",
}

ABLATION_FAMILIES: Mapping[str, tuple[str, ...]] = {
    "exact_hash_baseline": ("default",),
    "lexical_fuzzy_baseline": ("default",),
    "whole_document_pooling": ("default",),
    "chunked_shared_encoder": ("default",),
    "cohort_normalization": ("off", "on"),
    "normalization_view_variants": ("default", "alternate"),
    "chunk_size_overlap_variants": ("small", "large_overlap"),
    "aggregation": ("top_1", "coverage_top_k"),
    "common_source_handling": ("off", "on"),
    "evaluation_mode": ("candidate", "exhaustive"),
    "small_cohort_fallback": ("off", "on"),
    "calibration": ("off", "on"),
}
REQUIRED_ABLATION_FAMILIES: tuple[str, ...] = tuple(ABLATION_FAMILIES)


def ablation_config_name(family: str, variant: str) -> str:
    """Return the registered ``<family>:<variant>`` configuration name."""
    if family not in ABLATION_FAMILIES or variant not in ABLATION_FAMILIES[family]:
        raise EvaluationError("unknown ablation configuration", code="unknown_ablation_config")
    return f"{family}:{variant}"


@runtime_checkable
class Evaluator(Protocol[ReportT]):
    """Evaluates a model without fitting on the evaluated examples."""

    def evaluate(
        self,
        examples: Sequence[DatasetExample],
        companion_metadata: CompanionMetadataMap | None = None,
    ) -> ReportT:
        """Evaluate on the declared split and return a typed report."""
        ...


@dataclass(frozen=True, slots=True)
class EvaluationConfig:
    """Deterministic evaluation settings recorded in every report."""

    bootstrap_resamples: int = 1000
    bootstrap_seed: int = 42
    confidence_level: float = 0.95
    review_budget_k: int = 10
    review_capacity: int = 10
    fixed_precision: float = 0.90
    min_group_size: int = 2

    def __post_init__(self) -> None:
        if self.bootstrap_resamples < 0:
            raise EvaluationError("bootstrap_resamples must be non-negative", code="invalid_evaluation_config")
        if not 0.0 < self.confidence_level < 1.0:
            raise EvaluationError("confidence_level must be between zero and one", code="invalid_evaluation_config")
        if self.review_budget_k < 1 or self.review_capacity < 1:
            raise EvaluationError("review budgets must be positive", code="invalid_evaluation_config")
        if not 0.0 < self.fixed_precision <= 1.0:
            raise EvaluationError("fixed_precision must be in (0, 1]", code="invalid_evaluation_config")
        if self.min_group_size < 1:
            raise EvaluationError("min_group_size must be positive", code="invalid_evaluation_config")


@dataclass(frozen=True, slots=True)
class MetricEstimate:
    """Metric value with cluster-bootstrap interval and evaluation status."""

    value: float | None
    ci_low: float | None
    ci_high: float | None
    n: int
    status: str
    bootstrap_draws: int = 0
    valid_draws: int = 0


@dataclass(frozen=True, slots=True)
class EvidenceSpan:
    """One raw-byte evidence span on a pair side (zero-based, half-open)."""

    side: str
    start: int
    end: int
    content_hash: str | None = None
    file_id: str | None = None

    def __post_init__(self) -> None:
        if self.side not in ("left", "right"):
            raise EvaluationError("evidence span side must be left or right", code="invalid_evidence_side")
        if self.start < 0 or self.end <= self.start:
            raise EvaluationError("evidence span offsets must satisfy 0 <= start < end", code="invalid_evidence_offsets")


@dataclass(frozen=True, slots=True)
class FileContentReference:
    """File-aware authorization reference passed to the content resolver."""

    example_id: str
    side: str
    file_id: str
    content_sha256: str


@dataclass(frozen=True, slots=True)
class FrozenThreshold:
    """Frozen raw-score threshold selected on held-out calibration/check data."""

    raw_score_threshold: float
    target_precision: float
    calibration_artifact_id: str
    calibration_artifact_sha256: str
    provenance: Mapping[str, str] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not math.isfinite(self.raw_score_threshold):
            raise EvaluationError("frozen threshold must be finite", code="invalid_frozen_threshold")
        if not 0.0 < self.target_precision <= 1.0:
            raise EvaluationError("target precision must be in (0, 1]", code="invalid_frozen_threshold")
        if not self.calibration_artifact_id or not self.calibration_artifact_sha256:
            raise EvaluationError("frozen threshold requires calibration provenance", code="invalid_frozen_threshold")


@dataclass(frozen=True, slots=True)
class PairJoin:
    """Typed scoped pair join mapping an exchange example to canonical order."""

    assignment_id: str
    canonical_pair_id: str
    orientation: str = "forward"

    def __post_init__(self) -> None:
        if not self.assignment_id or not self.canonical_pair_id:
            raise EvaluationError("pair join requires assignment and canonical pair IDs", code="invalid_pair_join")
        if self.orientation not in ("forward", "swapped"):
            raise EvaluationError("orientation must be forward or swapped", code="invalid_pair_join")


@dataclass(frozen=True, slots=True)
class EvaluationContext:
    """Optional frozen inputs supplied by Lead/B for the declared split."""

    raw_scores: Mapping[str, float] = field(default_factory=dict)
    strata: Mapping[str, Mapping[str, str]] = field(default_factory=dict)
    calibration_strata: Mapping[str, Mapping[str, str]] | None = None
    gold_spans: Mapping[str, tuple[EvidenceSpan, ...]] = field(default_factory=dict)
    predicted_spans: Mapping[str, tuple[EvidenceSpan, ...]] = field(default_factory=dict)
    file_content_resolver: Callable[[FileContentReference], bytes] | None = None
    mode: str = "exhaustive"
    coverage_ledger: Mapping[str, int] = field(default_factory=dict)
    candidate_evaluated_ids: frozenset[str] | None = None
    exhaustive_reference_ids: frozenset[str] | None = None
    fully_explained_ids: frozenset[str] = field(default_factory=frozenset)
    ablation_scores: Mapping[str, Mapping[str, float]] = field(default_factory=dict)
    split_proof: Mapping[str, Any] = field(default_factory=dict)
    assignments: Mapping[str, str] = field(default_factory=dict)
    canonical_pair_ids: Mapping[str, str] = field(default_factory=dict)
    target_precision_available_on_calibration: bool | None = None
    frozen_threshold: FrozenThreshold | None = None
    exhaustive_reference_complete: bool | None = None
    exhaustive_reference_mapped_complete: bool | None = None
    exhaustive_reference_labels_determinate: bool | None = None
    exhaustive_reference_indeterminate_label_pair_count: int | None = None
    pair_joins: Mapping[str, PairJoin] = field(default_factory=dict)
    not_evaluated_ids: frozenset[str] = field(default_factory=frozenset)
    content_snapshot_digest: str = "unavailable"
    replay_provenance: Mapping[str, str] = field(default_factory=dict)
    input_exclusions: Mapping[str, int] = field(default_factory=dict)
    evidence_exclusions: Mapping[str, int] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class EvaluationReport:
    """Typed aggregate evaluation report; never contains submission content."""

    evaluator_version: str
    split: str
    dataset: Mapping[str, Any]
    label_definitions: Mapping[str, str]
    split_provenance: Mapping[str, Any]
    metrics: Mapping[str, MetricEstimate]
    slices: Mapping[str, Mapping[str, Mapping[str, MetricEstimate]]]
    hard_negative_fpr: Mapping[str, MetricEstimate]
    calibration: Mapping[str, Any]
    evidence: Mapping[str, Any]
    groups: Mapping[str, Any]
    coverage: Mapping[str, Any]
    synthetic_accounting: Mapping[str, Any]
    ablations: Mapping[str, Any]
    ablation_matrix_missing: tuple[str, ...]
    compute_cost: Mapping[str, Any]
    provenance: Mapping[str, str]
    exclusions: Mapping[str, int]
    precision_target: Mapping[str, Any]
    not_evaluated_reasons: Mapping[str, str] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return to_jsonable(self)


@dataclass(frozen=True, slots=True)
class _Ranked:
    example_id: str
    score: float
    target: int
    group: str
    hard_negative_class: str | None
    assignment: str = "unassigned"
    tie_key: str = ""


def _grouped_pr_points(rows: Sequence[_Ranked]) -> list[tuple[float, float]]:
    """Precision/recall points over distinct score thresholds (no tie splitting)."""
    positives = sum(row.target for row in rows)
    if positives == 0 or not rows:
        return []
    points: list[tuple[float, float]] = []
    hits = 0
    total = 0
    index = 0
    while index < len(rows):
        score = rows[index].score
        end = index
        group_positives = 0
        while end < len(rows) and rows[end].score == score:
            group_positives += rows[end].target
            end += 1
        hits += group_positives
        total += end - index
        points.append((hits / positives, hits / total))
        index = end
    return points


def _average_precision(rows: Sequence[_Ranked]) -> float | None:
    points = _grouped_pr_points(rows)
    if not points:
        return None
    total = 0.0
    previous_recall = 0.0
    for recall, precision in points:
        total += (recall - previous_recall) * precision
        previous_recall = recall
    return total


def _pr_auc(rows: Sequence[_Ranked]) -> float | None:
    points = _grouped_pr_points(rows)
    if not points:
        return None
    area = 0.0
    previous_recall = 0.0
    previous_precision = 1.0
    for recall, precision in points:
        area += (recall - previous_recall) * (precision + previous_precision) / 2.0
        previous_recall = recall
        previous_precision = precision
    return area


def _recall_at_k(rows: Sequence[_Ranked], k: int) -> float | None:
    positives = sum(row.target for row in rows)
    if positives == 0:
        return None
    return sum(row.target for row in rows[:k]) / positives


def _precision_at_capacity(rows: Sequence[_Ranked], capacity: int) -> float | None:
    if not rows:
        return None
    top = rows[:capacity]
    return sum(row.target for row in top) / len(top)


def _recall_at_score_threshold(rows: Sequence[_Ranked], threshold: float) -> float | None:
    positives = sum(row.target for row in rows)
    if positives == 0:
        return None
    flagged_positives = sum(1 for row in rows if row.score >= threshold and row.target == 1)
    return flagged_positives / positives


def _precision_at_score_threshold(rows: Sequence[_Ranked], threshold: float) -> float | None:
    flagged = [row for row in rows if row.score >= threshold]
    if not flagged:
        return None
    return sum(row.target for row in flagged) / len(flagged)


def _per_assignment_top_k(rows: Sequence[_Ranked], k: int, *, recall: bool) -> float | None:
    """Macro-average of precision@k or recall@k over assignments with a denominator."""
    by_assignment: dict[str, list[_Ranked]] = {}
    for row in rows:
        by_assignment.setdefault(row.assignment, []).append(row)
    values: list[float] = []
    for assignment in sorted(by_assignment):
        members = sorted(
            by_assignment[assignment], key=lambda row: (-row.score, row.tie_key, row.example_id)
        )
        if not members:
            continue
        top = members[:k]
        if recall:
            positives = sum(row.target for row in members)
            if positives == 0:
                continue
            values.append(sum(row.target for row in top) / positives)
        else:
            values.append(sum(row.target for row in top) / len(top))
    if not values:
        return None
    return math.fsum(values) / len(values)


def _quantile(sorted_values: Sequence[float], q: float) -> float:
    if len(sorted_values) == 1:
        return sorted_values[0]
    position = (len(sorted_values) - 1) * q
    lower = int(math.floor(position))
    upper = int(math.ceil(position))
    if lower == upper:
        return sorted_values[lower]
    weight = position - lower
    return sorted_values[lower] * (1.0 - weight) + sorted_values[upper] * weight


def _bootstrap_interval(
    rows: Sequence[_Ranked],
    metric: Callable[[Sequence[_Ranked]], float | None],
    config: EvaluationConfig,
) -> tuple[float | None, float | None, int, int]:
    if config.bootstrap_resamples == 0:
        return None, None, 0, 0
    groups = sorted({row.group for row in rows})
    draws = config.bootstrap_resamples
    if len(groups) < 5:
        return None, None, draws, 0
    by_group: dict[str, list[_Ranked]] = {group: [row for row in rows if row.group == group] for group in groups}
    rng = random.Random(config.bootstrap_seed)
    samples: list[float] = []
    for _ in range(draws):
        drawn = [by_group[groups[rng.randrange(len(groups))]] for _ in range(len(groups))]
        resampled = [row for block in drawn for row in block]
        resampled.sort(key=lambda row: (-row.score, row.tie_key, row.example_id))
        value = metric(resampled)
        if value is not None and math.isfinite(value):
            samples.append(value)
    if not samples:
        return None, None, draws, 0
    samples.sort()
    alpha = (1.0 - config.confidence_level) / 2.0
    return _quantile(samples, alpha), _quantile(samples, 1.0 - alpha), draws, len(samples)


def _estimate(
    rows: Sequence[_Ranked],
    metric: Callable[[Sequence[_Ranked]], float | None],
    config: EvaluationConfig,
    *,
    bootstrap: bool = True,
) -> MetricEstimate:
    value = metric(rows)
    if value is None or not math.isfinite(value):
        return MetricEstimate(
            value=None, ci_low=None, ci_high=None, n=len(rows), status="insufficient_data",
            bootstrap_draws=0, valid_draws=0,
        )
    if not bootstrap:
        return MetricEstimate(
            value=value, ci_low=None, ci_high=None, n=len(rows), status="ok",
            bootstrap_draws=0, valid_draws=0,
        )
    low, high, draws, valid_draws = _bootstrap_interval(rows, metric, config)
    status = "ok" if low is not None and high is not None else "ci_unavailable"
    return MetricEstimate(
        value=value,
        ci_low=low,
        ci_high=high,
        n=len(rows),
        status=status,
        bootstrap_draws=draws,
        valid_draws=valid_draws,
    )


def _metric_functions(config: EvaluationConfig) -> Mapping[str, Callable[[Sequence[_Ranked]], float | None]]:
    return {
        "average_precision": _average_precision,
        "pr_auc": _pr_auc,
        "recall_at_k": lambda rows: _recall_at_k(rows, config.review_budget_k),
        "precision_at_capacity": lambda rows: _precision_at_capacity(rows, config.review_capacity),
        "precision_at_k_per_assignment": lambda rows: _per_assignment_top_k(
            rows, config.review_budget_k, recall=False
        ),
        "recall_at_k_per_assignment": lambda rows: _per_assignment_top_k(
            rows, config.review_budget_k, recall=True
        ),
    }


def _primary_metrics(
    rows: Sequence[_Ranked], config: EvaluationConfig, *, bootstrap: bool = True
) -> dict[str, MetricEstimate]:
    return {
        name: _estimate(rows, metric, config, bootstrap=bootstrap)
        for name, metric in _metric_functions(config).items()
    }


def _resolve_metadata(
    examples: Sequence[DatasetExample], companion_metadata: CompanionMetadataMap | None
) -> Mapping[str, CompanionMetadata] | None:
    if companion_metadata is None:
        return None
    resolved: dict[str, CompanionMetadata] = {}
    for example in examples:
        entry = companion_metadata.get(example.example_id)
        if entry is None:
            raise EvaluationError(
                "companion metadata missing for an example", code="missing_companion_metadata"
            )
        if not isinstance(entry, CompanionMetadata):
            raise EvaluationError("companion metadata entries must be CompanionMetadata", code="invalid_companion_metadata")
        if entry.hard_negative_class is not None and not isinstance(entry.hard_negative_class, HardNegativeClass):
            raise EvaluationError("invalid hard-negative class", code="invalid_companion_metadata")
        if not isinstance(entry.synthetic, bool) or not isinstance(entry.adjudication_id, str):
            raise EvaluationError("invalid companion metadata fields", code="invalid_companion_metadata")
        if not isinstance(entry.component_id, str) or not entry.component_id:
            raise EvaluationError("companion metadata requires component_id", code="missing_component_id")
        if entry.hard_negative_class is not None and example.label in (
            Label.COPYING_POSITIVE,
            Label.UNCERTAIN,
        ):
            raise EvaluationError(
                "companion metadata conflicts with the exchange label",
                code="conflicting_companion_metadata",
            )
        resolved[example.example_id] = entry
    return resolved


def _rows_for(
    examples: Sequence[DatasetExample],
    scores: Mapping[str, float],
    metadata: Mapping[str, CompanionMetadata] | None,
    *,
    assignments: Mapping[str, str] | None = None,
    canonical_pair_ids: Mapping[str, str] | None = None,
    pair_joins: Mapping[str, PairJoin] | None = None,
) -> list[_Ranked]:
    rows: list[_Ranked] = []
    assignments = assignments or {}
    canonical_pair_ids = canonical_pair_ids or {}
    pair_joins = pair_joins or {}
    for example in examples:
        if example.label == Label.UNCERTAIN:
            continue
        score = scores.get(example.example_id)
        if score is None:
            raise EvaluationError("score missing for an evaluated example", code="missing_scores")
        if isinstance(score, bool) or not isinstance(score, (int, float)) or not math.isfinite(float(score)):
            raise EvaluationError("scores must be finite numbers", code="invalid_score")
        entry = metadata.get(example.example_id) if metadata is not None else None
        hard_negative = (
            entry.hard_negative_class.value
            if entry is not None and entry.hard_negative_class is not None
            else None
        )
        component_id = entry.component_id if entry is not None else ""
        join = pair_joins.get(example.example_id)
        if join is not None:
            assignment_value = join.assignment_id
            tie_key = join.canonical_pair_id
        else:
            assignment_value = assignments.get(example.example_id, "unassigned")
            tie_key = canonical_pair_ids.get(example.example_id, example.example_id)
        rows.append(
            _Ranked(
                example_id=example.example_id,
                score=float(score),
                target=1 if example.label == Label.COPYING_POSITIVE else 0,
                group=component_id,
                hard_negative_class=hard_negative,
                assignment=assignment_value,
                tie_key=tie_key,
            )
        )
    rows.sort(key=lambda row: (-row.score, row.tie_key, row.example_id))
    return rows


def _hard_negative_fpr(rows: Sequence[_Ranked], threshold: float | None) -> dict[str, MetricEstimate]:
    classes = sorted({row.hard_negative_class for row in rows if row.target == 0 and row.hard_negative_class})
    result: dict[str, MetricEstimate] = {}
    for cls in classes:
        members = [row for row in rows if row.target == 0 and row.hard_negative_class == cls]
        if threshold is None:
            result[cls] = MetricEstimate(None, None, None, len(members), "insufficient_data")
            continue
        false_positives = sum(1 for row in members if row.score >= threshold)
        result[cls] = MetricEstimate(false_positives / len(members), None, None, len(members), "ok")
    return result


def _capacity_threshold(rows: Sequence[_Ranked], capacity: int) -> float | None:
    if not rows:
        return None
    top = rows[:capacity]
    return top[-1].score if top else None


def _unavailable_recall(status: str, n: int = 0) -> dict[str, Any]:
    return {"value": None, "ci_low": None, "ci_high": None, "n": n, "status": status}


def _coverage_section(
    context: EvaluationContext,
    examples: Sequence[DatasetExample],
    eligible_examples: Sequence[DatasetExample],
    evaluated_count: int,
    *,
    not_evaluated_reasons: Mapping[str, str] | None = None,
) -> dict[str, Any]:
    ledger = {str(key): int(value) for key, value in context.coverage_ledger.items()}
    section: dict[str, Any] = {"mode": context.mode, "ledger": ledger}
    if context.mode not in ("exhaustive", "candidate", "unknown"):
        raise EvaluationError("mode must be exhaustive, candidate, or unknown", code="invalid_evaluation_mode")
    scoring_coverage = {
        "eligible_examples": len(eligible_examples),
        "evaluated_examples": evaluated_count,
        "excluded_examples": len(eligible_examples) - evaluated_count,
        "status": (
            "ok"
            if evaluated_count
            else ("insufficient_data" if not eligible_examples else "incomplete_coverage")
        ),
    }
    if not_evaluated_reasons:
        by_reason: dict[str, int] = {}
        for reason in not_evaluated_reasons.values():
            by_reason[reason] = by_reason.get(reason, 0) + 1
        scoring_coverage["not_evaluated_by_reason"] = dict(sorted(by_reason.items()))
    section["scoring_coverage"] = scoring_coverage
    all_ids = {example.example_id for example in examples}
    eligible_ids = {example.example_id for example in eligible_examples}

    def _reference_flag(name: str, fallback: bool | None) -> bool | None:
        if name in ledger:
            return bool(ledger[name])
        return fallback

    reference_complete = _reference_flag(
        "exhaustive_reference_complete", context.exhaustive_reference_complete
    )
    reference_mapped_complete = _reference_flag(
        "exhaustive_reference_mapped_complete",
        context.exhaustive_reference_mapped_complete,
    )
    labels_determinate = _reference_flag(
        "exhaustive_reference_labels_determinate",
        context.exhaustive_reference_labels_determinate,
    )
    indeterminate_label_pair_count = ledger.get(
        "exhaustive_reference_indeterminate_label_pair_count",
        context.exhaustive_reference_indeterminate_label_pair_count,
    )
    has_reference = (
        context.exhaustive_reference_ids is not None
        or context.exhaustive_reference_complete is not None
        or context.exhaustive_reference_mapped_complete is not None
        or context.exhaustive_reference_labels_determinate is not None
        or any(
            key in ledger
            for key in (
                "exhaustive_reference_pair_count",
                "exhaustive_reference_complete",
                "exhaustive_reference_mapped_complete",
                "exhaustive_reference_labels_determinate",
                "exhaustive_reference_indeterminate_label_pair_count",
            )
        )
    )
    if context.mode == "candidate" or (
        context.mode == "exhaustive" and has_reference
    ):
        section["status"] = (
            "incomplete_coverage" if context.mode == "candidate" else "exhaustive"
        )
        evaluated = (
            None
            if context.candidate_evaluated_ids is None
            else set(context.candidate_evaluated_ids)
        )
        reference = (
            None
            if context.exhaustive_reference_ids is None
            else set(context.exhaustive_reference_ids)
        )
        unmapped_reference = set() if reference is None else reference - all_ids
        full_pair_denominator = ledger.get("exhaustive_reference_pair_count")
        full_pair_numerator = ledger.get("candidate_evaluated_reference_pair_count")
        if full_pair_denominator is None or full_pair_numerator is None:
            if reference is not None and not reference and full_pair_denominator is None:
                section["recall"] = _unavailable_recall("insufficient_data")
            else:
                section["recall"] = _unavailable_recall(
                    "unknown", full_pair_denominator or 0
                )
        elif full_pair_denominator == 0:
            section["recall"] = _unavailable_recall("insufficient_data")
        elif reference is not None and not reference:
            section["recall"] = _unavailable_recall("insufficient_data")
        elif context.mode == "exhaustive" and reference_complete is True:
            section["recall"] = {
                "value": 1.0,
                "ci_low": None,
                "ci_high": None,
                "n": 0,
                "status": "not_applicable",
            }
        elif reference_complete is not True or unmapped_reference:
            section["recall"] = _unavailable_recall("unknown", full_pair_denominator)
        else:
            section["recall"] = {
                "value": full_pair_numerator / full_pair_denominator,
                "ci_low": None,
                "ci_high": None,
                "n": full_pair_denominator,
                "status": "ok",
            }
        section["retrieval_coverage"] = {
            "reference_pairs": full_pair_denominator,
            "evaluated_reference_pairs": full_pair_numerator,
            "reference_examples": None if reference is None else len(reference),
            "retrieved_examples": None if evaluated is None else len(evaluated),
            "reference_complete": reference_complete,
            "reference_mapped_complete": reference_mapped_complete,
            "reference_labels_determinate": labels_determinate,
            "indeterminate_label_pair_count": indeterminate_label_pair_count,
            "status": section["recall"]["status"],
        }

        mapped_positive_reference = (
            set()
            if reference is None
            else {
                example.example_id
                for example in examples
                if example.example_id in reference
                and example.example_id in eligible_ids
                and example.label == Label.COPYING_POSITIVE
            }
        )
        labels_gate = (
            reference_mapped_complete is True
            and labels_determinate is True
            and not unmapped_reference
        )
        full_positive_denominator = ledger.get("exhaustive_reference_positive_count")
        full_positive_numerator = ledger.get("candidate_evaluated_reference_positive_count")
        if (
            context.mode == "exhaustive"
            and reference_complete is True
            and labels_gate
        ):
            pass
        elif reference is None:
            section["copying_positive_recall"] = {
                "value": None,
                "n": 0,
                "status": "unknown",
            }
            section["missed_positive_count"] = None
            section["missed_positive_ids"] = None
        elif not reference:
            section["copying_positive_recall"] = {
                "value": None,
                "n": 0,
                "status": "insufficient_data",
            }
            section["missed_positive_count"] = 0
            section["missed_positive_ids"] = ()
        elif not labels_gate:
            section["copying_positive_recall"] = {
                "value": None,
                "n": full_positive_denominator or 0,
                "status": "unknown",
            }
            section["missed_positive_count"] = None
            section["missed_positive_ids"] = None
        elif full_positive_denominator is not None or full_positive_numerator is not None:
            if full_positive_denominator is None or full_positive_numerator is None:
                section["copying_positive_recall"] = {
                    "value": None,
                    "n": full_positive_denominator or 0,
                    "status": "unknown",
                }
                section["missed_positive_count"] = None
                section["missed_positive_ids"] = None
            elif full_positive_denominator == 0:
                section["copying_positive_recall"] = {
                    "value": None,
                    "n": 0,
                    "status": "insufficient_data",
                }
                section["missed_positive_count"] = 0
                section["missed_positive_ids"] = ()
            else:
                section["copying_positive_recall"] = {
                    "value": full_positive_numerator / full_positive_denominator,
                    "n": full_positive_denominator,
                    "status": "ok",
                }
                section["missed_positive_count"] = max(
                    full_positive_denominator - full_positive_numerator, 0
                )
                section["missed_positive_ids"] = (
                    None
                    if evaluated is None
                    else tuple(sorted(mapped_positive_reference - evaluated))
                )
        elif not mapped_positive_reference:
            section["copying_positive_recall"] = {
                "value": None,
                "n": 0,
                "status": "insufficient_data",
            }
            section["missed_positive_count"] = 0
            section["missed_positive_ids"] = ()
        elif evaluated is None:
            section["copying_positive_recall"] = {
                "value": None,
                "n": len(mapped_positive_reference),
                "status": "unknown",
            }
            section["missed_positive_count"] = None
            section["missed_positive_ids"] = None
        else:
            covered_positives = len(mapped_positive_reference & evaluated)
            missed = tuple(sorted(mapped_positive_reference - evaluated))
            section["copying_positive_recall"] = {
                "value": covered_positives / len(mapped_positive_reference),
                "n": len(mapped_positive_reference),
                "status": "ok",
            }
            section["missed_positive_count"] = len(missed)
            section["missed_positive_ids"] = missed
    elif context.mode == "exhaustive":
        section["status"] = "exhaustive"
        section["recall"] = {"value": 1.0, "ci_low": None, "ci_high": None, "n": 0, "status": "not_applicable"}
        section["retrieval_coverage"] = {
            "reference_pairs": None,
            "evaluated_reference_pairs": None,
            "status": "not_applicable",
        }
    else:
        section["status"] = "unknown"
        section["recall"] = _unavailable_recall("unknown")
        section["retrieval_coverage"] = {
            "reference_pairs": None,
            "evaluated_reference_pairs": None,
            "status": "unknown",
        }
    return section


def _evaluate_evidence(
    examples: Sequence[DatasetExample],
    gold_spans: Mapping[str, Sequence[EvidenceSpan]],
    predicted_spans: Mapping[str, Sequence[EvidenceSpan]],
    *,
    file_resolver: Callable[[FileContentReference], bytes] | None = None,
    pair_joins: Mapping[str, PairJoin] | None = None,
    skipped_gold_examples: int = 0,
    evidence_exclusions: Mapping[str, int] | None = None,
) -> dict[str, Any]:
    base_exclusions = {
        str(key): int(value) for key, value in (evidence_exclusions or {}).items()
    }
    effective_skipped_gold = max(
        skipped_gold_examples, int(base_exclusions.get("skipped_gold", 0))
    )

    def _exclusion_counts(missing_prediction_count: int = 0) -> dict[str, int]:
        merged = dict(base_exclusions)
        if missing_prediction_count:
            merged["missing_prediction_output"] = (
                merged.get("missing_prediction_output", 0) + missing_prediction_count
            )
        if effective_skipped_gold:
            merged["skipped_gold"] = effective_skipped_gold
        return merged

    def _unavailable(reason: str, missing_prediction_count: int = 0) -> dict[str, Any]:
        return {
            "status": "unavailable",
            "reason": reason,
            "excluded_missing_prediction_examples": missing_prediction_count,
            "excluded_skipped_gold_examples": effective_skipped_gold,
            "exclusion_reason_counts": _exclusion_counts(missing_prediction_count),
        }

    if not gold_spans and not predicted_spans:
        return _unavailable("no evidence spans supplied")
    if not gold_spans:
        return _unavailable("both gold and predicted spans are required")
    if file_resolver is None:
        return _unavailable("file-aware authorized content resolver is required")
    gold_examples = {example_id for example_id, spans in gold_spans.items() if spans}
    if not gold_examples:
        return _unavailable("no gold evidence spans supplied")
    predicted_present = set(predicted_spans)
    missing_prediction_examples = sorted(gold_examples - predicted_present)
    evaluated_gold_ids = gold_examples & predicted_present
    if not evaluated_gold_ids:
        return _unavailable(
            "predicted evidence output is missing", len(missing_prediction_examples)
        )
    by_id = {example.example_id: example for example in examples}

    def _flip(side: str) -> str:
        return "right" if side == "left" else "left"

    def _canonical_side(span: Any, *, swapped: bool) -> str:
        if not isinstance(span, EvidenceSpan):
            raise EvaluationError("evidence spans must be EvidenceSpan records", code="invalid_evidence_span")
        return _flip(span.side) if swapped else span.side

    def _is_utf8_boundary(raw: bytes, offset: int) -> bool:
        if offset < 0 or offset > len(raw):
            return False
        return offset == len(raw) or (raw[offset] & 0xC0) != 0x80

    def _same_file_identity(left: EvidenceSpan, right: EvidenceSpan, *, strict: bool) -> bool:
        if left.file_id != right.file_id:
            return False
        if strict:
            return (
                left.content_hash is not None
                and right.content_hash is not None
                and left.content_hash.lower() == right.content_hash.lower()
            )
        if left.content_hash is not None and right.content_hash is not None:
            return left.content_hash.lower() == right.content_hash.lower()
        return True

    referenced_ids = sorted(evaluated_gold_ids | predicted_present)
    total_spans = 0
    valid_offset = 0
    hash_checked = 0
    hash_valid = 0
    matched_pairs: list[float] = []
    predicted_total = 0
    gold_total = 0
    top_evidence_examples = 0
    top_evidence_hits = 0
    for example_id in referenced_ids:
        example = by_id.get(example_id)
        if example is None:
            raise EvaluationError("evidence references an unknown example", code="unknown_evidence_example")
        join = (pair_joins or {}).get(example_id)
        scoped_joins = bool(pair_joins)
        swapped = join is not None and join.orientation == "swapped"
        strict_identity = file_resolver is not None or scoped_joins
        # Both gold and predicted spans are supplied exchange-oriented; validate and
        # canonicalize each once, keeping the original exchange side for resolution.
        gold_canon = [
            (span, _canonical_side(span, swapped=swapped))
            for span in tuple(gold_spans.get(example_id, ()))
        ]
        predicted_canon = [
            (span, _canonical_side(span, swapped=swapped))
            for span in tuple(predicted_spans.get(example_id, ()))
        ]
        content_cache: dict[tuple[str, str, str], bytes] = {}
        gold_by_side: dict[str, list[EvidenceSpan]] = {"left": [], "right": []}
        predicted_by_side: dict[str, list[EvidenceSpan]] = {"left": [], "right": []}
        for canonical_spans, bucket in (
            (gold_canon, gold_by_side),
            (predicted_canon, predicted_by_side),
        ):
            for span, canonical_side in canonical_spans:
                total_spans += 1
                exchange_side = span.side
                if not span.file_id:
                    raise EvaluationError("file-aware evidence requires a file_id", code="missing_file_id")
                if not span.content_hash:
                    raise EvaluationError("file-aware evidence requires a content_hash", code="missing_content_hash")
                cache_key = (exchange_side, span.file_id, span.content_hash)
                content = content_cache.get(cache_key)
                if content is None:
                    try:
                        content = file_resolver(
                            FileContentReference(
                                example_id, exchange_side, span.file_id, span.content_hash
                            )
                        )
                    except EvaluationError:
                        raise
                    except Exception as exc:  # authorized resolver failure is reported, never content
                        raise EvaluationError("content resolver failed", code="resolver_failed") from exc
                    if not isinstance(content, (bytes, bytearray)):
                        raise EvaluationError("content resolver returned non-bytes content", code="invalid_resolver_content")
                    content = bytes(content)
                    try:
                        content.decode("utf-8")
                    except UnicodeDecodeError as exc:
                        raise EvaluationError("content resolver returned non-UTF-8 content", code="invalid_utf8") from exc
                    content_cache[cache_key] = content
                hash_checked += 1
                if span.content_hash.lower() == sha256_hex(content):
                    hash_valid += 1
                else:
                    raise EvaluationError(
                        "evidence content hash does not match resolver content",
                        code="content_hash_mismatch",
                    )
                offset_valid = (
                    0 <= span.start < span.end <= len(content)
                    and _is_utf8_boundary(content, span.start)
                    and _is_utf8_boundary(content, span.end)
                )
                if offset_valid:
                    valid_offset += 1
                    bucket[canonical_side].append(span)
        for side in ("left", "right"):
            gold_side = gold_by_side[side]
            predicted_side = predicted_by_side[side]
            gold_total += len(gold_side)
            predicted_total += len(predicted_side)
            candidates: list[tuple[float, int, int]] = []
            for pi, pspan in enumerate(predicted_side):
                for gi, gspan in enumerate(gold_side):
                    if not _same_file_identity(pspan, gspan, strict=strict_identity):
                        continue
                    overlap = min(pspan.end, gspan.end) - max(pspan.start, gspan.start)
                    if overlap > 0:
                        union = max(pspan.end, gspan.end) - min(pspan.start, gspan.start)
                        candidates.append((overlap / union, pi, gi))
            candidates.sort(key=lambda item: (-item[0], item[1], item[2]))
            used_p: set[int] = set()
            used_g: set[int] = set()
            for iou, pi, gi in candidates:
                if pi in used_p or gi in used_g:
                    continue
                used_p.add(pi)
                used_g.add(gi)
                matched_pairs.append(iou)
            if gold_side:
                top_evidence_examples += 1
                if predicted_side:
                    top = predicted_side[0]
                    if any(
                        _same_file_identity(top, g, strict=strict_identity)
                        and min(top.end, g.end) - max(top.start, g.start) > 0
                        for g in gold_side
                    ):
                        top_evidence_hits += 1
    matched = len(matched_pairs)
    precision = matched / predicted_total if predicted_total else None
    recall = matched / gold_total if gold_total else None
    mean_iou = math.fsum(matched_pairs) / matched if matched else None
    combined = valid_offset / total_spans if total_spans else 0.0
    hash_ratio = hash_valid / hash_checked if hash_checked else None
    result = {
        "status": "ok" if total_spans and combined == 1.0 and (hash_ratio in (None, 1.0)) else "failed",
        "total_spans": total_spans,
        "offset_validity": combined,
        "hash_validity": hash_ratio,
        "offset_hash_validity": combined if hash_ratio in (None, 1.0) else min(combined, hash_ratio),
        "span_precision": precision,
        "span_recall": recall,
        "mean_iou": mean_iou,
        "matched_spans": matched,
        "predicted_spans": predicted_total,
        "gold_spans": gold_total,
        "top_evidence_contains_copied_passage_rate": (
            top_evidence_hits / top_evidence_examples if top_evidence_examples else None
        ),
        "top_evidence_examples": top_evidence_examples,
        "excluded_missing_prediction_examples": len(missing_prediction_examples),
        "excluded_skipped_gold_examples": effective_skipped_gold,
        "exclusion_reason_counts": _exclusion_counts(len(missing_prediction_examples)),
    }
    return result

def _group_section(rows: Sequence[_Ranked], threshold: float | None, min_group_size: int) -> dict[str, Any]:
    groups: dict[str, list[_Ranked]] = {}
    for row in rows:
        groups.setdefault(row.group, []).append(row)
    large_groups = {group: members for group, members in groups.items() if len(members) >= min_group_size}
    large_negatives = [row for members in large_groups.values() for row in members if row.target == 0]
    negatives = [row for row in rows if row.target == 0]
    section: dict[str, Any] = {
        "groups": len(groups),
        "large_groups": len(large_groups),
        "min_group_size": min_group_size,
        "threshold": threshold,
    }
    if threshold is None or not negatives:
        section["overmerge_false_high_risk_rate"] = None
        section["status"] = "insufficient_data"
        return section
    if not large_negatives:
        section["overmerge_false_high_risk_rate"] = None
        section["status"] = "insufficient_data"
        return section
    flagged_large = sum(1 for row in large_negatives if row.score >= threshold)
    flagged_all = sum(1 for row in negatives if row.score >= threshold)
    section["overmerge_false_high_risk_rate"] = flagged_large / len(large_negatives)
    section["false_high_risk_rate"] = flagged_all / len(negatives)
    section["large_group_negatives"] = len(large_negatives)
    section["status"] = "ok"
    return section


def _verified_calibration_report(calibrator: Calibrator) -> CalibrationReport | None:
    report = calibrator.report
    if report is None or calibrator.quality_status != "verified":
        return None
    if report.artifact_id != calibrator.artifact_id:
        return None
    if report.artifact_sha256.lower() != calibrator.artifact_sha256.lower():
        return None
    return report


def _resolve_frozen_threshold(
    calibrator: Calibrator | None,
    threshold: FrozenThreshold | None,
) -> tuple[FrozenThreshold | None, str | None]:
    if threshold is None:
        return None, "no_verified_frozen_threshold"
    if calibrator is None:
        raise EvaluationError(
            "frozen threshold requires a verified calibration artifact and quality report",
            code="frozen_threshold_provenance_mismatch",
        )
    try:
        verified = verify_frozen_threshold(calibrator, threshold)
    except EvaluationError as exc:
        if exc.code == "calibration_quality_unavailable":
            return None, exc.code
        raise
    return verified, None


class ModelEvaluator:
    """Frozen-model evaluator; never fits, calibrates, or tunes thresholds."""

    version = EVALUATOR_VERSION

    def __init__(
        self,
        scorer: LinearScorer | None = None,
        *,
        feature_provider: Callable[[DatasetExample], Mapping[str, float]] | None = None,
        calibrator: Calibrator | None = None,
        context: EvaluationContext | None = None,
        config: EvaluationConfig | None = None,
        provenance: Mapping[str, str] | None = None,
    ) -> None:
        self._scorer = scorer
        self._feature_provider = feature_provider
        self._calibrator = calibrator
        self._context = context or EvaluationContext()
        self._config = config or EvaluationConfig()
        self._provenance = dict(provenance or {})

    @property
    def config(self) -> EvaluationConfig:
        return self._config

    def _scores(self, examples: Sequence[DatasetExample]) -> tuple[dict[str, float], dict[str, str]]:
        context = self._context
        scores: dict[str, float] = {}
        not_evaluated: dict[str, str] = {}
        for example in examples:
            if example.label == Label.UNCERTAIN:
                continue
            if example.example_id in context.raw_scores:
                scores[example.example_id] = context.raw_scores[example.example_id]
        missing = [
            example for example in examples
            if example.label != Label.UNCERTAIN and example.example_id not in scores
        ]
        if missing:
            if self._scorer is None or self._feature_provider is None:
                raise EvaluationError("scores missing and no scorer/feature provider supplied", code="missing_scores")
            self._require_v1_scoring_scorer()
            for example in missing:
                try:
                    features = self._feature_provider(example)
                except FeatureError as exc:
                    if exc.code != _MISSING_SIGNAL_REASON:
                        raise
                    not_evaluated[example.example_id] = _MISSING_SIGNAL_REASON
                    continue
                try:
                    scores[example.example_id] = self._scorer.score(features)
                except FeatureError as exc:
                    if not ModelEvaluator._only_required_non_anomaly_signal_unavailable(
                        features, exc
                    ):
                        raise
                    not_evaluated[example.example_id] = _MISSING_SIGNAL_REASON
        return scores, not_evaluated

    @staticmethod
    def _only_required_non_anomaly_signal_unavailable(
        features: object, error: FeatureError
    ) -> bool:
        """Classify only absent/non-finite required non-anomaly signals.

        A missing or non-finite anomaly/missingness pair is a malformed
        feature record, not signal unavailability: unavailability of the
        robust cohort anomaly must be represented by the feature provider as
        anomaly 0 with missingness_flag 1 before scoring.
        """
        if error.code not in ("missing_feature", "non_finite_feature"):
            return False
        if not isinstance(features, Mapping):
            return False
        if not features:
            # An empty feature map means the provider produced none of the
            # required signals at all; that is signal unavailability.
            return error.code == "missing_feature"
        if any(
            not isinstance(name, str) or name not in V1_FEATURE_NAMES for name in features
        ):
            return False
        missing_required = False
        for name in _REQUIRED_NON_ANOMALY_SIGNALS:
            if name not in features:
                missing_required = True
                continue
            value = features[name]
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                return False
            if not math.isfinite(float(value)):
                missing_required = True
        if not missing_required:
            return False
        for name in _ANOMALY_SIGNALS:
            if name not in features:
                return False
            value = features[name]
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                return False
            if not math.isfinite(float(value)):
                return False
        return True

    def _require_v1_scoring_scorer(self) -> None:
        artifact = getattr(self._scorer, "artifact", None)
        if artifact is None:
            raise EvaluationError(
                "frozen scorer must declare the v1 feature contract before scoring",
                code="scorer_not_v1_compatible",
            )
        compatible = (
            getattr(artifact, "feature_schema_version", None) == V1_FEATURE_SCHEMA_VERSION
            and getattr(artifact, "missingness_rule", None) == V1_MISSINGNESS_RULE
            and getattr(self._scorer, "is_v1_compatible", False) is True
        )
        if not compatible:
            raise EvaluationError(
                "frozen scorer does not declare the complete v1 feature contract",
                code="scorer_not_v1_compatible",
            )

    def _calibration_section(self, examples: Sequence[DatasetExample], scores: Mapping[str, float]) -> dict[str, Any]:
        calibrator = self._calibrator
        if calibrator is None:
            return {"status": "not_configured"}
        artifact = calibrator.artifact
        report = _verified_calibration_report(calibrator)
        calibration_strata = (
            self._context.calibration_strata
            if self._context.calibration_strata is not None
            else self._context.strata
        )
        status_counts: dict[str, int] = {"calibrated": 0, "uncalibrated": 0, "fully_explained": 0}
        for example in examples:
            if example.label == Label.UNCERTAIN:
                continue
            outcome = calibrator.calibrate(
                scores[example.example_id],
                stratum=calibration_strata.get(example.example_id),
                fully_explained=example.example_id in self._context.fully_explained_ids,
            )
            status_counts[outcome.status] = status_counts.get(outcome.status, 0) + 1
        section: dict[str, Any] = {
            "status": "ok",
            "target": artifact.target,
            "reference_population": artifact.reference_population,
            "base_rate": artifact.base_rate,
            "artifact_id": artifact.artifact_id,
            "artifact_sha256": calibrator.artifact_sha256,
            "quality_verified": report is not None,
            "stratum_names": list(artifact.stratum_names),
            "support_records": [record.to_dict() for record in artifact.support_records],
            "applicability_domain": {key: [low, high] for key, low, high in artifact.applicability},
            "outcome_status_counts": status_counts,
            "risk_band_policy": "core-owned thresholds; model calibration emits no risk band",
        }
        if report is not None:
            section["quality"] = report.quality.to_dict()
            section["stratum_quality"] = {
                key: value.to_dict() for key, value in report.stratum_quality.items()
            }
            section["supported_strata"] = list(report.supported_strata)
            section["unsupported_strata"] = list(report.unsupported_strata)
            section["calibration_exclusions"] = dict(report.excluded)
        return section

    def _ablations(
        self,
        examples: Sequence[DatasetExample],
        metadata: Mapping[str, CompanionMetadata] | None,
        config: EvaluationConfig,
    ) -> tuple[dict[str, Any], tuple[str, ...]]:
        supplied = self._context.ablation_scores
        results: dict[str, Any] = {}
        present_families: set[str] = set()
        for config_name in sorted(supplied):
            family = config_name.split(":", 1)[0]
            if family not in ABLATION_FAMILIES:
                raise EvaluationError("unknown ablation family", code="unknown_ablation_family")
            present_families.add(family)
            config_examples = [
                example for example in examples if example.example_id in supplied[config_name]
            ]
            rows = _rows_for(
                config_examples,
                supplied[config_name],
                metadata,
                assignments=self._context.assignments,
                canonical_pair_ids=self._context.canonical_pair_ids,
                pair_joins=self._context.pair_joins,
            )
            primary = _primary_metrics(rows, config, bootstrap=False)
            results[config_name] = {
                "family": family,
                "variant": config_name.split(":", 1)[1] if ":" in config_name else None,
                "metrics": {name: estimate.value for name, estimate in primary.items()},
                "compute_cost": {"examples_scored": len(rows), "bootstrap_resamples": 0},
                "status": "ok",
            }
        missing = tuple(family for family in REQUIRED_ABLATION_FAMILIES if family not in present_families)
        return results, missing

    def evaluate(
        self,
        examples: Sequence[DatasetExample],
        companion_metadata: CompanionMetadataMap | None = None,
    ) -> EvaluationReport:
        if not isinstance(examples, Sequence) or isinstance(examples, (str, bytes)) or not examples:
            raise EvaluationError("examples must be a non-empty sequence", code="empty_evaluation_set")
        if any(not isinstance(example, DatasetExample) for example in examples):
            raise EvaluationError("examples must be DatasetExample records", code="invalid_example")
        seen_ids: set[str] = set()
        for example in examples:
            if example.example_id in seen_ids:
                raise EvaluationError("duplicate example_id in evaluation set", code="duplicate_example_id")
            seen_ids.add(example.example_id)
        splits = sorted({example.split.value for example in examples})
        if len(splits) != 1:
            raise EvaluationError("evaluation must target one declared split", code="split_lock_violation")
        split_name = splits[0]
        metadata = _resolve_metadata(examples, companion_metadata)
        exclusions: dict[str, int] = empty_exclusion_counts()
        for reason, count in self._context.input_exclusions.items():
            if not isinstance(reason, str) or not reason:
                raise EvaluationError("input exclusion reasons must be non-empty strings", code="invalid_exclusions")
            if isinstance(count, bool) or not isinstance(count, int) or count < 0:
                raise EvaluationError("input exclusion counts must be non-negative integers", code="invalid_exclusions")
            exclusions[reason] = exclusions.get(reason, 0) + count
        evidence_exclusions: dict[str, int] = {}
        for reason, count in (self._context.evidence_exclusions or {}).items():
            if not isinstance(reason, str) or not reason:
                raise EvaluationError("evidence exclusion reasons must be non-empty strings", code="invalid_exclusions")
            if isinstance(count, bool) or not isinstance(count, int) or count < 0:
                raise EvaluationError("evidence exclusion counts must be non-negative integers", code="invalid_exclusions")
            evidence_exclusions[reason] = evidence_exclusions.get(reason, 0) + count
        eligible_examples: list[DatasetExample] = []
        for example in examples:
            if example.label == Label.UNCERTAIN:
                exclusions["uncertain"] += 1
                continue
            if split_name != "train" and metadata is not None and metadata[example.example_id].synthetic:
                # Synthetic rows are authorized train-only development fitting
                # supplements; calibration/validation/test metrics exclude them.
                exclusions["synthetic"] += 1
                continue
            eligible_examples.append(example)
        coverage_examples = tuple(eligible_examples)
        explicit_not_evaluated = self._context.not_evaluated_ids
        not_evaluated_reasons: dict[str, str] = {}
        if explicit_not_evaluated:
            remaining: list[DatasetExample] = []
            skipped = 0
            for example in eligible_examples:
                if example.example_id in explicit_not_evaluated:
                    skipped += 1
                    not_evaluated_reasons[example.example_id] = "declared_not_evaluated"
                else:
                    remaining.append(example)
            exclusions["not_evaluated"] += skipped
            eligible_examples = remaining
        scores, auto_not_evaluated = self._scores(eligible_examples)
        if auto_not_evaluated:
            eligible_examples = [
                example for example in eligible_examples
                if example.example_id not in auto_not_evaluated
            ]
            exclusions["not_evaluated"] += len(auto_not_evaluated)
            not_evaluated_reasons.update(auto_not_evaluated)
        rows = _rows_for(
            eligible_examples,
            scores,
            metadata,
            assignments=self._context.assignments,
            canonical_pair_ids=self._context.canonical_pair_ids,
            pair_joins=self._context.pair_joins,
        )
        config = self._config

        metrics = _primary_metrics(rows, config)
        precision_available = self._context.target_precision_available_on_calibration
        frozen_threshold = self._context.frozen_threshold
        verified_threshold, threshold_reason = _resolve_frozen_threshold(
            self._calibrator, frozen_threshold
        )
        fallback_to = [
            "average_precision",
            "precision_at_k_per_assignment",
            "recall_at_k_per_assignment",
        ]
        if verified_threshold is not None and precision_available is not False:
            recall_at_threshold = _estimate(
                rows,
                lambda resampled: _recall_at_score_threshold(
                    resampled, verified_threshold.raw_score_threshold
                ),
                config,
            )
            precision_at_threshold = _estimate(
                rows,
                lambda resampled: _precision_at_score_threshold(
                    resampled, verified_threshold.raw_score_threshold
                ),
                config,
            )
            metrics["recall_at_target_precision"] = recall_at_threshold
            metrics["precision_at_target_precision"] = precision_at_threshold
            metrics["recall_at_fixed_precision"] = recall_at_threshold
            if recall_at_threshold.value is None or precision_at_threshold.value is None:
                frozen_status = "unavailable"
                frozen_reason = (
                    "recall_at_threshold_unavailable"
                    if recall_at_threshold.value is None
                    else "precision_at_threshold_unavailable"
                )
            elif precision_at_threshold.value >= verified_threshold.target_precision:
                frozen_status = "met"
                frozen_reason = None
            else:
                frozen_status = "target_unmet"
                frozen_reason = None
            precision_target = {
                "target_precision": verified_threshold.target_precision,
                "raw_score_threshold": verified_threshold.raw_score_threshold,
                "calibration_artifact_id": verified_threshold.calibration_artifact_id,
                "calibration_artifact_sha256": verified_threshold.calibration_artifact_sha256,
                "recall_at_target_precision": recall_at_threshold.value,
                "precision_at_target_precision": precision_at_threshold.value,
                "status": frozen_status,
                "fallback_to": fallback_to if frozen_status == "unavailable" else [],
                "fallback_output": None,
            }
            if frozen_reason is not None:
                precision_target["reason"] = frozen_reason
        else:
            if precision_available is False:
                unavailable_status = "unavailable_on_calibration"
                unavailable_reason = "calibration_target_unavailable"
                fallback_output = "ordinal_uncalibrated_only"
            elif threshold_reason in (
                "calibration_quality_unavailable",
                "calibration_support_unavailable",
            ):
                unavailable_status = "unavailable"
                unavailable_reason = threshold_reason
                fallback_output = "ordinal_uncalibrated_only"
            else:
                unavailable_status = "unavailable"
                unavailable_reason = threshold_reason or "no_verified_frozen_threshold"
                fallback_output = None
            unavailable_estimate = MetricEstimate(
                value=None,
                ci_low=None,
                ci_high=None,
                n=len(rows),
                status=unavailable_status,
                bootstrap_draws=0,
                valid_draws=0,
            )
            metrics["recall_at_fixed_precision"] = unavailable_estimate
            if frozen_threshold is not None:
                metrics["recall_at_target_precision"] = unavailable_estimate
                metrics["precision_at_target_precision"] = unavailable_estimate
            precision_target = {
                "target_precision": (
                    verified_threshold.target_precision
                    if verified_threshold is not None
                    else config.fixed_precision
                ),
                "recall_at_target_precision": None,
                "status": unavailable_status,
                "fallback_to": fallback_to,
                "fallback_output": fallback_output,
                "reason": unavailable_reason,
            }
            if verified_threshold is not None:
                precision_target.update(
                    {
                        "raw_score_threshold": verified_threshold.raw_score_threshold,
                        "calibration_artifact_id": verified_threshold.calibration_artifact_id,
                        "calibration_artifact_sha256": verified_threshold.calibration_artifact_sha256,
                        "precision_at_target_precision": None,
                    }
                )

        slice_values: dict[str, set[str]] = {}
        for example in eligible_examples:
            assignment = self._context.strata.get(example.example_id, {})
            for name, value in assignment.items():
                slice_values.setdefault(str(name), set()).add(str(value))
        slices: dict[str, dict[str, dict[str, MetricEstimate]]] = {}
        for name in sorted(slice_values):
            slices[name] = {}
            for value in sorted(slice_values[name]):
                subset = [
                    row
                    for row in rows
                    if str(self._context.strata.get(row.example_id, {}).get(name, "")) == value
                ]
                subset_metrics = _primary_metrics(subset, config)
                if verified_threshold is not None and precision_available is not False:
                    recall_value = _recall_at_score_threshold(
                        subset, verified_threshold.raw_score_threshold
                    )
                    precision_value = _precision_at_score_threshold(
                        subset, verified_threshold.raw_score_threshold
                    )
                    recall_estimate = MetricEstimate(
                        value=recall_value,
                        ci_low=None,
                        ci_high=None,
                        n=len(subset),
                        status="ok" if recall_value is not None else "insufficient_data",
                    )
                    subset_metrics["recall_at_target_precision"] = recall_estimate
                    subset_metrics["recall_at_fixed_precision"] = recall_estimate
                    subset_metrics["precision_at_target_precision"] = MetricEstimate(
                        value=precision_value,
                        ci_low=None,
                        ci_high=None,
                        n=len(subset),
                        status="ok" if precision_value is not None else "insufficient_data",
                    )
                else:
                    unavailable_slice = MetricEstimate(
                        value=None,
                        ci_low=None,
                        ci_high=None,
                        n=len(subset),
                        status=precision_target["status"],
                    )
                    subset_metrics["recall_at_fixed_precision"] = unavailable_slice
                    if frozen_threshold is not None:
                        subset_metrics["recall_at_target_precision"] = unavailable_slice
                        subset_metrics["precision_at_target_precision"] = unavailable_slice
                slices[name][value] = subset_metrics

        threshold = _capacity_threshold(rows, config.review_capacity)
        hard_negative = _hard_negative_fpr(rows, threshold)

        composition: dict[str, int] = {}
        by_label: dict[str, int] = {}
        for example in eligible_examples:
            composition[example.split.value] = composition.get(example.split.value, 0) + 1
            by_label[example.label.value] = by_label.get(example.label.value, 0) + 1
        uncertain = sum(1 for example in examples if example.label == Label.UNCERTAIN)

        synthetic_count = 0
        adjudications: set[str] = set()
        if metadata is not None:
            for entry in metadata.values():
                synthetic_count += int(entry.synthetic)
                adjudications.add(entry.adjudication_id)
        synthetic_accounting = {
            "supplied": metadata is not None,
            "synthetic": synthetic_count,
            "real": len(examples) - synthetic_count if metadata is not None else None,
            "fraction_synthetic": synthetic_count / len(examples) if metadata is not None else None,
            "adjudication_ids": len(adjudications) if metadata is not None else None,
        }

        split_provenance = {
            "split": split_name,
            "split_proof_supplied": bool(self._context.split_proof),
            "split_proof": dict(self._context.split_proof),
        }

        provenance: dict[str, str] = {"evaluator_version": EVALUATOR_VERSION}
        provenance.update({str(key): str(value) for key, value in self._provenance.items()})
        provenance["content_snapshot_digest"] = str(self._context.content_snapshot_digest)
        for key, value in self._context.replay_provenance.items():
            provenance[f"replay_{key}"] = str(value)
        if self._scorer is not None:
            provenance["scorer_artifact_id"] = self._scorer.artifact_id
            provenance["scorer_artifact_sha256"] = self._scorer.artifact_sha256
        if self._calibrator is not None:
            provenance["calibrator_artifact_id"] = self._calibrator.artifact_id
            provenance["calibrator_artifact_sha256"] = self._calibrator.artifact_sha256
            provenance["calibration_quality_status"] = str(self._calibrator.quality_status)
            if _verified_calibration_report(self._calibrator) is not None:
                provenance["calibration_report_sha256"] = str(self._calibrator.report_sha256)
        threshold_provenance = verified_threshold
        if threshold_provenance is not None:
            provenance["frozen_threshold_raw_score_threshold"] = str(
                threshold_provenance.raw_score_threshold
            )
            provenance["frozen_threshold_target_precision"] = str(
                threshold_provenance.target_precision
            )
            provenance["frozen_threshold_artifact_id"] = threshold_provenance.calibration_artifact_id
            provenance["frozen_threshold_artifact_sha256"] = (
                threshold_provenance.calibration_artifact_sha256
            )
            for key, value in threshold_provenance.provenance.items():
                provenance[f"frozen_threshold_{key}"] = str(value)
        provenance["bootstrap_seed"] = str(config.bootstrap_seed)
        provenance["bootstrap_resamples"] = str(config.bootstrap_resamples)
        provenance["confidence_level"] = str(config.confidence_level)
        provenance["review_budget_k"] = str(config.review_budget_k)
        provenance["review_capacity"] = str(config.review_capacity)
        provenance["fixed_precision"] = str(config.fixed_precision)

        ablations, missing = self._ablations(eligible_examples, metadata, config)
        retrieved_examples = list(coverage_examples)
        if self._context.candidate_evaluated_ids is not None:
            retrieved_ids = set(self._context.candidate_evaluated_ids)
            retrieved_examples = [
                example for example in coverage_examples if example.example_id in retrieved_ids
            ]
        evidence_ids = {example.example_id for example in retrieved_examples}
        skipped_gold_examples = sum(
            1
            for example_id, spans in self._context.gold_spans.items()
            if spans and example_id not in evidence_ids
        )
        evidence_gold = {key: value for key, value in self._context.gold_spans.items() if key in evidence_ids}
        evidence_predicted = {key: value for key, value in self._context.predicted_spans.items() if key in evidence_ids}
        compute_cost = {
            "examples_evaluated": len(rows),
            "examples_total": len(examples),
            "bootstrap_resamples": config.bootstrap_resamples,
            "bootstrap_metric_evaluations": config.bootstrap_resamples
            * (len(metrics) + sum(len(values) * len(metrics) for values in slice_values.values())),
            "ablations_evaluated": len(ablations),
        }
        return EvaluationReport(
            evaluator_version=EVALUATOR_VERSION,
            split=split_name,
            dataset={
                "n_examples": len(examples),
                "by_split": composition,
                "by_label": by_label,
                "n_usable": len(rows),
                "n_uncertain_excluded": uncertain,
                "n_synthetic_excluded": exclusions["synthetic"],
            },
            label_definitions=dict(LABEL_DEFINITIONS),
            split_provenance=split_provenance,
            metrics=metrics,
            slices=slices,
            hard_negative_fpr=hard_negative,
            calibration=self._calibration_section(eligible_examples, scores),
            evidence=_evaluate_evidence(
                retrieved_examples,
                evidence_gold,
                evidence_predicted,
                file_resolver=self._context.file_content_resolver,
                pair_joins=self._context.pair_joins,
                skipped_gold_examples=skipped_gold_examples,
                evidence_exclusions=evidence_exclusions,
            ),
            groups=_group_section(rows, threshold, config.min_group_size),
            coverage=_coverage_section(
                self._context,
                examples,
                coverage_examples,
                len(rows),
                not_evaluated_reasons=not_evaluated_reasons,
            ),
            synthetic_accounting=synthetic_accounting,
            ablations=ablations,
            ablation_matrix_missing=missing,
            compute_cost=compute_cost,
            provenance=provenance,
            exclusions=exclusions,
            not_evaluated_reasons=dict(sorted(not_evaluated_reasons.items())),
            precision_target=precision_target,
        )
