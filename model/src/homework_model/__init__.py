"""Public typed interface for the homework model subproject."""

from __future__ import annotations

from .boundary import Chunk, Embedding, Encoder, EncodingResult, MediaType, Scorer
from .dataset import (
    CompanionMetadata,
    CompanionMetadataMap,
    DatasetExample,
    HardNegativeClass,
    Label,
    Split,
)
from .evaluation import Evaluator
from .training import Trainer

__all__ = [
    "Chunk",
    "CompanionMetadata",
    "CompanionMetadataMap",
    "DatasetExample",
    "Embedding",
    "Encoder",
    "EncodingResult",
    "Evaluator",
    "HardNegativeClass",
    "Label",
    "MediaType",
    "Scorer",
    "Split",
    "Trainer",
]
