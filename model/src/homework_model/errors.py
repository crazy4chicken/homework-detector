"""Typed, content-redacted errors for the model boundary (REQ-060)."""

from __future__ import annotations

__all__ = [
    "ArtifactError",
    "CalibrationError",
    "EvaluationError",
    "FeatureError",
    "ModelError",
    "PackageError",
    "SplitLeakageError",
    "TrainingError",
    "ValidationError",
]


class ModelError(Exception):
    """Base error carrying a stable code and a content-redacted message.

    Messages must never contain submission content, identifiers that reveal
    content, or credentials. Only codes and structural field names are safe.
    """

    code = "model_error"
    category = "model_error"

    def __init__(self, message: str, *, code: str | None = None) -> None:
        self.code = code or type(self).code
        self.category = type(self).category
        self.message = message
        super().__init__(f"{self.code}: {message}")


class ValidationError(ModelError):
    """Invalid input to a model boundary operation."""

    code = "validation_error"
    category = "validation"


class ArtifactError(ModelError):
    """Missing, malformed, or hash-mismatched artifact."""

    code = "artifact_error"
    category = "artifact"


class FeatureError(ModelError):
    """Invalid, missing, unknown, or non-finite scoring feature."""

    code = "feature_error"
    category = "feature"


class SplitLeakageError(ModelError):
    """An operation was asked to use a split it is not allowed to use."""

    code = "split_leakage"
    category = "split_leakage"


class TrainingError(ModelError):
    """Training cannot proceed with the supplied examples."""

    code = "training_error"
    category = "training"


class CalibrationError(ModelError):
    """Calibration fitting or application failed."""

    code = "calibration_error"
    category = "calibration"


class EvaluationError(ModelError):
    """Evaluation cannot proceed with the supplied inputs."""

    code = "evaluation_error"
    category = "evaluation"


class PackageError(ModelError):
    """Read-only M1 authorized pilot package failure with a stable code."""

    code = "package_error"
    category = "package"
