"""Calibration fitting on the independent calibration fit partition (REQ-033).

Amended contract: Platt scaling is fitted on the calibration fit partition
only and checked on a disjoint held-out check partition. A stratum emits a
numeric calibrated probability only when each partition has at least 20
adjudicated positives, 20 negatives, and 5 independent groups for that stratum
and the frozen quality rule (Brier and log loss no worse than a constant
base-rate predictor) passes on the check partition. Otherwise the stratum is
ordinal/uncalibrated only.
"""

from __future__ import annotations

import json
import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, sha256_hex
from .dataset import DatasetExample, Label, Split
from .errors import ArtifactError, CalibrationError, SplitLeakageError

__all__ = [
    "CALIBRATION_REPORT_SCHEMA",
    "CalibrationArtifact",
    "CalibrationOutcome",
    "CalibrationQuality",
    "CalibrationReport",
    "CalibrationScorerBinding",
    "CalibrationThreshold",
    "Calibrator",
    "MIN_GROUPS",
    "MIN_NEGATIVES",
    "MIN_POSITIVES",
    "PlattParameters",
    "ReliabilityBin",
    "SupportRecord",
    "VerifiedCalibration",
    "calibration_quality_rule_passes",
    "calibration_report_bytes",
    "fit_calibrator",
    "load_calibration_report",
    "load_verified_calibration",
    "verify_frozen_threshold",
]

_SCHEMA = "homework-model.calibration-artifact/2"
CALIBRATION_REPORT_SCHEMA = "homework-model.calibration-report/1"
_TARGET = "copying_positive"
_EPSILON = 1e-15
_Z = 1.96
MIN_POSITIVES = 20
MIN_NEGATIVES = 20
MIN_GROUPS = 5
_CALIBRATION_PARTS = ("fit", "check")


@dataclass(frozen=True, slots=True)
class PlattParameters:
    """Logistic calibration ``p = sigmoid(slope * raw_score + intercept)``."""

    slope: float
    intercept: float

    def __post_init__(self) -> None:
        if not math.isfinite(self.slope) or self.slope <= 0:
            raise CalibrationError("calibration slope must be finite and positive")
        if not math.isfinite(self.intercept):
            raise CalibrationError("calibration intercept must be finite")

    def probability(self, raw_score: float) -> float:
        logit = self.slope * raw_score + self.intercept
        if logit >= 0:
            return 1.0 / (1.0 + math.exp(-logit))
        exp_value = math.exp(logit)
        return exp_value / (1.0 + exp_value)

    def to_dict(self) -> dict[str, float]:
        return {"slope": self.slope, "intercept": self.intercept}

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> PlattParameters:
        try:
            return cls(slope=float(data["slope"]), intercept=float(data["intercept"]))
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration parameters") from exc


