"""Fixed symmetric content-derived scoring features (REQ-029, REQ-044, REQ-066).

Feature set: bilateral minimum matched coverage, maximum char 5-gram Jaccard,
maximum embedding cosine, robust cohort anomaly, and a missingness flag.
Unavailable values are represented by the missingness flag, never silently
imputed. Identifiers are chunk labels only and never enter the features.
"""

from __future__ import annotations

import math
import statistics
import unicodedata
from collections.abc import Sequence

from .boundary import Chunk, MediaType
from .encoders import HashingEncoder, cosine_similarity
from .errors import ValidationError

__all__ = [
    "FEATURE_NAMES",
    "extract_pair_features",
    "normalize_for_features",
]

FEATURE_NAMES: tuple[str, ...] = (
    "bilateral_min_coverage",
    "max_char5_jaccard",
    "max_cosine",
    "robust_cohort_anomaly",
    "missingness_flag",
)

_CHUNK_SCALARS = 256
_CHUNK_OVERLAP = 64
_COVERAGE_MATCH_THRESHOLD = 0.5
_MIN_COHORT_PEERS = 10


def normalize_for_features(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def _chunks_for_text(text: str, side: str, media_type: MediaType) -> list[Chunk]:
    """Split text into deterministic 256-scalar chunks with 64-scalar overlap."""
    text = text if text else ""
    if not text:
        return [Chunk(chunk_id=f"{side}-chunk-0000", text="", media_type=media_type)]
    step = _CHUNK_SCALARS - _CHUNK_OVERLAP
    chunks: list[Chunk] = []
    index = 0
    start = 0
    while start < len(text):
        end = min(start + _CHUNK_SCALARS, len(text))
        chunks.append(
            Chunk(chunk_id=f"{side}-chunk-{index:04d}", text=text[start:end], media_type=media_type)
        )
        if end == len(text):
            break
        start += step
        index += 1
    return chunks


def _char_jaccard(left: str, right: str, size: int = 5) -> float:
    left_text = "".join(normalize_for_features(left).split())
    right_text = "".join(normalize_for_features(right).split())
    left_grams = {left_text[i : i + size] for i in range(max(len(left_text) - size + 1, 0))}
    right_grams = {right_text[i : i + size] for i in range(max(len(right_text) - size + 1, 0))}
    union = left_grams | right_grams
    if not union:
        return 0.0
    return len(left_grams & right_grams) / len(union)


def _robust_anomaly(value: float, reference: Sequence[float] | None) -> float | None:
    if reference is None:
        return None
    numbers = [float(item) for item in reference]
    if len(numbers) < _MIN_COHORT_PEERS or any(not math.isfinite(item) for item in numbers):
        return None
    median = statistics.median(numbers)
    absolute_deviations = [abs(item - median) for item in numbers]
    mad = statistics.median(absolute_deviations)
    if mad == 0.0:
        return 0.0 if value == median else None
    return (value - median) / (1.4826 * mad)


def extract_pair_features(
    encoder: HashingEncoder,
    left_text: str,
    right_text: str,
    *,
    media_type: MediaType | str = MediaType.TEXT,
    cohort_reference: Sequence[float] | None = None,
    cohort_similarity: float | None = None,
) -> dict[str, float]:
    """Compute the fixed symmetric five-feature set for one pair of texts.

    ``cohort_reference`` supplies independent peer-pair similarities for the
    robust cohort anomaly; when it is missing or has fewer than 10 finite
    values, the anomaly value is not fabricated and ``missingness_flag`` is 1.
    """
    if not isinstance(left_text, str) or not isinstance(right_text, str):
        raise ValidationError("pair texts must be strings", code="invalid_text")
    try:
        media = media_type if isinstance(media_type, MediaType) else MediaType(str(media_type))
    except ValueError as exc:
        raise ValidationError("media_type must be text, code, or mixed", code="invalid_media_type") from exc

    left_chunks = _chunks_for_text(left_text, "left", media)
    right_chunks = _chunks_for_text(right_text, "right", media)
    if len(left_chunks) > 16 or len(right_chunks) > 16:
        # Batch contract belongs to core; feature extraction still handles all chunks.
        pass
    left_encoded = encoder.encode(left_chunks).embeddings
    right_encoded = encoder.encode(right_chunks).embeddings
    similarities = [[cosine_similarity(l.vector, r.vector) for r in right_encoded] for l in left_encoded]
    max_cosine = max((value for row in similarities for value in row), default=0.0)
    left_coverage = (
        sum(1 for row in similarities if max(row, default=0.0) >= _COVERAGE_MATCH_THRESHOLD)
        / len(similarities)
    )
    right_coverage = (
        sum(
            1
            for column in range(len(right_encoded))
            if max((row[column] for row in similarities), default=0.0) >= _COVERAGE_MATCH_THRESHOLD
        )
        / len(right_encoded)
    )
    bilateral_min_coverage = min(left_coverage, right_coverage)
    lexical = _char_jaccard(left_text, right_text)

    missingness = 0.0
    if not normalize_for_features(left_text) or not normalize_for_features(right_text):
        missingness = 1.0
        anomaly = 0.0
    else:
        similarity_for_cohort = max_cosine if cohort_similarity is None else float(cohort_similarity)
        computed_anomaly = _robust_anomaly(similarity_for_cohort, cohort_reference)
        if computed_anomaly is None:
            missingness = 1.0
            anomaly = 0.0
        else:
            anomaly = float(computed_anomaly)
    return {
        "bilateral_min_coverage": float(bilateral_min_coverage),
        "max_char5_jaccard": float(lexical),
        "max_cosine": float(max_cosine),
        "robust_cohort_anomaly": float(anomaly),
        "missingness_flag": float(missingness),
    }
