"""Fixed symmetric content-derived scoring features (REQ-029, REQ-044, REQ-066).

The approved normalized view is NFKC, full default Unicode casefold, then
Unicode whitespace collapse/trim. Content is chunked into fixed 256-Unicode-
scalar windows with 64-scalar overlap stopping at end of content. The five
features are symmetric in the pair of texts; callers order sides by ascending
submission ID before invoking this content-only computation.
"""

from __future__ import annotations

import math
import statistics
import unicodedata
from collections.abc import Sequence

from .boundary import Chunk, MediaType
from .encoders import HashingEncoder, cosine_similarity
from .errors import FeatureError, ValidationError

__all__ = [
    "FEATURE_NAMES",
    "extract_pair_features",
    "extract_pair_features_for_submissions",
    "normalize_for_features",
    "order_pair_texts_by_submission_id",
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
_MIN_RUN = 5
_MIN_COHORT_PEERS = 10


def normalize_for_features(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def order_pair_texts_by_submission_id(
    left_submission_id: str,
    left_text: str,
    right_submission_id: str,
    right_text: str,
) -> tuple[str, str]:
    """Order the two texts by ascending opaque submission ID only.

    IDs order content before feature computation and never enter features.
    """
    for submission_id in (left_submission_id, right_submission_id):
        if not isinstance(submission_id, str) or not submission_id:
            raise ValidationError(
                "submission IDs must be non-empty strings", code="invalid_submission_id"
            )
    if not isinstance(left_text, str) or not isinstance(right_text, str):
        raise ValidationError("pair texts must be strings", code="invalid_text")
    if left_submission_id <= right_submission_id:
        return left_text, right_text
    return right_text, left_text


def _chunks_for_text(normalized: str, side: str, media_type: MediaType) -> list[Chunk]:
    step = _CHUNK_SCALARS - _CHUNK_OVERLAP
    if not normalized:
        return []
    chunks: list[Chunk] = []
    index = 0
    start = 0
    while start < len(normalized):
        end = min(start + _CHUNK_SCALARS, len(normalized))
        chunks.append(
            Chunk(chunk_id=f"{side}-chunk-{index:04d}", text=normalized[start:end], media_type=media_type)
        )
        if end == len(normalized):
            break
        start += step
        index += 1
    return chunks


def _char5_grams(text: str) -> set[str]:
    compact = "".join(text.split())
    return {compact[i : i + 5] for i in range(max(len(compact) - 4, 0))}


def _max_char5_jaccard(left_chunks: Sequence[Chunk], right_chunks: Sequence[Chunk]) -> float:
    left_grams = [_char5_grams(chunk.text) for chunk in left_chunks]
    right_grams = [_char5_grams(chunk.text) for chunk in right_chunks]
    best = 0.0
    for left in left_grams:
        for right in right_grams:
            union = left | right
            if not union:
                continue
            score = len(left & right) / len(union)
            if score > best:
                best = score
    return best


def _bilateral_min_coverage(left_normalized: str, right_normalized: str) -> float:
    left = "".join(left_normalized.split())
    right = "".join(right_normalized.split())
    if not left or not right:
        raise FeatureError("normalized content is empty", code="required_signal_unavailable")
    if len(left) < _MIN_RUN or len(right) < _MIN_RUN:
        return 0.0
    left_grams = {left[index : index + _MIN_RUN] for index in range(len(left) - _MIN_RUN + 1)}
    right_grams = {right[index : index + _MIN_RUN] for index in range(len(right) - _MIN_RUN + 1)}
    covered_left = [False] * len(left)
    for index in range(len(left) - _MIN_RUN + 1):
        if left[index : index + _MIN_RUN] in right_grams:
            for offset in range(_MIN_RUN):
                covered_left[index + offset] = True
    covered_right = [False] * len(right)
    for index in range(len(right) - _MIN_RUN + 1):
        if right[index : index + _MIN_RUN] in left_grams:
            for offset in range(_MIN_RUN):
                covered_right[index + offset] = True
    left_coverage = sum(covered_left) / len(left)
    right_coverage = sum(covered_right) / len(right)
    return min(left_coverage, right_coverage)


def _robust_anomaly(value: float, reference: Sequence[float] | None) -> float | None:
    if reference is None:
        return None
    numbers = [float(item) for item in reference]
    if len(numbers) < _MIN_COHORT_PEERS or any(not math.isfinite(item) for item in numbers):
        return None
    median = statistics.median(numbers)
    mad = statistics.median([abs(item - median) for item in numbers])
    if mad == 0.0:
        return None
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

    Unavailable non-anomaly signals (empty normalized content, undefined
    coverage/lexical/cosine) raise ``FeatureError`` with code
    ``required_signal_unavailable`` and produce no score. An unavailable
    cohort anomaly is represented only as ``robust_cohort_anomaly=0`` with
    ``missingness_flag=1``.
    """
    if not isinstance(left_text, str) or not isinstance(right_text, str):
        raise ValidationError("pair texts must be strings", code="invalid_text")
    try:
        media = media_type if isinstance(media_type, MediaType) else MediaType(str(media_type))
    except ValueError as exc:
        raise ValidationError("media_type must be text, code, or mixed", code="invalid_media_type") from exc

    left_normalized = normalize_for_features(left_text)
    right_normalized = normalize_for_features(right_text)
    if not left_normalized or not right_normalized:
        raise FeatureError("normalized content is required for feature computation", code="required_signal_unavailable")
    left_chunks = _chunks_for_text(left_normalized, "left", media)
    right_chunks = _chunks_for_text(right_normalized, "right", media)
    left_encoded = encoder.encode(left_chunks).embeddings
    right_encoded = encoder.encode(right_chunks).embeddings
    similarities = [[cosine_similarity(l.vector, r.vector) for r in right_encoded] for l in left_encoded]
    max_cosine = max((value for row in similarities for value in row), default=0.0)
    max_char5 = _max_char5_jaccard(left_chunks, right_chunks)
    bilateral_coverage = _bilateral_min_coverage(left_normalized, right_normalized)

    similarity_for_cohort = max_cosine if cohort_similarity is None else float(cohort_similarity)
    anomaly = _robust_anomaly(similarity_for_cohort, cohort_reference)
    if anomaly is None:
        anomaly_value = 0.0
        missingness = 1.0
    else:
        anomaly_value = float(anomaly)
        missingness = 0.0
    return {
        "bilateral_min_coverage": float(bilateral_coverage),
        "max_char5_jaccard": float(max_char5),
        "max_cosine": float(max_cosine),
        "robust_cohort_anomaly": anomaly_value,
        "missingness_flag": missingness,
    }


def extract_pair_features_for_submissions(
    encoder: HashingEncoder,
    left_submission_id: str,
    left_text: str,
    right_submission_id: str,
    right_text: str,
    *,
    media_type: MediaType | str = MediaType.TEXT,
    cohort_reference: Sequence[float] | None = None,
    cohort_similarity: float | None = None,
) -> dict[str, float]:
    """Order pair sides by ascending submission ID, then extract features."""
    ordered_left, ordered_right = order_pair_texts_by_submission_id(
        left_submission_id, left_text, right_submission_id, right_text
    )
    return extract_pair_features(
        encoder,
        ordered_left,
        ordered_right,
        media_type=media_type,
        cohort_reference=cohort_reference,
        cohort_similarity=cohort_similarity,
    )
