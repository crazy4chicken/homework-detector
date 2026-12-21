"""Public typed interfaces and deterministic implementations for the model subproject."""

from __future__ import annotations

from .boundary import Chunk, Embedding, Encoder, EncodingResult, MediaType, Scorer
from .calibration import (
    CalibrationArtifact,
    CalibrationOutcome,
    CalibrationQuality,
    CalibrationReport,
    Calibrator,
    MIN_GROUPS,
    MIN_NEGATIVES,
    MIN_POSITIVES,
    PlattParameters,
    ReliabilityBin,
    SupportRecord,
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
    PackageError,
    SplitLeakageError,
    TrainingError,
    ValidationError,
)
from .exclusions import EXCLUSION_REASONS, empty_exclusion_counts, validate_evaluation_inputs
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
from .pilot_package import PilotPackageResolver
from .scoring import LinearScorer, ScoringArtifact
from .selection import compare_candidates
from .smoke import chunk_scalars, run_encoder_smoke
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
    "EXCLUSION_REASONS",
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
    "MIN_GROUPS",
    "MIN_NEGATIVES",
    "MIN_POSITIVES",
    "MediaType",
    "MetricEstimate",
    "ModelError",
    "ModelEvaluator",
    "PackageError",
    "PilotPackageResolver",
    "PlattParameters",
    "REQUIRED_ABLATION_FAMILIES",
    "ReliabilityBin",
    "Scorer",
    "ScoringArtifact",
    "Split",
    "SplitLeakageError",
    "SupportRecord",
    "Trainer",
    "TrainingConfig",
    "TrainingError",
    "ValidationError",
    "ablation_config_name",
    "compare_candidates",
    "cosine_similarity",
    "chunk_scalars",
    "run_encoder_smoke",
    "extract_pair_features",
    "fit_calibrator",
    "load_encoder",
    "simple_encoder",
    "empty_exclusion_counts",
    "validate_evaluation_inputs",
    "verify_frozen_package",
]
