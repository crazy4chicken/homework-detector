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
    "CalibrationArtifact",
    "CalibrationOutcome",
    "CalibrationQuality",
    "CalibrationReport",
    "Calibrator",
    "MIN_GROUPS",
    "MIN_NEGATIVES",
    "MIN_POSITIVES",
    "PlattParameters",
    "ReliabilityBin",
    "SupportRecord",
    "fit_calibrator",
    "load_calibration_report",
]

_SCHEMA = "homework-model.calibration-artifact/2"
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

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": "homework-model.calibration-quality-report/1",
            "artifact_id": self.artifact_id,
            "artifact_sha256": self.artifact_sha256,
            "target": self.target,
            "reference_population": self.reference_population,
            "base_rate": self.base_rate,
            "n_fit_examples": self.n_fit_examples,
            "n_check_examples": self.n_check_examples,
            "n_positive": self.n_positive,
            "n_negative": self.n_negative,
            "support": {key: record.to_dict() for key, record in sorted(self.support.items())},
            "stratum_names": list(self.stratum_names),
            "applicability_domain": {key: [low, high] for key, (low, high) in sorted(self.applicability_domain.items())},
            "min_positives": self.min_positives,
            "min_negatives": self.min_negatives,
            "min_groups": self.min_groups,
            "quality": self.quality.to_dict(),
            "stratum_quality": {key: value.to_dict() for key, value in sorted(self.stratum_quality.items())},
            "excluded": dict(self.excluded),
            "supported_strata": list(self.supported_strata),
            "unsupported_strata": list(self.unsupported_strata),
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationReport:
        if not isinstance(data, Mapping) or data.get("schema") != "homework-model.calibration-quality-report/1":
            raise ArtifactError("unsupported calibration quality report schema", code="invalid_calibration_report")
        try:
            def _quality(raw: Mapping[str, Any]) -> CalibrationQuality:
                bins = tuple(
                    ReliabilityBin(
                        lower=float(item["lower"]),
                        upper=float(item["upper"]),
                        count=int(item["count"]),
                        mean_predicted=float(item["mean_predicted"]) if item.get("mean_predicted") is not None else None,
                        observed_rate=float(item["observed_rate"]) if item.get("observed_rate") is not None else None,
                    )
                    for item in raw.get("reliability_bins", [])
                )
                return CalibrationQuality(
                    status=str(raw["status"]),
                    n_held_out=int(raw["n_held_out"]),
                    brier=float(raw["brier"]) if raw.get("brier") is not None else None,
                    log_loss=float(raw["log_loss"]) if raw.get("log_loss") is not None else None,
                    ece=float(raw["ece"]) if raw.get("ece") is not None else None,
                    interval_coverage=float(raw["interval_coverage"]) if raw.get("interval_coverage") is not None else None,
                    reliability_bins=bins,
                    base_rate_predictor_brier=float(raw["base_rate_predictor_brier"]) if raw.get("base_rate_predictor_brier") is not None else None,
                    base_rate_predictor_log_loss=float(raw["base_rate_predictor_log_loss"]) if raw.get("base_rate_predictor_log_loss") is not None else None,
                )
            return cls(
                artifact_id=str(data["artifact_id"]),
                artifact_sha256=str(data["artifact_sha256"]),
                target=str(data["target"]),
                reference_population=str(data["reference_population"]),
                base_rate=float(data["base_rate"]),
                n_fit_examples=int(data["n_fit_examples"]),
                n_check_examples=int(data["n_check_examples"]),
                n_positive=int(data["n_positive"]),
                n_negative=int(data["n_negative"]),
                support={str(key): SupportRecord.from_dict(value) for key, value in data.get("support", {}).items()},
                stratum_names=tuple(str(item) for item in data.get("stratum_names", [])),
                applicability_domain={
                    str(key): (float(value[0]), float(value[1]))
                    for key, value in data.get("applicability_domain", {}).items()
                },
                min_positives=int(data["min_positives"]),
                min_negatives=int(data["min_negatives"]),
                min_groups=int(data["min_groups"]),
                quality=_quality(data["quality"]),
                stratum_quality={str(key): _quality(value) for key, value in data.get("stratum_quality", {}).items()},
                excluded={str(key): int(value) for key, value in data.get("excluded", {}).items()},
                supported_strata=tuple(str(item) for item in data.get("supported_strata", [])),
                unsupported_strata=tuple(str(item) for item in data.get("unsupported_strata", [])),
            )
        except (KeyError, TypeError, ValueError, IndexError) as exc:
            raise ArtifactError("calibration quality report has invalid field values", code="invalid_calibration_report") from exc


