"""Public typed interfaces and deterministic implementations for the model subproject."""

from __future__ import annotations

from .boundary import Chunk, Embedding, Encoder, EncodingResult, MediaType, Scorer
from .calibration import (
    CalibrationArtifact,
    CalibrationOutcome,
    CalibrationQuality,
    CalibrationReport,
    Calibrator,
    PlattParameters,
    ReliabilityBin,
    fit_calibrator,
)
from .dataset import (
    CompanionMetadata,
    CompanionMetadataMap,
    DatasetExample,
    HardNegativeClass,
    Label,
    Split,
)
from .encoders import (
    EncoderArtifact,
    HashingEncoder,
    cosine_similarity,
    load_encoder,
    simple_encoder,
)
from .errors import (
    ArtifactError,
    CalibrationError,
    EvaluationError,
    FeatureError,
    ModelError,
    SplitLeakageError,
    TrainingError,
    ValidationError,
)
from .handoff import verify_frozen_package
from .evaluation import (
    ABLATION_FAMILIES,
    EVALUATOR_VERSION,
    REQUIRED_ABLATION_FAMILIES,
    EvaluationConfig,
    EvaluationContext,
    EvaluationReport,
    Evaluator,
    EvidenceSpan,
    MetricEstimate,
    ModelEvaluator,
    ablation_config_name,
)
from .features import FEATURE_NAMES, extract_pair_features
from .scoring import LinearScorer, ScoringArtifact
from .selection import compare_candidates
from .training import LinearTrainer, Trainer, TrainingConfig

__all__ = [
    "ABLATION_FAMILIES",
    "ArtifactError",
    "CalibrationArtifact",
    "CalibrationError",
    "CalibrationOutcome",
    "CalibrationQuality",
    "CalibrationReport",
    "Calibrator",
    "Chunk",
    "CompanionMetadata",
    "CompanionMetadataMap",
    "DatasetExample",
    "EVALUATOR_VERSION",
    "Embedding",
    "Encoder",
    "EncoderArtifact",
    "EncodingResult",
    "EvaluationConfig",
    "EvaluationContext",
    "EvaluationError",
    "EvaluationReport",
    "Evaluator",
    "EvidenceSpan",
    "FEATURE_NAMES",
    "FeatureError",
    "HashingEncoder",
    "HardNegativeClass",
    "Label",
    "LinearScorer",
    "LinearTrainer",
    "MediaType",
    "MetricEstimate",
    "ModelError",
    "ModelEvaluator",
    "PlattParameters",
    "REQUIRED_ABLATION_FAMILIES",
    "ReliabilityBin",
    "Scorer",
    "ScoringArtifact",
    "Split",
    "SplitLeakageError",
    "Trainer",
    "TrainingConfig",
    "TrainingError",
    "ValidationError",
    "ablation_config_name",
    "compare_candidates",
    "cosine_similarity",
    "extract_pair_features",
    "fit_calibrator",
    "load_encoder",
    "simple_encoder",
    "verify_frozen_package",
]