@dataclass(frozen=True, slots=True)
class ReliabilityBin:
    lower: float
    upper: float
    count: int
    mean_predicted: float | None
    observed_rate: float | None

    def to_dict(self) -> dict[str, Any]:
        return {
            "lower": self.lower,
            "upper": self.upper,
            "count": self.count,
            "mean_predicted": self.mean_predicted,
            "observed_rate": self.observed_rate,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> ReliabilityBin:
        if not isinstance(data, Mapping):
            raise ArtifactError("invalid calibration reliability bin", code="invalid_calibration_report")
        try:
            lower = float(data["lower"])
            upper = float(data["upper"])
            count = int(data["count"])
            mean_raw = data.get("mean_predicted")
            rate_raw = data.get("observed_rate")
            mean_predicted = float(mean_raw) if mean_raw is not None else None
            observed_rate = float(rate_raw) if rate_raw is not None else None
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration reliability bin", code="invalid_calibration_report") from exc
        if (
            not math.isfinite(lower)
            or not math.isfinite(upper)
            or lower < 0.0
            or upper > 1.0
            or lower >= upper
            or count < 0
        ):
            raise ArtifactError("invalid calibration reliability bin", code="invalid_calibration_report")
        for value in (mean_predicted, observed_rate):
            if value is not None and (not math.isfinite(value) or not 0.0 <= value <= 1.0):
                raise ArtifactError("invalid calibration reliability bin", code="invalid_calibration_report")
        if count > 0 and (mean_predicted is None or observed_rate is None):
            raise ArtifactError("invalid calibration reliability bin", code="invalid_calibration_report")
        return cls(
            lower=lower,
            upper=upper,
            count=count,
            mean_predicted=mean_predicted,
            observed_rate=observed_rate,
        )


@dataclass(frozen=True, slots=True)
class SupportRecord:
    """Fit/check support counts for one support stratum (or global)."""

    key: str
    fit_positives: int
    fit_negatives: int
    fit_groups: int
    check_positives: int
    check_negatives: int
    check_groups: int
    supported: bool
    reason: str | None

    def to_dict(self) -> dict[str, Any]:
        return {
            "key": self.key,
            "fit_positives": self.fit_positives,
            "fit_negatives": self.fit_negatives,
            "fit_groups": self.fit_groups,
            "check_positives": self.check_positives,
            "check_negatives": self.check_negatives,
            "check_groups": self.check_groups,
            "supported": self.supported,
            "reason": self.reason,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> SupportRecord:
        try:
            return cls(
                key=str(data["key"]),
                fit_positives=int(data["fit_positives"]),
                fit_negatives=int(data["fit_negatives"]),
                fit_groups=int(data["fit_groups"]),
                check_positives=int(data["check_positives"]),
                check_negatives=int(data["check_negatives"]),
                check_groups=int(data["check_groups"]),
                supported=bool(data["supported"]),
                reason=str(data["reason"]) if data.get("reason") is not None else None,
            )
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration support record") from exc


@dataclass(frozen=True, slots=True)
class CalibrationQuality:
    status: str
    n_held_out: int
    brier: float | None
    log_loss: float | None
    ece: float | None
    interval_coverage: float | None
    reliability_bins: tuple[ReliabilityBin, ...]
    base_rate_predictor_brier: float | None
    base_rate_predictor_log_loss: float | None

    def to_dict(self) -> dict[str, Any]:
        return {
            "status": self.status,
            "n_held_out": self.n_held_out,
            "brier": self.brier,
            "log_loss": self.log_loss,
            "ece": self.ece,
            "interval_coverage": self.interval_coverage,
            "reliability_bins": [item.to_dict() for item in self.reliability_bins],
            "base_rate_predictor_brier": self.base_rate_predictor_brier,
            "base_rate_predictor_log_loss": self.base_rate_predictor_log_loss,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationQuality:
        if not isinstance(data, Mapping):
            raise ArtifactError("invalid calibration quality", code="invalid_calibration_report")
        try:
            status = str(data["status"])
            n_held_out = int(data["n_held_out"])

            def optional_number(name: str) -> float | None:
                raw = data.get(name)
                if raw is None:
                    return None
                value = float(raw)
                if not math.isfinite(value):
                    raise ValueError
                return value

            bins_raw = data["reliability_bins"]
            if not isinstance(bins_raw, (list, tuple)):
                raise TypeError
            bins = tuple(ReliabilityBin.from_dict(item) for item in bins_raw)
            return cls(
                status=status,
                n_held_out=n_held_out,
                brier=optional_number("brier"),
                log_loss=optional_number("log_loss"),
                ece=optional_number("ece"),
                interval_coverage=optional_number("interval_coverage"),
                reliability_bins=bins,
                base_rate_predictor_brier=optional_number("base_rate_predictor_brier"),
                base_rate_predictor_log_loss=optional_number("base_rate_predictor_log_loss"),
            )
        except ArtifactError:
            raise
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration quality", code="invalid_calibration_report") from exc

    def __post_init__(self) -> None:
        if self.status not in ("ok", "insufficient_data") or self.n_held_out < 0:
            raise ArtifactError("invalid calibration quality", code="invalid_calibration_report")
        for value in (
            self.brier,
            self.log_loss,
            self.ece,
            self.interval_coverage,
            self.base_rate_predictor_brier,
            self.base_rate_predictor_log_loss,
        ):
            if value is not None and not math.isfinite(value):
                raise ArtifactError("invalid calibration quality", code="invalid_calibration_report")


@dataclass(frozen=True, slots=True)
class CalibrationScorerBinding:
    """Scorer identity bound to a held-out calibration report."""

    artifact_id: str
    artifact_sha256: str
    schema: str
    features: tuple[str, ...]

    def __post_init__(self) -> None:
        if not isinstance(self.artifact_id, str) or not self.artifact_id:
            raise ArtifactError("calibration scorer binding requires an artifact id", code="invalid_calibration_report")
        if not isinstance(self.schema, str) or not self.schema:
            raise ArtifactError("calibration scorer binding requires a schema", code="invalid_calibration_report")
        _validate_sha256(self.artifact_sha256)
        if not isinstance(self.features, tuple) or not self.features:
            raise ArtifactError("calibration scorer binding requires features", code="invalid_calibration_report")
        if any(not isinstance(name, str) or not name for name in self.features) or len(set(self.features)) != len(self.features):
            raise ArtifactError("calibration scorer binding features are invalid", code="invalid_calibration_report")

    def to_dict(self) -> dict[str, Any]:
        return {
            "artifact_id": self.artifact_id,
            "artifact_sha256": self.artifact_sha256.lower(),
            "schema": self.schema,
            "features": list(self.features),
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationScorerBinding:
        if not isinstance(data, Mapping):
            raise ArtifactError("calibration scorer binding must be an object", code="invalid_calibration_report")
        try:
            artifact_id = data["artifact_id"]
            schema = data["schema"]
            artifact_sha256 = data["artifact_sha256"]
            features_raw = data["features"]
            if not isinstance(artifact_id, str) or not artifact_id:
                raise ValueError
            if not isinstance(schema, str) or not schema:
                raise ValueError
            if not isinstance(artifact_sha256, str):
                raise ValueError
            if not isinstance(features_raw, (list, tuple)):
                raise TypeError
            if any(not isinstance(name, str) or not name for name in features_raw):
                raise ValueError
            return cls(
                artifact_id=artifact_id,
                artifact_sha256=_validate_sha256(artifact_sha256),
                schema=schema,
                features=tuple(features_raw),
            )
        except ArtifactError as exc:
            raise ArtifactError(exc.message, code="invalid_calibration_report") from exc
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration scorer binding", code="invalid_calibration_report") from exc


@dataclass(frozen=True, slots=True)
class CalibrationThreshold:
    """Target-precision cutoff frozen on the held-out calibration check partition."""

    status: str
    target_precision: float
    raw_score_threshold: float | None = None
    achieved_check_precision: float | None = None
    check_positive_recall: float | None = None
    check_pairs_at_or_above: int = 0
    check_positives_at_or_above: int = 0
    reason: str | None = None

    def __post_init__(self) -> None:
        if self.status not in ("available", "unavailable"):
            raise ArtifactError("invalid calibration threshold status", code="invalid_calibration_report")
        if (
            isinstance(self.target_precision, bool)
            or not isinstance(self.target_precision, (int, float))
            or not math.isfinite(float(self.target_precision))
            or not 0.0 < float(self.target_precision) <= 1.0
        ):
            raise ArtifactError("invalid calibration threshold target precision", code="invalid_calibration_report")
        if self.status == "unavailable":
            if any(
                value is not None
                for value in (
                    self.raw_score_threshold,
                    self.achieved_check_precision,
                    self.check_positive_recall,
                )
            ):
                raise ArtifactError(
                    "unavailable calibration threshold must not carry metric values",
                    code="invalid_calibration_report",
                )
            if self.check_pairs_at_or_above != 0 or self.check_positives_at_or_above != 0:
                raise ArtifactError(
                    "unavailable calibration threshold must not carry check counts",
                    code="invalid_calibration_report",
                )
            if not isinstance(self.reason, str) or not self.reason:
                raise ArtifactError(
                    "unavailable calibration threshold requires a reason",
                    code="invalid_calibration_report",
                )
            return
        raw = self.raw_score_threshold
        achieved = self.achieved_check_precision
        recall = self.check_positive_recall
        if raw is None or not math.isfinite(raw):
            raise ArtifactError("available calibration threshold requires a finite cutoff", code="invalid_calibration_report")
        if achieved is None or not math.isfinite(achieved) or not 0.0 <= achieved <= 1.0:
            raise ArtifactError("available calibration threshold requires check precision", code="invalid_calibration_report")
        if achieved + 1e-12 < float(self.target_precision):
            raise ArtifactError("calibration threshold misses target precision", code="invalid_calibration_report")
        if recall is None or not math.isfinite(recall) or not 0.0 <= recall <= 1.0:
            raise ArtifactError("available calibration threshold requires check recall", code="invalid_calibration_report")
        if (
            isinstance(self.check_pairs_at_or_above, bool)
            or isinstance(self.check_positives_at_or_above, bool)
            or self.check_pairs_at_or_above <= 0
            or self.check_positives_at_or_above < 0
            or self.check_positives_at_or_above > self.check_pairs_at_or_above
        ):
            raise ArtifactError("invalid calibration threshold check counts", code="invalid_calibration_report")
        expected_precision = self.check_positives_at_or_above / self.check_pairs_at_or_above
        if not math.isclose(achieved, expected_precision, rel_tol=0.0, abs_tol=1e-12):
            raise ArtifactError(
                "calibration threshold check precision is inconsistent with counts",
                code="invalid_calibration_report",
            )
        if self.reason is not None:
            raise ArtifactError("available calibration threshold cannot carry a reason", code="invalid_calibration_report")

    def to_dict(self) -> dict[str, Any]:
        return {
            "status": self.status,
            "raw_score_threshold": self.raw_score_threshold,
            "target_precision": float(self.target_precision),
            "achieved_check_precision": self.achieved_check_precision,
            "check_positive_recall": self.check_positive_recall,
            "check_pairs_at_or_above": self.check_pairs_at_or_above,
            "check_positives_at_or_above": self.check_positives_at_or_above,
            "reason": self.reason,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationThreshold:
        if not isinstance(data, Mapping):
            raise ArtifactError("calibration threshold must be an object", code="invalid_calibration_report")
        try:
            def optional_float(name: str) -> float | None:
                raw = data.get(name)
                if raw is None:
                    return None
                if isinstance(raw, bool) or not isinstance(raw, (int, float)):
                    raise TypeError
                return float(raw)

            def count(name: str) -> int:
                raw = data.get(name, 0)
                if isinstance(raw, bool) or not isinstance(raw, int):
                    raise TypeError
                return raw

            status = data["status"]
            target_raw = data["target_precision"]
            if not isinstance(status, str):
                raise TypeError
            if isinstance(target_raw, bool) or not isinstance(target_raw, (int, float)):
                raise TypeError
            reason_raw = data.get("reason")
            if reason_raw is not None and not isinstance(reason_raw, str):
                raise TypeError
            return cls(
                status=status,
                raw_score_threshold=optional_float("raw_score_threshold"),
                target_precision=float(target_raw),
                achieved_check_precision=optional_float("achieved_check_precision"),
                check_positive_recall=optional_float("check_positive_recall"),
                check_pairs_at_or_above=count("check_pairs_at_or_above"),
                check_positives_at_or_above=count("check_positives_at_or_above"),
                reason=reason_raw,
            )
        except ArtifactError:
            raise
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("invalid calibration threshold", code="invalid_calibration_report") from exc


@dataclass(frozen=True, slots=True)
class CalibrationReport:
    artifact_id: str
    artifact_sha256: str
    target: str
    reference_population: str
    base_rate: float
    n_fit_examples: int
    n_check_examples: int
    n_positive: int
    n_negative: int
    support: Mapping[str, SupportRecord]
    stratum_names: tuple[str, ...]
    applicability_domain: Mapping[str, tuple[float, float]]
    min_positives: int
    min_negatives: int
    min_groups: int
    quality: CalibrationQuality
    stratum_quality: Mapping[str, CalibrationQuality]
    excluded: Mapping[str, int]
    supported_strata: tuple[str, ...]
    unsupported_strata: tuple[str, ...]
    scorer: CalibrationScorerBinding | None
    threshold: CalibrationThreshold

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": CALIBRATION_REPORT_SCHEMA,
            "artifact_id": self.artifact_id,
            "artifact_sha256": self.artifact_sha256,
            "target": self.target,
            "reference_population": self.reference_population,
            "base_rate": self.base_rate,
            "n_fit_examples": self.n_fit_examples,
            "n_check_examples": self.n_check_examples,
            "n_positive": self.n_positive,
            "n_negative": self.n_negative,
            "support": {key: self.support[key].to_dict() for key in sorted(self.support)},
            "stratum_names": list(self.stratum_names),
            "applicability_domain": {
                key: [bounds[0], bounds[1]]
                for key, bounds in sorted(self.applicability_domain.items())
            },
            "min_positives": self.min_positives,
            "min_negatives": self.min_negatives,
            "min_groups": self.min_groups,
            "quality": self.quality.to_dict(),
            "stratum_quality": {
                key: self.stratum_quality[key].to_dict()
                for key in sorted(self.stratum_quality)
            },
            "excluded": {key: self.excluded[key] for key in sorted(self.excluded)},
            "supported_strata": list(self.supported_strata),
            "unsupported_strata": list(self.unsupported_strata),
            "scorer": self.scorer.to_dict() if self.scorer is not None else None,
            "threshold": self.threshold.to_dict(),
        }

    def canonical_bytes(self) -> bytes:
        return canonical_json(self.to_dict())

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationReport:
        if not isinstance(data, Mapping):
            raise ArtifactError("calibration report must be an object", code="invalid_calibration_report")
        if data.get("schema") != CALIBRATION_REPORT_SCHEMA:
            raise ArtifactError("unsupported calibration report schema", code="invalid_calibration_report")
        try:
            artifact_id = data["artifact_id"]
            if not isinstance(artifact_id, str) or not artifact_id:
                raise ValueError
            artifact_sha256 = _validate_sha256(str(data["artifact_sha256"]))
            target = data["target"]
            reference_population = data["reference_population"]
            if not isinstance(target, str) or not target or not isinstance(reference_population, str) or not reference_population:
                raise ValueError
            base_rate = float(data["base_rate"])
            if not math.isfinite(base_rate) or not 0.0 <= base_rate <= 1.0:
                raise ValueError
            n_fit_examples = int(data["n_fit_examples"])
            n_check_examples = int(data["n_check_examples"])
            n_positive = int(data["n_positive"])
            n_negative = int(data["n_negative"])
            if min(n_fit_examples, n_check_examples, n_positive, n_negative) < 0:
                raise ValueError
            support_raw = data["support"]
            if not isinstance(support_raw, Mapping):
                raise TypeError
            support: dict[str, SupportRecord] = {}
            for raw_key, raw_record in support_raw.items():
                key = str(raw_key)
                record = SupportRecord.from_dict(raw_record)
                if record.key != key:
                    raise ValueError
                support[key] = record
            if "global" not in support:
                raise ValueError
            stratum_names = tuple(str(name) for name in data["stratum_names"])
            applicability_raw = data["applicability_domain"]
            if not isinstance(applicability_raw, Mapping):
                raise TypeError
            applicability: dict[str, tuple[float, float]] = {}
            for raw_key, bounds in applicability_raw.items():
                if not isinstance(bounds, (list, tuple)) or len(bounds) != 2:
                    raise TypeError
                low = float(bounds[0])
                high = float(bounds[1])
                if not (math.isfinite(low) and math.isfinite(high) and low <= high):
                    raise ValueError
                applicability[str(raw_key)] = (low, high)
            min_positives = int(data["min_positives"])
            min_negatives = int(data["min_negatives"])
            min_groups = int(data["min_groups"])
            if min(min_positives, min_negatives, min_groups) < 0:
                raise ValueError
            quality = CalibrationQuality.from_dict(data["quality"])
            stratum_quality_raw = data["stratum_quality"]
            if not isinstance(stratum_quality_raw, Mapping):
                raise TypeError
            stratum_quality = {
                str(raw_key): CalibrationQuality.from_dict(raw_quality)
                for raw_key, raw_quality in stratum_quality_raw.items()
            }
            if any(key not in support for key in stratum_quality):
                raise ValueError
            excluded_raw = data["excluded"]
            if not isinstance(excluded_raw, Mapping):
                raise TypeError
            excluded: dict[str, int] = {}
            for raw_key, raw_value in excluded_raw.items():
                value = int(raw_value)
                if value < 0:
                    raise ValueError
                excluded[str(raw_key)] = value
            supported = tuple(str(key) for key in data["supported_strata"])
            unsupported = tuple(str(key) for key in data["unsupported_strata"])
            if len(set(supported)) != len(supported) or len(set(unsupported)) != len(unsupported):
                raise ValueError
            if set(supported) & set(unsupported):
                raise ValueError
            if set(supported) | set(unsupported) != set(support):
                raise ValueError
            for key in supported:
                if not support[key].supported:
                    raise ValueError
            for key in unsupported:
                if support[key].supported:
                    raise ValueError
            scorer_raw = data.get("scorer")
            scorer = None if scorer_raw is None else CalibrationScorerBinding.from_dict(scorer_raw)
            threshold = CalibrationThreshold.from_dict(data["threshold"])
            if threshold.status == "available" and scorer is None:
                raise ValueError
            if threshold.status == "available" and "global" not in supported:
                raise ValueError
            return cls(
                artifact_id=artifact_id,
                artifact_sha256=artifact_sha256,
                target=target,
                reference_population=reference_population,
                base_rate=base_rate,
                n_fit_examples=n_fit_examples,
                n_check_examples=n_check_examples,
                n_positive=n_positive,
                n_negative=n_negative,
                support=support,
                stratum_names=stratum_names,
                applicability_domain=applicability,
                min_positives=min_positives,
                min_negatives=min_negatives,
                min_groups=min_groups,
                quality=quality,
                stratum_quality=stratum_quality,
                excluded=excluded,
                supported_strata=supported,
                unsupported_strata=unsupported,
                scorer=scorer,
                threshold=threshold,
            )
        except ArtifactError as exc:
            raise ArtifactError(exc.message, code="invalid_calibration_report") from exc
        except (KeyError, TypeError, ValueError) as exc:
            raise ArtifactError("calibration report has invalid field values", code="invalid_calibration_report") from exc

    def quality_passed(self) -> bool:
        if not calibration_quality_rule_passes(self.quality):
            return False
        for key in self.supported_strata:
            if key == "global":
                continue
            quality = self.stratum_quality.get(key)
            if quality is None or not calibration_quality_rule_passes(quality):
                return False
        return True


def calibration_report_bytes(report: CalibrationReport) -> bytes:
    """Return the canonical JSON bytes of a held-out calibration quality report."""
    return report.canonical_bytes()


def calibration_quality_rule_passes(quality: CalibrationQuality) -> bool:
    """Default frozen check rule: no worse than base rate with valid bin counts."""
    if quality.status != "ok" or quality.n_held_out <= 0:
        return False
    required = (
        quality.brier,
        quality.log_loss,
        quality.ece,
        quality.interval_coverage,
        quality.base_rate_predictor_brier,
        quality.base_rate_predictor_log_loss,
    )
    if any(value is None or not math.isfinite(value) for value in required):
        return False
    brier = quality.brier
    log_loss = quality.log_loss
    ece = quality.ece
    coverage = quality.interval_coverage
    base_brier = quality.base_rate_predictor_brier
    base_log_loss = quality.base_rate_predictor_log_loss
    assert brier is not None and log_loss is not None
    assert ece is not None and coverage is not None
    assert base_brier is not None and base_log_loss is not None
    if ece < 0.0 or not 0.0 <= coverage <= 1.0:
        return False
    if len(quality.reliability_bins) != 10:
        return False
    if sum(item.count for item in quality.reliability_bins) != quality.n_held_out:
        return False
    for item in quality.reliability_bins:
        if item.count < 0:
            return False
        if item.count > 0 and (
            item.mean_predicted is None
            or item.observed_rate is None
            or not math.isfinite(item.mean_predicted)
            or not math.isfinite(item.observed_rate)
            or not 0.0 <= item.mean_predicted <= 1.0
            or not 0.0 <= item.observed_rate <= 1.0
        ):
            return False
    return (
        brier <= base_brier + 1e-12
        and log_loss <= base_log_loss + 1e-12
    )

def _read_report_document(
    path: str | Path,
    *,
    expected_sha256: str,
    hash_code: str,
) -> tuple[CalibrationReport, str]:
    report_path = Path(path)
    try:
        raw = report_path.read_bytes()
    except OSError as exc:
        raise ArtifactError(
            "calibration quality report is not readable", code="missing_calibration_report"
        ) from exc
    digest = sha256_hex(raw)
    if _validate_sha256(expected_sha256) != digest:
        raise ArtifactError(
            "calibration quality report hash does not match trusted value", code=hash_code
        )
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError(
            "calibration quality report is not valid JSON", code="invalid_calibration_report"
        ) from exc
    return CalibrationReport.from_dict(data), digest


def load_calibration_report(
    path: str | Path,
    *,
    expected_sha256: str,
    artifact_sha256: str,
    artifact_id: str | None = None,
    artifact: CalibrationArtifact | None = None,
) -> CalibrationReport:
    """Load a hash-verified quality report bound to a loaded calibration artifact.

    Accepts either a loaded ``CalibrationArtifact`` (full support/provenance
    verification) or an artifact id/sha binding pair.
    """
    if artifact is None and artifact_id is None:
        raise ArtifactError(
            "calibration quality report requires an artifact binding",
            code="calibration_report_mismatch",
        )
    report, _ = _read_report_document(
        path, expected_sha256=expected_sha256, hash_code="artifact_hash_mismatch"
    )
    bound_sha = _validate_sha256(artifact_sha256)
    if artifact is not None:
        if artifact_id is not None and report.artifact_id != artifact_id:
            raise ArtifactError(
                "calibration quality report is bound to a different artifact",
                code="calibration_report_artifact_mismatch",
            )
        _verify_report_binding(report, artifact, bound_sha)
    elif report.artifact_id != artifact_id or report.artifact_sha256 != bound_sha:
        raise ArtifactError(
            "calibration quality report is bound to a different artifact",
            code="calibration_report_mismatch",
        )
    return report


@dataclass(frozen=True, slots=True)
class CalibrationOutcome:
    status: str  # calibrated | uncalibrated | fully_explained
    raw_score: float
    target: str
    probability: float | None
    interval: tuple[float, float] | None
    applicability: str  # in_domain | out_of_domain | fully_explained
    support: int
    stratum_key: str | None
    caveat: str | None


@dataclass(frozen=True, slots=True)
class CalibrationArtifact:
    artifact_id: str
    version: str
    target: str
    reference_population: str
    base_rate: float
    global_params: PlattParameters | None
    strata_params: tuple[tuple[str, PlattParameters], ...]
    support_records: tuple[SupportRecord, ...]
    stratum_names: tuple[str, ...]
    applicability: tuple[tuple[str, float, float], ...]
    min_positives: int
    min_negatives: int
    min_groups: int
    uncertainty_z: float = _Z
    schema: str = _SCHEMA

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "artifact_id": self.artifact_id,
            "version": self.version,
            "target": self.target,
            "reference_population": self.reference_population,
            "base_rate": self.base_rate,
            "global_params": self.global_params.to_dict() if self.global_params is not None else None,
            "strata_params": {key: params.to_dict() for key, params in self.strata_params},
            "support_records": [record.to_dict() for record in self.support_records],
            "stratum_names": list(self.stratum_names),
            "applicability": {key: [low, high] for key, low, high in self.applicability},
            "min_positives": self.min_positives,
            "min_negatives": self.min_negatives,
            "min_groups": self.min_groups,
            "uncertainty_z": self.uncertainty_z,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationArtifact:
        if not isinstance(data, Mapping):
            raise ArtifactError("calibration artifact must be an object")
        if data.get("schema") != _SCHEMA:
            raise ArtifactError("unsupported calibration artifact schema")
        try:
            global_raw = data.get("global_params")
            return cls(
                artifact_id=str(data["artifact_id"]),
                version=str(data["version"]),
                target=str(data["target"]),
                reference_population=str(data["reference_population"]),
                base_rate=float(data["base_rate"]),
                global_params=PlattParameters.from_dict(global_raw) if global_raw is not None else None,
                strata_params=tuple(
                    (str(key), PlattParameters.from_dict(value))
                    for key, value in sorted(data.get("strata_params", {}).items())
                ),
                support_records=tuple(
                    SupportRecord.from_dict(item) for item in data.get("support_records", [])
                ),
                stratum_names=tuple(str(name) for name in data.get("stratum_names", [])),
                applicability=tuple(
                    (str(key), float(bounds[0]), float(bounds[1]))
                    for key, bounds in sorted(data.get("applicability", {}).items())
                ),
                min_positives=int(data.get("min_positives", MIN_POSITIVES)),
                min_negatives=int(data.get("min_negatives", MIN_NEGATIVES)),
                min_groups=int(data.get("min_groups", MIN_GROUPS)),
                uncertainty_z=float(data.get("uncertainty_z", _Z)),
            )
        except (KeyError, TypeError, ValueError, IndexError) as exc:
            raise ArtifactError("calibration artifact has invalid field values") from exc


def _validate_sha256(value: str) -> str:
    if not isinstance(value, str) or len(value) != 64:
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    lowered = value.lower()
    if any(ch not in "0123456789abcdef" for ch in lowered):
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    return lowered


def _logit(probability: float) -> float:
    clamped = min(max(probability, 1e-6), 1.0 - 1e-6)
    return math.log(clamped / (1.0 - clamped))


def _fit_platt(rows: Sequence[tuple[float, float]]) -> PlattParameters:
    """Deterministic standardised logistic fit on (raw_score, target) rows."""
    if not rows:
        raise CalibrationError("cannot fit calibration without examples", code="empty_calibration_set")
    count = len(rows)
    positives = sum(int(target) for _, target in rows)
    if positives == 0 or positives == count:
        raise CalibrationError("calibration requires both classes", code="single_class_calibration_set")
    scores = [score for score, _ in rows]
    mean = math.fsum(scores) / count
    variance = math.fsum((score - mean) ** 2 for score in scores) / count
    std = math.sqrt(variance)
    if std == 0.0:
        base = (positives + 1.0) / (count + 2.0)
        return PlattParameters(slope=1e-6, intercept=_logit(base))
    base_rate = (positives + 1.0) / (count + 2.0)
    a = 1.0
    b = _logit(base_rate)
    learning_rate = 0.5
    l2 = 0.001
    for _ in range(800):
        grad_a = 0.0
        grad_b = 0.0
        for score, target in rows:
            z = (score - mean) / std
            logit = a * z + b
            if logit >= 0:
                probability = 1.0 / (1.0 + math.exp(-logit))
            else:
                exp_value = math.exp(logit)
                probability = exp_value / (1.0 + exp_value)
            difference = probability - target
            grad_a += difference * z
            grad_b += difference
        a -= learning_rate * (grad_a / count + l2 * a)
        b -= learning_rate * (grad_b / count)
        if a < 1e-6:
            a = 1e-6
    slope = a / std
    intercept = b - a * mean / std
    if slope <= 0 or not math.isfinite(slope) or not math.isfinite(intercept):
        base = (positives + 1.0) / (count + 2.0)
        return PlattParameters(slope=1e-6, intercept=_logit(base))
    return PlattParameters(slope=slope, intercept=intercept)


def _empty_quality(status: str) -> CalibrationQuality:
    bins = tuple(
        ReliabilityBin(lower=index / 10, upper=(index + 1) / 10, count=0, mean_predicted=None, observed_rate=None)
        for index in range(10)
    )
    return CalibrationQuality(
        status=status,
        n_held_out=0,
        brier=None,
        log_loss=None,
        ece=None,
        interval_coverage=None,
        reliability_bins=bins,
        base_rate_predictor_brier=None,
        base_rate_predictor_log_loss=None,
    )


def _quality_metrics(
    rows: Sequence[tuple[float, float]],
    params: PlattParameters,
    base_rate: float,
    support: int,
) -> CalibrationQuality:
    if not rows:
        return _empty_quality("insufficient_data")
    targets = {int(target) for _, target in rows}
    if len(targets) < 2:
        return _empty_quality("insufficient_data")
    count = len(rows)
    predictions: list[tuple[float, float, float, float]] = []
    for score, target in rows:
        probability = params.probability(score)
        standard_error = math.sqrt(max(probability * (1.0 - probability), 0.0) / max(support, 1))
        low = min(max(probability - _Z * standard_error, 0.0), 1.0)
        high = min(max(probability + _Z * standard_error, 0.0), 1.0)
        predictions.append((probability, target, low, high))
    brier = math.fsum((probability - target) ** 2 for probability, target, _, _ in predictions) / count
    losses = []
    for probability, target, _, _ in predictions:
        clipped = min(max(probability, _EPSILON), 1.0 - _EPSILON)
        losses.append(-(target * math.log(clipped) + (1.0 - target) * math.log(1.0 - clipped)))
    log_loss = math.fsum(losses) / count
    bins: list[ReliabilityBin] = []
    ece = 0.0
    for index in range(10):
        lower = index / 10
        upper = (index + 1) / 10
        members = [
            (probability, target)
            for probability, target, _, _ in predictions
            if lower <= probability < upper or (index == 9 and probability == 1.0)
        ]
        if not members:
            bins.append(ReliabilityBin(lower=lower, upper=upper, count=0, mean_predicted=None, observed_rate=None))
            continue
        mean_predicted = math.fsum(probability for probability, _ in members) / len(members)
        observed_rate = math.fsum(target for _, target in members) / len(members)
        ece += (len(members) / count) * abs(mean_predicted - observed_rate)
        bins.append(
            ReliabilityBin(
                lower=lower,
                upper=upper,
                count=len(members),
                mean_predicted=mean_predicted,
                observed_rate=observed_rate,
            )
        )
    coverage = math.fsum(
        1.0 if low <= target <= high else 0.0 for _, target, low, high in predictions
    ) / count
    base_brier = math.fsum((base_rate - target) ** 2 for _, target in rows) / count
    clipped_base = min(max(base_rate, _EPSILON), 1.0 - _EPSILON)
    base_log_loss = -(
        math.fsum(
            target * math.log(clipped_base) + (1.0 - target) * math.log(1.0 - clipped_base)
            for _, target in rows
        )
        / count
    )
    return CalibrationQuality(
        status="ok",
        n_held_out=count,
        brier=brier,
        log_loss=log_loss,
        ece=ece,
        interval_coverage=coverage,
        reliability_bins=tuple(bins),
        base_rate_predictor_brier=base_brier,
        base_rate_predictor_log_loss=base_log_loss,
    )


def _groups(rows: Sequence[DatasetExample]) -> int:
    return len({example.source_group_id for example in rows})


class Calibrator:
    """Frozen probability calibrator with explicit applicability domain."""

    def __init__(
        self,
        artifact: CalibrationArtifact,
        artifact_sha256: str,
        *,
        report: CalibrationReport | None = None,
        report_sha256: str | None = None,
        quality_verified: bool = False,
    ) -> None:
        self._artifact = artifact
        self._sha256 = _validate_sha256(artifact_sha256)
        self._report = report
        if report is not None and (
            report.artifact_id != artifact.artifact_id
            or report.artifact_sha256 != self._sha256
        ):
            raise ArtifactError(
                "calibration quality report is bound to a different artifact",
                code="calibration_report_mismatch",
            )
        if report is not None and report_sha256 is None:
            report_sha256 = sha256_hex(canonical_json(report.to_dict()))
        if report_sha256 is not None and report is None:
            raise ArtifactError(
                "calibration report digest requires a report", code="invalid_calibration_report"
            )
        self._report_sha256 = _validate_sha256(report_sha256) if report_sha256 is not None else None
        self._quality_verified = bool(quality_verified) and report is not None
        self._strata_params = dict(artifact.strata_params)
        self._support = {record.key: record for record in artifact.support_records}
        self._applicability = {key: (low, high) for key, low, high in artifact.applicability}

    @property
    def artifact(self) -> CalibrationArtifact:
        return self._artifact

    @property
    def artifact_id(self) -> str:
        return self._artifact.artifact_id

    @property
    def artifact_sha256(self) -> str:
        return self._sha256

    @property
    def report(self) -> CalibrationReport | None:
        return self._report

    @property
    def report_sha256(self) -> str | None:
        return self._report_sha256

    @property
    def quality_verified(self) -> bool:
        return self._quality_verified

    @property
    def quality_status(self) -> str:
        if self._report is None or not self._quality_verified or self._report.scorer is None:
            return "unavailable"
        if not self._report.quality_passed():
            return "unavailable"
        global_record = self._report.support.get("global")
        if (
            global_record is None
            or not global_record.supported
            or "global" not in self._report.supported_strata
        ):
            return "unavailable"
        return "verified"

    def with_report(self, report: CalibrationReport) -> Calibrator:
        """Attach a separately hash-verified quality report bound to this artifact."""
        if report.artifact_id != self.artifact_id or report.artifact_sha256 != self.artifact_sha256:
            raise ArtifactError(
                "calibration quality report is bound to a different artifact",
                code="calibration_report_mismatch",
            )
        _verify_report_binding(report, self._artifact, self._sha256)
        return Calibrator(
            self._artifact,
            self._sha256,
            report=report,
            report_sha256=sha256_hex(canonical_json(report.to_dict())),
            quality_verified=True,
        )

    @classmethod
    def from_artifact(
        cls, artifact: CalibrationArtifact, *, report: CalibrationReport | None = None
    ) -> Calibrator:
        digest = sha256_hex(canonical_json(artifact.to_dict()))
        return cls(
            artifact,
            digest,
            report=report,
            quality_verified=report is not None and report.scorer is not None,
        )

    @classmethod
    def load(cls, path: str | Path, *, expected_sha256: str | None = None) -> Calibrator:
        artifact_path = Path(path)
        try:
            raw = artifact_path.read_bytes()
        except OSError as exc:
            raise ArtifactError("calibration artifact file is not readable", code="missing_artifact") from exc
        digest = sha256_hex(raw)
        if expected_sha256 is not None and _validate_sha256(expected_sha256) != digest:
            raise ArtifactError("calibration artifact hash does not match manifest", code="artifact_hash_mismatch")
        try:
            data = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ArtifactError("calibration artifact is not valid JSON") from exc
        return cls(CalibrationArtifact.from_dict(data), digest)

    def _uncalibrated(self, score: float, caveat: str, support: int = 0) -> CalibrationOutcome:
        return CalibrationOutcome(
            status="uncalibrated",
            raw_score=score,
            target=self._artifact.target,
            probability=None,
            interval=None,
            applicability="out_of_domain",
            support=support,
            stratum_key=None,
            caveat=caveat,
        )

    def calibrate(
        self,
        raw_score: float,
        *,
        stratum: Mapping[str, str] | None = None,
        fully_explained: bool = False,
    ) -> CalibrationOutcome:
        if isinstance(raw_score, bool) or not isinstance(raw_score, (int, float)) or not math.isfinite(float(raw_score)):
            raise CalibrationError("raw score must be a finite number", code="invalid_raw_score")
        score = float(raw_score)
        artifact = self._artifact
        if fully_explained:
            return CalibrationOutcome(
                status="fully_explained",
                raw_score=score,
                target=artifact.target,
                probability=None,
                interval=None,
                applicability="fully_explained",
                support=self._support.get("global", SupportRecord("global", 0, 0, 0, 0, 0, 0, False, None)).fit_positives
                + self._support.get("global", SupportRecord("global", 0, 0, 0, 0, 0, 0, False, None)).fit_negatives,
                stratum_key=None,
                caveat="fully explained pair receives no copying-positive calibration band",
            )
        if not stratum:
            key = "global"
            record = self._support.get(key)
            if record is None or not record.supported or artifact.global_params is None:
                reason = record.reason if record is not None and record.reason else "calibration_support_threshold_not_met"
                return self._uncalibrated(score, reason)
            params = artifact.global_params
            support = record.fit_positives + record.fit_negatives
        else:
            keys = []
            for name in sorted(stratum):
                value = stratum[name]
                if not isinstance(name, str) or not isinstance(value, str):
                    raise CalibrationError("stratum names and values must be strings", code="invalid_stratum")
                keys.append(f"{name}={value}")
            if not keys:
                return self._uncalibrated(score, "unsupported_stratum")
            for key in keys:
                record = self._support.get(key)
                if record is None:
                    return self._uncalibrated(score, "unsupported_stratum:" + key)
                if not record.supported:
                    return self._uncalibrated(score, record.reason or "calibration_support_threshold_not_met")
            chosen_key = next(key for key in sorted(keys) if key in self._strata_params)
            params = self._strata_params[chosen_key]
            support = self._support[chosen_key].fit_positives + self._support[chosen_key].fit_negatives
            key = chosen_key
        report = self._report
        if report is None or not self._quality_verified or report.scorer is None:
            return self._uncalibrated(score, "calibration_quality_unavailable", support)
        quality = report.quality if key == "global" else report.stratum_quality.get(key)
        if quality is None or not calibration_quality_rule_passes(quality):
            return self._uncalibrated(score, "calibration_quality_rule_failed", support)
        if key not in self._applicability:
            return self._uncalibrated(score, "missing_applicability_domain", support)
        low, high = self._applicability[key]
        if score < low or score > high:
            return self._uncalibrated(score, "raw_score_outside_calibration_range", support)
        probability = params.probability(score)
        standard_error = math.sqrt(max(probability * (1.0 - probability), 0.0) / max(support, 1))
        lower = min(max(probability - artifact.uncertainty_z * standard_error, 0.0), 1.0)
        upper = min(max(probability + artifact.uncertainty_z * standard_error, 0.0), 1.0)
        return CalibrationOutcome(
            status="calibrated",
            raw_score=score,
            target=artifact.target,
            probability=probability,
            interval=(lower, upper),
            applicability="in_domain",
            support=support,
            stratum_key=key if key != "global" else None,
            caveat=None,
        )


def _unavailable_threshold(target_precision: float, reason: str) -> CalibrationThreshold:
    return CalibrationThreshold(
        status="unavailable", target_precision=target_precision, reason=reason
    )


def _fit_check_threshold(
    check_rows: Sequence[tuple[DatasetExample, float, float, str]],
    target_precision: float,
    *,
    scorer_bound: bool,
    quality_available: bool,
) -> CalibrationThreshold:
    if not scorer_bound:
        return _unavailable_threshold(target_precision, "missing_scorer_identity")
    if not quality_available:
        return _unavailable_threshold(target_precision, "calibration_quality_unavailable")
    positives = sum(int(row[2]) for row in check_rows)
    if not check_rows or positives == 0:
        return _unavailable_threshold(target_precision, "insufficient_check_support")
    ordered = sorted(
        ((float(row[1]), int(row[2])) for row in check_rows),
        key=lambda item: -item[0],
    )
    pairs = 0
    found_positives = 0
    best: tuple[float, float, float, int, int] | None = None
    index = 0
    while index < len(ordered):
        score = ordered[index][0]
        while index < len(ordered) and ordered[index][0] == score:
            pairs += 1
            found_positives += ordered[index][1]
            index += 1
        precision = found_positives / pairs
        if precision + 1e-12 >= target_precision:
            best = (
                score,
                precision,
                found_positives / positives,
                pairs,
                found_positives,
            )
    if best is None:
        return _unavailable_threshold(
            target_precision, "target_precision_unavailable_on_calibration"
        )
    threshold, achieved, recall, pairs, found_positives = best
    return CalibrationThreshold(
        status="available",
        target_precision=target_precision,
        raw_score_threshold=threshold,
        achieved_check_precision=achieved,
        check_positive_recall=recall,
        check_pairs_at_or_above=pairs,
        check_positives_at_or_above=found_positives,
        reason=None,
    )


def fit_calibrator(
    examples: Sequence[DatasetExample],
    scores: Mapping[str, float],
    *,
    strata: Mapping[str, Mapping[str, str]] | None = None,
    calibration_parts: Mapping[str, str] | None = None,
    synthetic: Mapping[str, bool] | None = None,
    component_ids: Mapping[str, str] | None = None,
    not_evaluated: Mapping[str, bool] | None = None,
    min_positives: int = MIN_POSITIVES,
    min_negatives: int = MIN_NEGATIVES,
    min_groups: int = MIN_GROUPS,
    artifact_id: str = "homework-model-platt-calibrator@1.1.0",
    version: str = "1.1.0",
    scorer_artifact_id: str | None = None,
    scorer_artifact_sha256: str | None = None,
    scorer_schema: str | None = None,
    scorer_features: Sequence[str] | None = None,
    target_precision: float = 0.90,
) -> tuple[Calibrator, CalibrationReport]:
    """Fit Platt calibration on the calibration ``fit`` partition only.

    The ``check`` partition is held out and used only for support counts,
    held-out quality metrics, the frozen quality rule, and the optional
    target-precision cutoff. Fit and check components must be disjoint.
    """
    if not isinstance(examples, Sequence) or isinstance(examples, (str, bytes)) or not examples:
        raise CalibrationError("calibration examples are required", code="empty_calibration_set")
    if (
        isinstance(target_precision, bool)
        or not isinstance(target_precision, (int, float))
        or not math.isfinite(float(target_precision))
        or not 0.0 < float(target_precision) <= 1.0
    ):
        raise CalibrationError("target precision must be in (0, 1]", code="invalid_target_precision")
    target_precision = float(target_precision)
    scorer_values = (scorer_artifact_id, scorer_artifact_sha256, scorer_schema, scorer_features)
    scorer_binding: CalibrationScorerBinding | None = None
    if any(value is not None for value in scorer_values):
        if any(value is None for value in scorer_values) or isinstance(scorer_features, (str, bytes)):
            raise CalibrationError(
                "scorer identity requires id, sha256, schema and features",
                code="invalid_scorer_identity",
            )
        try:
            scorer_binding = CalibrationScorerBinding(
                artifact_id=str(scorer_artifact_id),
                artifact_sha256=_validate_sha256(str(scorer_artifact_sha256)),
                schema=str(scorer_schema),
                features=tuple(str(name) for name in scorer_features),  # type: ignore[arg-type]
            )
        except ArtifactError as exc:
            raise CalibrationError("scorer identity is invalid", code="invalid_scorer_identity") from exc
    strata_map = strata or {}
    synthetic_map = synthetic or {}
    parts_map = calibration_parts or {}
    component_map = component_ids or {}
    not_evaluated_map = not_evaluated or {}
    seen_ids: set[str] = set()
    rows: list[tuple[DatasetExample, float, float, str]] = []
    excluded = {"uncertain": 0, "synthetic": 0, "not_evaluated": 0}
    for example in examples:
        if not isinstance(example, DatasetExample):
            raise CalibrationError("examples must be DatasetExample records", code="invalid_example")
        if example.split != Split.CALIBRATION:
            raise SplitLeakageError(
                "calibration accepts calibration-split examples only",
                code="calibration_requires_calibration_split",
            )
        if example.example_id in seen_ids:
            raise CalibrationError("duplicate example_id in calibration set", code="duplicate_example_id")
        seen_ids.add(example.example_id)
        # Excluded rows never enter fitting or metric denominators and may have
        # no raw score (``not_evaluated`` in particular is defined by its
        # missing required signal). Count them before inspecting scores.
        if example.label == Label.UNCERTAIN:
            excluded["uncertain"] += 1
            continue
        if synthetic_map.get(example.example_id, False):
            excluded["synthetic"] += 1
            continue
        if not_evaluated_map.get(example.example_id, False):
            excluded["not_evaluated"] += 1
            continue
        if example.example_id not in scores:
            raise CalibrationError("calibration score missing for an example", code="missing_calibration_score")
        raw = scores[example.example_id]
        if isinstance(raw, bool) or not isinstance(raw, (int, float)) or not math.isfinite(float(raw)):
            raise CalibrationError("calibration scores must be finite numbers", code="invalid_calibration_score")
        component_id = component_map.get(example.example_id)
        if not isinstance(component_id, str) or not component_id:
            raise CalibrationError(
                "companion component_id is required for calibration", code="missing_component_id"
            )
        part = parts_map.get(example.example_id)
        if part is None:
            raise CalibrationError(
                "calibration_part is required for calibration rows", code="missing_calibration_partition"
            )
        if part not in _CALIBRATION_PARTS:
            raise CalibrationError(
                "calibration_part must be fit or check", code="invalid_calibration_partition"
            )
        rows.append((example, float(raw), 1.0 if example.label == Label.COPYING_POSITIVE else 0.0, part))

    if not rows:
        raise CalibrationError("no usable calibration examples", code="empty_calibration_set")
    fit_rows = [row for row in rows if row[3] == "fit"]
    check_rows = [row for row in rows if row[3] == "check"]
    if not fit_rows or not check_rows:
        raise CalibrationError(
            "calibration requires both fit and check partitions", code="missing_calibration_partition"
        )
    fit_components = {
        component_map[row[0].example_id] for row in fit_rows
    }
    check_components = {
        component_map[row[0].example_id] for row in check_rows
    }
    if fit_components & check_components:
        raise SplitLeakageError(
            "calibration fit and check components must be disjoint",
            code="calibration_partition_crossing",
        )
    for example, _, _, _ in rows:
        if strata and example.example_id not in strata_map:
            raise CalibrationError("strata assignments are missing for calibration", code="missing_strata_assignment")
        if example.example_id in strata_map:
            for name, value in strata_map[example.example_id].items():
                if not isinstance(name, str) or not isinstance(value, str):
                    raise CalibrationError("stratum names and values must be strings", code="invalid_stratum")

    fit_targets = [int(target) for _, _, target, _ in fit_rows]
    positives_fit = sum(fit_targets)
    if positives_fit == 0 or positives_fit == len(fit_rows):
        raise CalibrationError("calibration fit partition requires both classes", code="single_class_calibration_set")

    global_base_rate = positives_fit / len(fit_rows)

    # Collect support keys: global plus every name=value cell in the strata.
    stratum_names: set[str] = set()
    cell_rows: dict[str, list[tuple[DatasetExample, float, float, str]]] = {}
    for row in rows:
        example = row[0]
        for name in sorted(strata_map.get(example.example_id, {})):
            value = strata_map[example.example_id][name]
            stratum_names.add(name)
            cell_rows.setdefault(f"{name}={value}", []).append(row)

    def _fit_group(group_rows: Sequence[tuple[DatasetExample, float, float, str]]):
        group_fit = [row for row in group_rows if row[3] == "fit"]
        group_check = [row for row in group_rows if row[3] == "check"]
        fit_pos = sum(1 for row in group_fit if row[2] == 1.0)
        fit_neg = len(group_fit) - fit_pos
        check_pos = sum(1 for row in group_check if row[2] == 1.0)
        check_neg = len(group_check) - check_pos
        fit_groups = len({component_map[row[0].example_id] for row in group_fit})
        check_groups = len({component_map[row[0].example_id] for row in group_check})
        record = SupportRecord(
            key="",
            fit_positives=fit_pos,
            fit_negatives=fit_neg,
            fit_groups=fit_groups,
            check_positives=check_pos,
            check_negatives=check_neg,
            check_groups=check_groups,
            supported=False,
            reason=None,
        )
        if fit_pos < min_positives or fit_neg < min_negatives or fit_groups < min_groups:
            return record, None, None, "insufficient_fit_support"
        if check_pos < min_positives or check_neg < min_negatives or check_groups < min_groups:
            return record, None, None, "insufficient_check_support"
        try:
            params = _fit_platt([(row[1], row[2]) for row in group_fit])
        except CalibrationError:
            return record, None, None, "single_class_calibration_set"
        group_base_rate = fit_pos / len(group_fit)
        quality = _quality_metrics(
            [(row[1], row[2]) for row in group_check], params, group_base_rate, len(group_fit)
        )
        if quality.status != "ok":
            return record, params, quality, "quality_unavailable"
        assert quality.brier is not None and quality.log_loss is not None
        assert quality.base_rate_predictor_brier is not None and quality.base_rate_predictor_log_loss is not None
        if quality.brier > quality.base_rate_predictor_brier + 1e-12 or quality.log_loss > quality.base_rate_predictor_log_loss + 1e-12:
            return record, params, quality, "quality_worse_than_base_rate"
        return record, params, quality, None

    support_records: list[SupportRecord] = []
    strata_params: list[tuple[str, PlattParameters]] = []
    applicability: list[tuple[str, float, float]] = []
    stratum_quality: dict[str, CalibrationQuality] = {}

    for key, group_rows in [("global", rows)] + sorted(cell_rows.items()):
        record, params, quality, reason = _fit_group(group_rows)
        record = SupportRecord(
            key=key,
            fit_positives=record.fit_positives,
            fit_negatives=record.fit_negatives,
            fit_groups=record.fit_groups,
            check_positives=record.check_positives,
            check_negatives=record.check_negatives,
            check_groups=record.check_groups,
            supported=reason is None,
            reason=reason,
        )
        support_records.append(record)
        if quality is not None:
            stratum_quality[key] = quality
        if reason is None and params is not None:
            applicability.append(
                (key, min(row[1] for row in group_rows if row[3] == "fit"), max(row[1] for row in group_rows if row[3] == "fit"))
            )
            if key == "global":
                pass
            else:
                strata_params.append((key, params))

    global_record = next(record for record in support_records if record.key == "global")
    global_params = None
    global_quality: CalibrationQuality
    if global_record.supported:
        global_quality = stratum_quality.get(
            "global", _empty_quality("insufficient_data")
        )
        # Re-fit global params deterministically from fit rows.
        global_params = _fit_platt([(row[1], row[2]) for row in fit_rows])
        if not applicability:
            applicability.append(
                ("global", min(row[1] for row in fit_rows), max(row[1] for row in fit_rows))
            )
        else:
            # ensure global range exists if supported; _fit_group would have added it only when key=="global"
            if not any(item[0] == "global" for item in applicability):
                applicability.append(
                    ("global", min(row[1] for row in fit_rows), max(row[1] for row in fit_rows))
                )
    else:
        global_quality = stratum_quality.get("global", _empty_quality("insufficient_data"))

    artifact = CalibrationArtifact(
        artifact_id=artifact_id,
        version=version,
        target=_TARGET,
        reference_population="authorized calibration fit partition; see support records and applicability domain",
        base_rate=global_base_rate,
        global_params=global_params,
        strata_params=tuple(sorted(strata_params)),
        support_records=tuple(support_records),
        stratum_names=tuple(sorted(stratum_names)),
        applicability=tuple(sorted(applicability)),
        min_positives=min_positives,
        min_negatives=min_negatives,
        min_groups=min_groups,
    )
    digest = sha256_hex(canonical_json(artifact.to_dict()))
    supported = tuple(record.key for record in support_records if record.supported)
    unsupported = tuple(record.key for record in support_records if not record.supported)
    threshold = _fit_check_threshold(
        check_rows,
        target_precision,
        scorer_bound=scorer_binding is not None,
        quality_available=global_record.supported
        and calibration_quality_rule_passes(global_quality),
    )
    report = CalibrationReport(
        artifact_id=artifact.artifact_id,
        artifact_sha256=digest,
        target=artifact.target,
        reference_population=artifact.reference_population,
        base_rate=global_base_rate,
        n_fit_examples=len(fit_rows),
        n_check_examples=len(check_rows),
        n_positive=positives_fit,
        n_negative=len(fit_rows) - positives_fit,
        support={record.key: record for record in support_records},
        stratum_names=artifact.stratum_names,
        applicability_domain={key: (low, high) for key, low, high in applicability},
        min_positives=min_positives,
        min_negatives=min_negatives,
        min_groups=min_groups,
        quality=global_quality,
        stratum_quality=stratum_quality,
        excluded=excluded,
        supported_strata=supported,
        unsupported_strata=unsupported,
        scorer=scorer_binding,
        threshold=threshold,
    )
    calibrator = Calibrator(
        artifact,
        digest,
        report=report,
        report_sha256=sha256_hex(canonical_json(report.to_dict())),
        quality_verified=scorer_binding is not None,
    )
    return calibrator, report


@dataclass(frozen=True, slots=True)
class VerifiedCalibration:
    """File-derived calibration identity with optional verified quality and threshold."""

    calibrator: Calibrator
    artifact_id: str
    artifact_sha256: str
    report: CalibrationReport | None
    report_sha256: str | None
    quality_status: str
    scorer_status: str
    scorer_artifact_id: str | None
    scorer_artifact_sha256: str | None
    scorer_schema: str | None
    scorer_features: tuple[str, ...]
    frozen_threshold: Any | None
    threshold_status: str
    provenance: Mapping[str, str]


def _verify_report_binding(
    report: CalibrationReport,
    artifact: CalibrationArtifact,
    artifact_sha256: str,
) -> None:
    bound_sha = _validate_sha256(artifact_sha256)
    if report.artifact_id != artifact.artifact_id or report.artifact_sha256 != bound_sha:
        raise ArtifactError(
            "calibration report does not match the loaded calibration artifact",
            code="calibration_report_artifact_mismatch",
        )
    artifact_records = {record.key: record for record in artifact.support_records}
    if set(report.support) != set(artifact_records):
        raise ArtifactError(
            "calibration report support does not match artifact support records",
            code="calibration_report_provenance_mismatch",
        )
    for key, record in artifact_records.items():
        report_record = report.support[key]
        if (
            report_record.fit_positives != record.fit_positives
            or report_record.fit_negatives != record.fit_negatives
            or report_record.fit_groups != record.fit_groups
            or report_record.check_positives != record.check_positives
            or report_record.check_negatives != record.check_negatives
            or report_record.check_groups != record.check_groups
            or report_record.supported != record.supported
            or report_record.reason != record.reason
        ):
            raise ArtifactError(
                "calibration report support does not match artifact support records",
                code="calibration_report_provenance_mismatch",
            )
    artifact_applicability = {key: (low, high) for key, low, high in artifact.applicability}
    if set(report.applicability_domain) != set(artifact_applicability):
        raise ArtifactError(
            "calibration report applicability does not match artifact applicability",
            code="calibration_report_provenance_mismatch",
        )
    for key, (low, high) in artifact_applicability.items():
        report_low, report_high = report.applicability_domain[key]
        if not (
            math.isclose(low, report_low, rel_tol=0.0, abs_tol=1e-12)
            and math.isclose(high, report_high, rel_tol=0.0, abs_tol=1e-12)
        ):
            raise ArtifactError(
                "calibration report applicability does not match artifact applicability",
                code="calibration_report_provenance_mismatch",
            )
    if (
        report.target != artifact.target
        or report.reference_population != artifact.reference_population
        or report.stratum_names != artifact.stratum_names
        or report.min_positives != artifact.min_positives
        or report.min_negatives != artifact.min_negatives
        or report.min_groups != artifact.min_groups
        or not math.isclose(report.base_rate, artifact.base_rate, rel_tol=0.0, abs_tol=1e-12)
    ):
        raise ArtifactError(
            "calibration report provenance does not match artifact",
            code="calibration_report_provenance_mismatch",
        )
    expected_supported = {record.key for record in artifact.support_records if record.supported}
    if (
        set(report.supported_strata) != expected_supported
        or set(report.unsupported_strata) != set(artifact_records) - expected_supported
    ):
        raise ArtifactError(
            "calibration report strata do not match artifact support",
            code="calibration_report_provenance_mismatch",
        )


def _threshold_float(value: float) -> str:
    return format(float(value), ".17g")


def _threshold_provenance(
    report: CalibrationReport,
    report_sha256: str,
    artifact_id: str,
    artifact_sha256: str,
) -> dict[str, str]:
    scorer = report.scorer
    threshold = report.threshold
    assert scorer is not None
    assert threshold.raw_score_threshold is not None
    assert threshold.achieved_check_precision is not None
    assert threshold.check_positive_recall is not None
    return {
        "calibration_artifact_id": artifact_id,
        "calibration_artifact_sha256": artifact_sha256,
        "quality_report_sha256": report_sha256,
        "calibration_part": "check",
        "scorer_artifact_id": scorer.artifact_id,
        "scorer_artifact_sha256": scorer.artifact_sha256,
        "scorer_schema": scorer.schema,
        "scorer_features": ",".join(scorer.features),
        "target_precision": _threshold_float(threshold.target_precision),
        "raw_score_threshold": _threshold_float(threshold.raw_score_threshold),
        "achieved_check_precision": _threshold_float(threshold.achieved_check_precision),
        "check_positive_recall": _threshold_float(threshold.check_positive_recall),
        "check_pairs_at_or_above": str(threshold.check_pairs_at_or_above),
        "check_positives_at_or_above": str(threshold.check_positives_at_or_above),
    }


def _derived_frozen_threshold(
    calibrator: Calibrator,
    report: CalibrationReport,
    report_sha256: str,
) -> Any:
    from .evaluation import FrozenThreshold

    assert report.scorer is not None
    assert report.threshold.raw_score_threshold is not None
    assert report.threshold.achieved_check_precision is not None
    return FrozenThreshold(
        raw_score_threshold=float(report.threshold.raw_score_threshold),
        target_precision=float(report.threshold.target_precision),
        calibration_artifact_id=calibrator.artifact_id,
        calibration_artifact_sha256=calibrator.artifact_sha256,
        provenance=_threshold_provenance(
            report,
            report_sha256,
            calibrator.artifact_id,
            calibrator.artifact_sha256,
        ),
    )


def _require_verified_threshold_state(calibrator: Calibrator) -> tuple[CalibrationReport, str]:
    from .evaluation import EvaluationError

    report = calibrator.report
    if (
        not calibrator.quality_verified
        or calibrator.quality_status != "verified"
        or report is None
        or calibrator.report_sha256 is None
        or report.scorer is None
        or report.threshold.status != "available"
    ):
        raise EvaluationError(
            "verified calibration quality and frozen threshold are unavailable",
            code="calibration_quality_unavailable",
        )
    record = report.support.get("global")
    artifact = calibrator.artifact
    if (
        record is None
        or not record.supported
        or record.fit_positives < artifact.min_positives
        or record.fit_negatives < artifact.min_negatives
        or record.fit_groups < artifact.min_groups
        or record.check_positives < artifact.min_positives
        or record.check_negatives < artifact.min_negatives
        or record.check_groups < artifact.min_groups
    ):
        raise EvaluationError(
            "frozen threshold requires supported calibration check quality",
            code="calibration_quality_unavailable",
        )
    return report, calibrator.report_sha256


def verify_frozen_threshold(calibrator: Calibrator, threshold: Any) -> Any:
    """Validate an explicit threshold against the report-bound frozen threshold."""
    from .evaluation import EvaluationError, FrozenThreshold

    report, report_sha256 = _require_verified_threshold_state(calibrator)
    assert report.scorer is not None
    assert report.threshold.raw_score_threshold is not None
    assert report.threshold.achieved_check_precision is not None
    if isinstance(threshold, Mapping):
        try:
            raw_score_threshold = threshold["raw_score_threshold"]
            target_precision = threshold["target_precision"]
            calibration_artifact_id = threshold["calibration_artifact_id"]
            calibration_artifact_sha256 = threshold["calibration_artifact_sha256"]
        except KeyError as exc:
            raise EvaluationError(
                "frozen threshold is incomplete", code="invalid_frozen_threshold"
            ) from exc
        provenance_raw = threshold.get("provenance", {})
    elif isinstance(threshold, FrozenThreshold):
        raw_score_threshold = threshold.raw_score_threshold
        target_precision = threshold.target_precision
        calibration_artifact_id = threshold.calibration_artifact_id
        calibration_artifact_sha256 = threshold.calibration_artifact_sha256
        provenance_raw = threshold.provenance
    else:
        raise EvaluationError(
            "frozen threshold must be a mapping or FrozenThreshold",
            code="invalid_frozen_threshold",
        )
    if not isinstance(provenance_raw, Mapping):
        raise EvaluationError(
            "frozen threshold provenance must be a map", code="invalid_frozen_threshold"
        )
    provenance: dict[str, str] = {}
    for key, value in provenance_raw.items():
        if not isinstance(key, str) or not isinstance(value, str):
            raise EvaluationError(
                "frozen threshold provenance must be a string map",
                code="invalid_frozen_threshold",
            )
        provenance[key] = value
    if isinstance(raw_score_threshold, bool) or isinstance(target_precision, bool):
        raise EvaluationError("frozen threshold must be finite", code="invalid_frozen_threshold")
    try:
        raw_value = float(raw_score_threshold)
        target_value = float(target_precision)
    except (TypeError, ValueError) as exc:
        raise EvaluationError(
            "frozen threshold fields must be numeric", code="invalid_frozen_threshold"
        ) from exc
    candidate = FrozenThreshold(
        raw_score_threshold=raw_value,
        target_precision=target_value,
        calibration_artifact_id=str(calibration_artifact_id),
        calibration_artifact_sha256=str(calibration_artifact_sha256),
        provenance=provenance,
    )
    if (
        candidate.calibration_artifact_id != calibrator.artifact_id
        or candidate.calibration_artifact_sha256 != calibrator.artifact_sha256
    ):
        raise EvaluationError(
            "frozen threshold does not match the verified calibration artifact",
            code="frozen_threshold_provenance_mismatch",
        )
    if not (
        math.isclose(
            candidate.raw_score_threshold,
            float(report.threshold.raw_score_threshold),
            rel_tol=0.0,
            abs_tol=1e-12,
        )
        and math.isclose(
            candidate.target_precision,
            float(report.threshold.target_precision),
            rel_tol=0.0,
            abs_tol=1e-12,
        )
    ):
        raise EvaluationError(
            "frozen threshold cutoff or target does not match the verified report",
            code="frozen_threshold_provenance_mismatch",
        )
    required_keys = (
        "quality_report_sha256",
        "calibration_part",
        "scorer_artifact_id",
        "scorer_artifact_sha256",
        "scorer_schema",
        "achieved_check_precision",
    )
    if any(key not in provenance for key in required_keys):
        raise EvaluationError(
            "frozen threshold provenance is incomplete",
            code="frozen_threshold_provenance_mismatch",
        )
    if provenance.get("quality_report_sha256") != report_sha256:
        raise EvaluationError(
            "frozen threshold quality report provenance mismatch",
            code="frozen_threshold_provenance_mismatch",
        )
    if provenance.get("calibration_part") != "check":
        raise EvaluationError(
            "frozen threshold must be frozen on calibration check",
            code="frozen_threshold_provenance_mismatch",
        )
    split = provenance.get("split")
    if split is not None and split != "calibration":
        raise EvaluationError(
            "frozen threshold must be frozen on the calibration split",
            code="frozen_threshold_provenance_mismatch",
        )
    expected_provenance = _threshold_provenance(
        report, report_sha256, calibrator.artifact_id, calibrator.artifact_sha256
    )
    for key in (
        "scorer_artifact_id",
        "scorer_artifact_sha256",
        "scorer_schema",
        "achieved_check_precision",
    ):
        if provenance.get(key) != expected_provenance[key]:
            raise EvaluationError(
                "frozen threshold scorer or check precision provenance mismatch",
                code="frozen_threshold_provenance_mismatch",
            )
    if "scorer_features" in provenance and provenance["scorer_features"] != expected_provenance["scorer_features"]:
        raise EvaluationError(
            "frozen threshold scorer features provenance mismatch",
            code="frozen_threshold_provenance_mismatch",
        )
    return _derived_frozen_threshold(calibrator, report, report_sha256)


def load_verified_calibration(
    artifact_path: str | Path,
    *,
    expected_artifact_sha256: str,
    report_path: str | Path | None = None,
    expected_report_sha256: str | None = None,
    scorer_path: str | Path | None = None,
    expected_scorer_sha256: str | None = None,
    expected_scorer_artifact_id: str | None = None,
    threshold: Any | None = None,
) -> VerifiedCalibration:
    """Load A's original artifact, report and run scorer with trusted hashes."""
    if not isinstance(expected_artifact_sha256, str) or len(expected_artifact_sha256) != 64:
        raise ArtifactError(
            "expected calibration artifact sha256 is required",
            code="missing_expected_artifact_sha256",
        )
    if scorer_path is not None and expected_scorer_sha256 is None:
        raise ArtifactError(
            "expected scorer sha256 is required when a scorer path is provided",
            code="missing_expected_scorer_sha256",
        )
    if expected_scorer_artifact_id is not None and expected_scorer_sha256 is None:
        raise ArtifactError(
            "expected scorer sha256 is required for scorer identity",
            code="missing_expected_scorer_sha256",
        )
    calibrator = Calibrator.load(artifact_path, expected_sha256=expected_artifact_sha256)
    artifact = calibrator.artifact
    artifact_sha256 = calibrator.artifact_sha256
    report: CalibrationReport | None = None
    report_sha256: str | None = None
    scorer_status = "unavailable"
    scorer_identity: tuple[str, str, str, tuple[str, ...]] | None = None
    frozen_threshold: Any | None = None
    threshold_status = "unavailable"
    if report_path is None:
        if expected_report_sha256 is not None:
            raise ArtifactError(
                "calibration report path is missing for the expected report sha256",
                code="missing_calibration_report",
            )
        quality_status = "unavailable"
        verified_calibrator = calibrator
    else:
        if expected_report_sha256 is None:
            raise ArtifactError(
                "expected calibration report sha256 is required",
                code="missing_expected_report_sha256",
            )
        report, report_sha256 = _read_report_document(
            report_path,
            expected_sha256=expected_report_sha256,
            hash_code="calibration_report_hash_mismatch",
        )
        _verify_report_binding(report, artifact, artifact_sha256)
        scorer_ok = False
        if report.scorer is not None:
            expected_id: str | None = expected_scorer_artifact_id
            if scorer_path is not None:
                from .scoring import LinearScorer

                loaded_scorer = LinearScorer.load(
                    scorer_path, expected_sha256=expected_scorer_sha256
                )
                binding_ok = (
                    report.scorer.artifact_id == loaded_scorer.artifact_id
                    and report.scorer.artifact_sha256 == loaded_scorer.artifact_sha256
                    and report.scorer.schema == loaded_scorer.artifact.schema
                    and report.scorer.features == loaded_scorer.feature_names
                    and (expected_id is None or expected_id == loaded_scorer.artifact_id)
                )
                if binding_ok:
                    scorer_status = "verified"
                    scorer_ok = True
                    scorer_identity = (
                        report.scorer.artifact_id,
                        report.scorer.artifact_sha256,
                        report.scorer.schema,
                        report.scorer.features,
                    )
                else:
                    scorer_status = "mismatch"
            elif expected_scorer_sha256 is not None:
                binding_ok = report.scorer.artifact_sha256 == _validate_sha256(
                    expected_scorer_sha256
                ) and (expected_id is None or report.scorer.artifact_id == expected_id)
                if binding_ok:
                    scorer_status = "verified"
                    scorer_ok = True
                    scorer_identity = (
                        report.scorer.artifact_id,
                        report.scorer.artifact_sha256,
                        report.scorer.schema,
                        report.scorer.features,
                    )
                else:
                    scorer_status = "mismatch"
        verified_calibrator = Calibrator(
            artifact,
            artifact_sha256,
            report=report,
            report_sha256=report_sha256,
            quality_verified=scorer_ok,
        )
        global_record = report.support.get("global")
        quality_status = (
            "verified"
            if scorer_ok
            and report.quality_passed()
            and "global" in report.supported_strata
            and global_record is not None
            and global_record.supported
            else "unavailable"
        )
        if quality_status == "verified" and report.threshold.status == "available":
            canonical_threshold = _derived_frozen_threshold(
                verified_calibrator, report, report_sha256
            )
            if threshold is not None:
                verify_frozen_threshold(verified_calibrator, threshold)
            frozen_threshold = canonical_threshold
            threshold_status = "verified"
    provenance: dict[str, str] = {
        "calibration_artifact_id": artifact.artifact_id,
        "calibration_artifact_sha256": artifact_sha256,
        "calibration_version": artifact.version,
        "quality_status": quality_status,
        "scorer_status": scorer_status,
        "threshold_status": threshold_status,
    }
    if report_sha256 is not None:
        provenance["quality_report_sha256"] = report_sha256
    if report is not None:
        provenance["calibration_target"] = report.target
        provenance["reference_population"] = report.reference_population
    if scorer_identity is not None:
        provenance["scorer_artifact_id"] = scorer_identity[0]
        provenance["scorer_artifact_sha256"] = scorer_identity[1]
        provenance["scorer_schema"] = scorer_identity[2]
        provenance["scorer_features"] = ",".join(scorer_identity[3])
    if frozen_threshold is not None:
        for key in (
            "calibration_part",
            "raw_score_threshold",
            "target_precision",
            "achieved_check_precision",
            "check_positive_recall",
            "check_pairs_at_or_above",
            "check_positives_at_or_above",
        ):
            provenance[key] = frozen_threshold.provenance[key]
    return VerifiedCalibration(
        calibrator=verified_calibrator,
        artifact_id=artifact.artifact_id,
        artifact_sha256=artifact_sha256,
        report=report,
        report_sha256=report_sha256,
        quality_status=quality_status,
        scorer_status=scorer_status,
        scorer_artifact_id=scorer_identity[0] if scorer_identity is not None else None,
        scorer_artifact_sha256=scorer_identity[1] if scorer_identity is not None else None,
        scorer_schema=scorer_identity[2] if scorer_identity is not None else None,
        scorer_features=scorer_identity[3] if scorer_identity is not None else (),
        frozen_threshold=frozen_threshold,
        threshold_status=threshold_status,
        provenance=provenance,
    )
