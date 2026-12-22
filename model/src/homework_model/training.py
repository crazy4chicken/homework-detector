"""Training protocol and deterministic linear trainer on the train split."""

from __future__ import annotations

import math
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from types import MappingProxyType
from typing import Protocol, TypeVar, runtime_checkable

from .dataset import DatasetExample, Label, Split
from .errors import (
    ArtifactError,
    FeatureError,
    SplitLeakageError,
    TrainingError,
    ValidationError,
)
from .scoring import (
    V1_FEATURE_NAMES,
    LinearScorer,
    ScoringArtifact,
    validate_feature_contract,
)

__all__ = ["LinearTrainer", "Trainer", "TrainingConfig"]

ModelT = TypeVar("ModelT", covariant=True)


@runtime_checkable
class Trainer(Protocol[ModelT]):
    """Fits and returns a model from adjudicated training examples."""

    def train(self, examples: Sequence[DatasetExample]) -> ModelT:
        """Fit using training-split examples only and return the model.

        Implementations must not fit on calibration or locked test examples,
        and must keep synthetic or augmented examples development-only
        (REQ-031). The fitted model exposes its pinned artifact provenance.
        """
        ...


@dataclass(frozen=True, slots=True)
class TrainingConfig:
    """Deterministic full-batch logistic-regression settings."""

    learning_rate: float = 1.0
    iterations: int = 600
    l2: float = 0.001
    artifact_id: str = "homework-model-logistic-scorer@1.1.0"
    version: str = "1.1.0"
    feature_schema_version: str | None = None
    missingness_rule: str | None = None

    def __post_init__(self) -> None:
        if not math.isfinite(self.learning_rate) or self.learning_rate <= 0:
            raise TrainingError("learning_rate must be finite and positive", code="invalid_training_config")
        if self.iterations < 1:
            raise TrainingError("iterations must be positive", code="invalid_training_config")
        if not math.isfinite(self.l2) or self.l2 < 0:
            raise TrainingError("l2 must be finite and non-negative", code="invalid_training_config")
        try:
            validate_feature_contract(self.feature_schema_version, self.missingness_rule)
        except ArtifactError as exc:
            raise TrainingError(exc.message, code=exc.code) from exc


def _sigmoid(value: float) -> float:
    if value >= 0:
        z = math.exp(-value)
        return 1.0 / (1.0 + z)
    z = math.exp(value)
    return z / (1.0 + z)


