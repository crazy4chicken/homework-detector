"""Raw-float scoring boundary implementations (REQ-029, REQ-032, REQ-060)."""

from __future__ import annotations

import json
import math
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, sha256_hex
from .errors import ArtifactError, FeatureError

__all__ = [
    "LinearScorer",
    "ScoringArtifact",
]

_SCHEMA = "homework-model.scoring-artifact/1"


@dataclass(frozen=True, slots=True)
class ScoringArtifact:
    """Versioned linear raw scorer with a declared finite feature set."""

    artifact_id: str
    version: str
    features: tuple[str, ...]
    weights: tuple[float, ...]
    bias: float
    schema: str = _SCHEMA

    def __post_init__(self) -> None:
        if not self.artifact_id or not self.version:
            raise ArtifactError("scoring artifact needs id and version")
        if len(self.features) != len(self.weights):
            raise ArtifactError("scoring artifact features and weights differ in length")
        if len(set(self.features)) != len(self.features):
            raise ArtifactError("scoring artifact feature names must be unique", code="duplicate_feature_name")
        if any(not isinstance(name, str) or not name for name in self.features):
            raise ArtifactError("scoring artifact feature names must be non-empty strings")
        if not math.isfinite(self.bias):
            raise ArtifactError("scoring artifact bias must be finite")
        if any(not math.isfinite(weight) for weight in self.weights):
            raise ArtifactError("scoring artifact weights must be finite")

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "artifact_id": self.artifact_id,
            "version": self.version,
            "features": list(self.features),
            "weights": list(self.weights),
            "bias": self.bias,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> ScoringArtifact:
        if not isinstance(data, Mapping):
            raise ArtifactError("scoring artifact must be an object")
        if data.get("schema") != _SCHEMA:
            raise ArtifactError("unsupported scoring artifact schema")
        try:
            features = tuple(str(name) for name in data["features"])
            weights = tuple(float(weight) for weight in data["weights"])
            return cls(
                artifact_id=str(data["artifact_id"]),
                version=str(data["version"]),
                features=features,
                weights=weights,
                bias=float(data["bias"]),
            )
        except KeyError as exc:
            raise ArtifactError(f"scoring artifact missing field {exc.args[0]}") from exc
        except (TypeError, ValueError) as exc:
            raise ArtifactError("scoring artifact has invalid field values") from exc


def _validate_sha256(value: str) -> str:
    if not isinstance(value, str) or len(value) != 64:
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    lowered = value.lower()
    if any(ch not in "0123456789abcdef" for ch in lowered):
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    return lowered


def canonical_artifact_sha256(artifact: ScoringArtifact) -> str:
    """Return the canonical SHA-256 used when no file bytes are available."""
    return sha256_hex(canonical_json(artifact.to_dict()))


class LinearScorer:
    """Order-independent linear raw scorer.

    ``score`` returns a raw float only; it never carries a probability or a
    calibration claim. Unknown, missing, or non-finite features are rejected.
    """

    def __init__(self, artifact: ScoringArtifact, artifact_sha256: str) -> None:
        self._artifact = artifact
        self._sha256 = _validate_sha256(artifact_sha256)
        # Sorted names make accumulation independent of mapping order.
        self._ordered = tuple(sorted(zip(artifact.features, artifact.weights, strict=True)))

    @property
    def artifact(self) -> ScoringArtifact:
        return self._artifact

    @property
    def artifact_id(self) -> str:
        return self._artifact.artifact_id

    @property
    def artifact_sha256(self) -> str:
        return self._sha256

    @property
    def feature_names(self) -> tuple[str, ...]:
        return self._artifact.features

    @classmethod
    def from_artifact(cls, artifact: ScoringArtifact) -> LinearScorer:
        return cls(artifact, canonical_artifact_sha256(artifact))

    @classmethod
    def load(cls, path: str | Path, *, expected_sha256: str | None = None) -> LinearScorer:
        artifact_path = Path(path)
        try:
            raw = artifact_path.read_bytes()
        except OSError as exc:
            raise ArtifactError("scoring artifact file is not readable", code="missing_artifact") from exc
        digest = sha256_hex(raw)
        if expected_sha256 is not None and _validate_sha256(expected_sha256) != digest:
            raise ArtifactError("scoring artifact hash does not match manifest", code="artifact_hash_mismatch")
        try:
            data = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ArtifactError("scoring artifact is not valid JSON") from exc
        return cls(ScoringArtifact.from_dict(data), digest)

    def score(self, features: Mapping[str, float]) -> float:
        if not isinstance(features, Mapping):
            raise FeatureError("features must be a mapping of names to finite floats", code="invalid_features")
        declared = {name for name, _ in self._ordered}
        for name in features:
            if not isinstance(name, str) or not name:
                raise FeatureError("feature names must be non-empty strings", code="invalid_feature_name")
        provided = set(features.keys())
        unknown = provided - declared
        if unknown:
            raise FeatureError("undeclared feature supplied", code="unknown_feature")
        missing = declared - provided
        if missing:
            raise FeatureError("declared feature is missing", code="missing_feature")
        values: list[float] = []
        for name in features:
            value = features[name]
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise FeatureError("feature values must be finite numbers", code="invalid_feature_value")
            number = float(value)
            if not math.isfinite(number):
                raise FeatureError("feature values must be finite numbers", code="non_finite_feature")
            values.append(number)
        by_name = dict(zip(features.keys(), values, strict=True))
        terms = []
        for name, weight in self._ordered:
            terms.append(weight * by_name[name])
        result = math.fsum([*terms, self._artifact.bias])
        if not math.isfinite(result):
            raise FeatureError("raw score is not finite", code="non_finite_score")
        return float(result)
