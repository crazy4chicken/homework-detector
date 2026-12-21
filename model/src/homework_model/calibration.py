"""Calibration fitting on the independent calibration split (REQ-033)."""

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
    "PlattParameters",
    "ReliabilityBin",
    "fit_calibrator",
]

_SCHEMA = "homework-model.calibration-artifact/1"
_TARGET = "copying_positive"
_EPSILON = 1e-15
_Z = 1.96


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


@dataclass(frozen=True, slots=True)
class CalibrationQuality:
    status: str
    n_held_out: int
    brier: float | None
    log_loss: float | None
    ece: float | None
    interval_coverage: float | None
    reliability_bins: tuple[ReliabilityBin, ...]


@dataclass(frozen=True, slots=True)
class CalibrationReport:
    artifact_id: str
    artifact_sha256: str
    target: str
    reference_population: str
    base_rate: float
    n_fit_examples: int
    n_positive: int
    n_negative: int
    strata_support: Mapping[str, int]
    stratum_names: tuple[str, ...]
    applicability_domain: Mapping[str, tuple[float, float]]
    min_stratum_support: int
    quality: CalibrationQuality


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
    global_params: PlattParameters
    strata_params: tuple[tuple[str, PlattParameters], ...]
    support_counts: tuple[tuple[str, int], ...]
    stratum_names: tuple[str, ...]
    applicability: tuple[tuple[str, float, float], ...]
    min_stratum_support: int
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
            "global_params": self.global_params.to_dict(),
            "strata_params": {key: params.to_dict() for key, params in self.strata_params},
            "support_counts": {key: count for key, count in self.support_counts},
            "stratum_names": list(self.stratum_names),
            "applicability": {key: [low, high] for key, low, high in self.applicability},
            "min_stratum_support": self.min_stratum_support,
            "uncertainty_z": self.uncertainty_z,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CalibrationArtifact:
        if not isinstance(data, Mapping):
            raise ArtifactError("calibration artifact must be an object")
        if data.get("schema") != _SCHEMA:
            raise ArtifactError("unsupported calibration artifact schema")
        try:
            return cls(
                artifact_id=str(data["artifact_id"]),
                version=str(data["version"]),
                target=str(data["target"]),
                reference_population=str(data["reference_population"]),
                base_rate=float(data["base_rate"]),
                global_params=PlattParameters.from_dict(data["global_params"]),
                strata_params=tuple(
                    (str(key), PlattParameters.from_dict(value))
                    for key, value in sorted(data.get("strata_params", {}).items())
                ),
                support_counts=tuple(
                    (str(key), int(count)) for key, count in sorted(data.get("support_counts", {}).items())
                ),
                stratum_names=tuple(str(name) for name in data.get("stratum_names", [])),
                applicability=tuple(
                    (str(key), float(bounds[0]), float(bounds[1]))
                    for key, bounds in sorted(data.get("applicability", {}).items())
                ),
                min_stratum_support=int(data.get("min_stratum_support", 0)),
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
        # Constant raw score: a monotone flat probability at the smoothed base rate.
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


def _quality_from_predictions(
    held_out: Sequence[tuple[float, float, float, float]],
) -> CalibrationQuality:
    """Compute held-out quality from (probability, target, interval_low, interval_high)."""
    if not held_out:
        bins = tuple(
            ReliabilityBin(lower=index / 10, upper=(index + 1) / 10, count=0, mean_predicted=None, observed_rate=None)
            for index in range(10)
        )
        return CalibrationQuality(
            status="insufficient_data",
            n_held_out=0,
            brier=None,
            log_loss=None,
            ece=None,
            interval_coverage=None,
            reliability_bins=bins,
        )
    count = len(held_out)
    brier = math.fsum((probability - target) ** 2 for probability, target, _, _ in held_out) / count
    losses = []
    for probability, target, _, _ in held_out:
        clipped = min(max(probability, _EPSILON), 1.0 - _EPSILON)
        losses.append(-(target * math.log(clipped) + (1 - target) * math.log(1.0 - clipped)))
    log_loss = math.fsum(losses) / count
    bins: list[ReliabilityBin] = []
    ece = 0.0
    for index in range(10):
        lower = index / 10
        upper = (index + 1) / 10
        members = [
            (probability, target)
            for probability, target, _, _ in held_out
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
        1.0 if low <= target <= high else 0.0 for _, target, low, high in held_out
    ) / count
    return CalibrationQuality(
        status="ok",
        n_held_out=count,
        brier=brier,
        log_loss=log_loss,
        ece=ece,
        interval_coverage=coverage,
        reliability_bins=tuple(bins),
    )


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
        self._support = dict(artifact.support_counts)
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

    def _select_stratum(self, stratum: Mapping[str, str] | None) -> tuple[str | None, bool, int]:
        """Return (chosen stratum key, unsupported value present, support)."""
        if not stratum:
            return None, False, self._support.get("global", 0)
        supported_keys: list[str] = []
        unsupported = False
        for name in sorted(stratum):
            value = stratum[name]
            if not isinstance(name, str) or not isinstance(value, str):
                raise CalibrationError("stratum names and values must be strings", code="invalid_stratum")
            key = f"{name}={value}"
            if name in self._artifact.stratum_names and key not in self._support:
                unsupported = True
            elif key in self._support:
                supported_keys.append(key)
        for key in supported_keys:
            if key in self._strata_params:
                return key, unsupported, self._support.get(key, 0)
        if supported_keys:
            # Supported values exist but no own model; fall back to global parameters.
            return None, unsupported, self._support.get("global", 0)
        return None, unsupported, self._support.get("global", 0)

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
                support=self._support.get("global", 0),
                stratum_key=None,
                caveat="fully explained pair receives no copying-positive calibration band",
            )
        chosen_key, unsupported, support = self._select_stratum(stratum)
        if unsupported:
            return CalibrationOutcome(
                status="uncalibrated",
                raw_score=score,
                target=artifact.target,
                probability=None,
                interval=None,
                applicability="out_of_domain",
                support=0,
                stratum_key=None,
                caveat="out of calibration support: stratum value not present in calibration split",
            )
        domain_key = chosen_key if chosen_key in self._applicability else "global"
        low, high = self._applicability[domain_key]
        if score < low or score > high:
            return CalibrationOutcome(
                status="uncalibrated",
                raw_score=score,
                target=artifact.target,
                probability=None,
                interval=None,
                applicability="out_of_domain",
                support=support,
                stratum_key=chosen_key,
                caveat="out of calibration support: raw score outside calibration range",
            )
        params = self._strata_params.get(chosen_key, artifact.global_params) if chosen_key else artifact.global_params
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
            stratum_key=chosen_key,
            caveat=None,
        )