def load_calibration_report(
    path: str | Path,
    *,
    expected_sha256: str,
    artifact_id: str,
    artifact_sha256: str,
) -> CalibrationReport:
    """Load a separately hash-verified quality report bound to a loaded artifact."""
    report_path = Path(path)
    try:
        raw = report_path.read_bytes()
    except OSError as exc:
        raise ArtifactError("calibration quality report is not readable", code="missing_calibration_report") from exc
    digest = sha256_hex(raw)
    if _validate_sha256(expected_sha256) != digest:
        raise ArtifactError("calibration quality report hash does not match trusted value", code="artifact_hash_mismatch")
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("calibration quality report is not valid JSON", code="invalid_calibration_report") from exc
    report = CalibrationReport.from_dict(data)
    if report.artifact_id != artifact_id or report.artifact_sha256 != artifact_sha256:
        raise ArtifactError("calibration quality report is bound to a different artifact", code="calibration_report_mismatch")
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
    ) -> None:
        self._artifact = artifact
        self._sha256 = _validate_sha256(artifact_sha256)
        self._report = report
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

    def with_report(self, report: CalibrationReport) -> Calibrator:
        """Attach a separately verified quality report bound to this artifact."""
        if report.artifact_id != self.artifact_id or report.artifact_sha256 != self.artifact_sha256:
            raise ArtifactError(
                "calibration quality report is bound to a different artifact",
                code="calibration_report_mismatch",
            )
        return Calibrator(self._artifact, self._sha256, report=report)

    @classmethod
    def from_artifact(
        cls, artifact: CalibrationArtifact, *, report: CalibrationReport | None = None
    ) -> Calibrator:
        digest = sha256_hex(canonical_json(artifact.to_dict()))
        return cls(artifact, digest, report=report)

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
) -> tuple[Calibrator, CalibrationReport]:
    """Fit Platt calibration on the calibration ``fit`` partition only.

    The ``check`` partition is held out and used only for support counts,
    held-out quality metrics and the frozen quality rule. A stratum is
    supported only when each partition has at least ``min_positives``,
    ``min_negatives`` and ``min_groups`` independent groups and its check
    Brier and log loss are no worse than a constant base-rate predictor.
    """
    if not isinstance(examples, Sequence) or isinstance(examples, (str, bytes)) or not examples:
        raise CalibrationError("calibration examples are required", code="empty_calibration_set")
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
        if example.example_id not in scores:
            raise CalibrationError("calibration score missing for an example", code="missing_calibration_score")
        raw = scores[example.example_id]
        if isinstance(raw, bool) or not isinstance(raw, (int, float)) or not math.isfinite(float(raw)):
            raise CalibrationError("calibration scores must be finite numbers", code="invalid_calibration_score")
        if example.label == Label.UNCERTAIN:
            excluded["uncertain"] += 1
            continue
        if synthetic_map.get(example.example_id, False):
            excluded["synthetic"] += 1
            continue
        if not_evaluated_map.get(example.example_id, False):
            excluded["not_evaluated"] += 1
            continue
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
    )
    calibrator = Calibrator(artifact, digest, report=report)
    return calibrator, report