class LinearTrainer:
    """Fit a raw linear scorer on ``train``-split examples only.

    Features for each example are supplied by the caller (content-derived only)
    and are looked up by ``example_id``; identifiers themselves never
    enter the model. Calibration and test examples are rejected. Uncertain
    labels, declared ``not_evaluated`` examples, and examples whose required
    signal is missing (absent feature record or non-finite values) are
    excluded from fitting and counted in ``exclusions``; malformed feature
    inputs still raise typed errors.
    """

    def __init__(
        self,
        features_by_example: Mapping[str, Mapping[str, float]],
        *,
        config: TrainingConfig | None = None,
    ) -> None:
        self._features_by_example = features_by_example
        self._config = config or TrainingConfig()
        self._exclusions: dict[str, int] = {}
        self._excluded_ids: dict[str, tuple[str, ...]] = {}

    @property
    def config(self) -> TrainingConfig:
        return self._config

    @property
    def exclusions(self) -> Mapping[str, int]:
        """Typed exclusion counts from the most recent ``train`` call."""
        return MappingProxyType(self._exclusions)

    @property
    def excluded_example_ids(self) -> Mapping[str, tuple[str, ...]]:
        """Example IDs excluded in the most recent ``train`` call, by reason."""
        return MappingProxyType(self._excluded_ids)

    def train(
        self,
        examples: Sequence[DatasetExample],
        *,
        not_evaluated: Mapping[str, bool] | None = None,
    ) -> LinearScorer:
        if not isinstance(examples, Sequence) or isinstance(examples, (str, bytes)):
            raise TrainingError("examples must be a sequence", code="invalid_examples")
        if not examples:
            raise TrainingError("training set is empty", code="empty_training_set")
        self._exclusions = {}
        self._excluded_ids = {}

        if not_evaluated is not None:
            if not isinstance(not_evaluated, Mapping):
                raise ValidationError("not_evaluated must be a mapping of example_id to bool", code="invalid_not_evaluated")
            for key, flag in not_evaluated.items():
                if not isinstance(key, str) or not isinstance(flag, bool):
                    raise ValidationError(
                        "not_evaluated must map example IDs to booleans",
                        code="invalid_not_evaluated",
                    )
        not_evaluated_map = not_evaluated or {}
        excluded: dict[str, list[str]] = {
            "uncertain": [],
            "not_evaluated": [],
            "missing_required_signal": [],
        }
        seen_ids: set[str] = set()
        feature_names: tuple[str, ...] | None = None
        rows: list[tuple[str, dict[str, float], float]] = []
        positives = 0
        for example in examples:
            if not isinstance(example, DatasetExample):
                raise TrainingError("examples must be DatasetExample records", code="invalid_example")
            if example.split != Split.TRAIN:
                raise SplitLeakageError(
                    "trainer accepts train-split examples only",
                    code="training_requires_train_split",
                )
            if example.example_id in seen_ids:
                raise TrainingError("duplicate example_id in training set", code="duplicate_example_id")
            seen_ids.add(example.example_id)
            if example.label == Label.UNCERTAIN:
                excluded["uncertain"].append(example.example_id)
                continue
            if not_evaluated_map.get(example.example_id, False):
                excluded["not_evaluated"].append(example.example_id)
                continue
            features = self._features_by_example.get(example.example_id)
            if features is None or not features:
                excluded["missing_required_signal"].append(example.example_id)
                continue
            cleaned: dict[str, float] = {}
            for name, value in features.items():
                if not isinstance(name, str) or not name:
                    raise FeatureError("feature names must be non-empty strings", code="invalid_feature_name")
                if isinstance(value, bool) or not isinstance(value, (int, float)):
                    raise FeatureError("training feature values must be finite numbers", code="invalid_feature_value")
                if not math.isfinite(float(value)):
                    # Required signal unavailable: discard the record, not just
                    # this feature, so it can never be fitted partially.
                    cleaned = {}
                    break
                cleaned[name] = float(value)
            if not cleaned:
                excluded["missing_required_signal"].append(example.example_id)
                continue
            if self._config.feature_schema_version is not None:
                declared_names = frozenset(cleaned)
                if not frozenset(V1_FEATURE_NAMES).issubset(declared_names):
                    # A v1-declared trainer never fits on a partial feature record.
                    excluded["missing_required_signal"].append(example.example_id)
                    continue
                if declared_names != frozenset(V1_FEATURE_NAMES):
                    raise FeatureError(
                        "v1 training features must be exactly the fixed five-feature set",
                        code="unknown_feature",
                    )
            if feature_names is None:
                feature_names = tuple(sorted(cleaned))
            elif tuple(sorted(cleaned)) != feature_names:
                raise TrainingError("training feature names must be consistent", code="inconsistent_feature_names")
            target = 1.0 if example.label == Label.COPYING_POSITIVE else 0.0
            positives += int(target)
            rows.append((example.example_id, cleaned, target))

        self._exclusions = {reason: len(ids) for reason, ids in excluded.items()}
        self._excluded_ids = {reason: tuple(ids) for reason, ids in excluded.items()}
        if not rows:
            raise TrainingError("no trainable examples remain after exclusions", code="empty_training_set")
        assert feature_names is not None
        if not feature_names:
            raise TrainingError("training requires at least one declared feature", code="no_features")
        if positives == 0 or positives == len(rows):
            raise TrainingError("training requires both positive and negative examples", code="single_class_training_set")

        rows.sort(key=lambda row: row[0])
        count = len(rows)
        base_rate = (positives + 1.0) / (count + 2.0)
        bias = math.log(base_rate / (1.0 - base_rate))
        weights = {name: 0.0 for name in feature_names}
        learning_rate = self._config.learning_rate
        l2 = self._config.l2
        for _ in range(self._config.iterations):
            gradient_bias = 0.0
            gradient_weights = {name: 0.0 for name in feature_names}
            for _, features, target in rows:
                logit = bias + math.fsum(weights[name] * features[name] for name in feature_names)
                difference = _sigmoid(logit) - target
                gradient_bias += difference
                for name in feature_names:
                    gradient_weights[name] += difference * features[name]
            bias -= learning_rate * gradient_bias / count
            for name in feature_names:
                weights[name] -= learning_rate * (gradient_weights[name] / count + l2 * weights[name])

        artifact = ScoringArtifact(
            artifact_id=self._config.artifact_id,
            version=self._config.version,
            features=tuple(feature_names),
            weights=tuple(weights[name] for name in feature_names),
            bias=bias,
            feature_schema_version=self._config.feature_schema_version,
            missingness_rule=self._config.missingness_rule,
        )
        return LinearScorer.from_artifact(artifact)