def fit_calibrator(
    examples: Sequence[DatasetExample],
    scores: Mapping[str, float],
    *,
    strata: Mapping[str, Mapping[str, str]] | None = None,
    min_stratum_support: int = 5,
    artifact_id: str = "homework-model-platt-calibrator@1.0.0",
    version: str = "1.0.0",
) -> tuple[Calibrator, CalibrationReport]:
    """Fit calibration on ``calibration`` examples only and report held-out quality.

    Held-out quality uses deterministic grouped folds by ``source_group_id`` so
    the reported quality is never measured on examples used to fit the fold.
    """
    if not isinstance(examples, Sequence) or isinstance(examples, (str, bytes)) or not examples:
        raise CalibrationError("calibration examples are required", code="empty_calibration_set")
    strata_map = strata or {}
    seen_ids: set[str] = set()
    rows: list[tuple[DatasetExample, float, float]] = []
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
            continue
        rows.append((example, float(raw), 1.0 if example.label == Label.COPYING_POSITIVE else 0.0))

    if not rows:
        raise CalibrationError("no usable calibration examples", code="empty_calibration_set")
    positives = int(sum(int(target) for _, _, target in rows))
    if positives == 0 or positives == len(rows):
        raise CalibrationError("calibration requires both classes", code="single_class_calibration_set")
    for example, _, _ in rows:
        if strata and example.example_id not in strata_map:
            raise CalibrationError("strata assignments are missing for calibration", code="missing_strata_assignment")

    fit_rows = [(score, target) for _, score, target in rows]
    global_params = _fit_platt(fit_rows)
    support_counts: dict[str, int] = {"global": len(rows)}
    stratum_entries: dict[str, list[tuple[float, float]]] = {}
    stratum_names: set[str] = set()
    for example, score, target in rows:
        for name in sorted(strata_map.get(example.example_id, {})):
            value = strata_map[example.example_id][name]
            if not isinstance(name, str) or not isinstance(value, str):
                raise CalibrationError("stratum names and values must be strings", code="invalid_stratum")
            key = f"{name}={value}"
            stratum_names.add(name)
            support_counts[key] = support_counts.get(key, 0) + 1
            stratum_entries.setdefault(key, []).append((score, target))

    strata_params: dict[str, PlattParameters] = {}
    applicability: dict[str, tuple[float, float]] = {
        "global": (min(score for _, score, _ in rows), max(score for _, score, _ in rows))
    }
    for key in sorted(stratum_entries):
        entries = stratum_entries[key]
        targets = {int(target) for _, target in entries}
        if len(entries) >= min_stratum_support and targets == {0, 1}:
            strata_params[key] = _fit_platt(entries)
            applicability[key] = (min(score for score, _ in entries), max(score for score, _ in entries))

    # Deterministic grouped cross-validation for held-out quality metrics.
    groups = sorted({example.source_group_id for example, _, _ in rows})
    held_out: list[tuple[float, float, float, float]] = []
    if len(groups) >= 2 and len(rows) >= 4:
        fold_count = min(4, len(groups))
        group_fold = {group: index % fold_count for index, group in enumerate(groups)}
        for fold in range(fold_count):
            train_rows = [
                (score, target)
                for example, score, target in rows
                if group_fold[example.source_group_id] != fold
            ]
            test_rows = [
                (score, target)
                for example, score, target in rows
                if group_fold[example.source_group_id] == fold
            ]
            if not test_rows or len({int(target) for _, target in train_rows}) < 2:
                continue
            try:
                params = _fit_platt(train_rows)
            except CalibrationError:
                continue
            support = len(train_rows)
            for score, target in test_rows:
                probability = params.probability(score)
                standard_error = math.sqrt(max(probability * (1.0 - probability), 0.0) / max(support, 1))
                low = min(max(probability - _Z * standard_error, 0.0), 1.0)
                high = min(max(probability + _Z * standard_error, 0.0), 1.0)
                held_out.append((probability, target, low, high))
    quality = _quality_from_predictions(held_out)

    artifact = CalibrationArtifact(
        artifact_id=artifact_id,
        version=version,
        target=_TARGET,
        reference_population="authorized calibration split; see applicability domain and support counts",
        base_rate=positives / len(rows),
        global_params=global_params,
        strata_params=tuple(sorted(strata_params.items())),
        support_counts=tuple(sorted(support_counts.items())),
        stratum_names=tuple(sorted(stratum_names)),
        applicability=tuple(sorted((key, low, high) for key, (low, high) in applicability.items())),
        min_stratum_support=min_stratum_support,
    )
    digest = sha256_hex(canonical_json(artifact.to_dict()))
    calibrator = Calibrator(artifact, digest)
    report = CalibrationReport(
        artifact_id=artifact.artifact_id,
        artifact_sha256=digest,
        target=artifact.target,
        reference_population=artifact.reference_population,
        base_rate=artifact.base_rate,
        n_fit_examples=len(rows),
        n_positive=positives,
        n_negative=len(rows) - positives,
        strata_support=support_counts,
        stratum_names=artifact.stratum_names,
        applicability_domain=applicability,
        min_stratum_support=min_stratum_support,
        quality=quality,
    )
    calibrator = Calibrator(artifact, digest, report=report)
    return calibrator, report
