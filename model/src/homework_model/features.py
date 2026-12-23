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
from dataclasses import dataclass

from .boundary import Chunk, Embedding, Encoder, EncodingResult, MediaType
from .encoders import cosine_similarity
from .errors import ArtifactError, FeatureError, ValidationError

__all__ = [
    "FEATURE_NAMES",
    "PairFeatureInput",
    "extract_pair_features",
    "extract_pair_features_batch",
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
_MAX_CHUNK_BATCH = 16


@dataclass(frozen=True, slots=True)
class PairFeatureInput:
    """One typed pair request for ordered, multi-pair feature extraction.

    Sides are ordered by ascending opaque submission IDs before encoding.
    Optional cohort evidence belongs only to this input; the batch never
    shares similarity values or peer references between pairs.
    """

    left_submission_id: str
    left_text: str
    right_submission_id: str
    right_text: str
    media_type: MediaType | str = MediaType.TEXT
    cohort_reference: Sequence[float] | None = None
    cohort_similarity: float | None = None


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


def _resolve_media_type(media_type: MediaType | str) -> MediaType:
    try:
        return media_type if isinstance(media_type, MediaType) else MediaType(str(media_type))
    except ValueError as exc:
        raise ValidationError("media_type must be text, code, or mixed", code="invalid_media_type") from exc


def _features_from_embeddings(
    left_normalized: str,
    right_normalized: str,
    left_chunks: Sequence[Chunk],
    right_chunks: Sequence[Chunk],
    left_embeddings: Sequence[Embedding],
    right_embeddings: Sequence[Embedding],
    *,
    cohort_reference: Sequence[float] | None,
    cohort_similarity: float | None,
) -> dict[str, float]:
    """Assemble one pair's features solely from that pair's own vectors."""
    similarities = [[cosine_similarity(l.vector, r.vector) for r in right_embeddings] for l in left_embeddings]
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


def extract_pair_features(
    encoder: Encoder,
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
    media = _resolve_media_type(media_type)

    left_normalized = normalize_for_features(left_text)
    right_normalized = normalize_for_features(right_text)
    if not left_normalized or not right_normalized:
        raise FeatureError("normalized content is required for feature computation", code="required_signal_unavailable")
    left_chunks = _chunks_for_text(left_normalized, "left", media)
    right_chunks = _chunks_for_text(right_normalized, "right", media)
    left_encoded = encoder.encode(left_chunks).embeddings
    right_encoded = encoder.encode(right_chunks).embeddings
    return _features_from_embeddings(
        left_normalized,
        right_normalized,
        left_chunks,
        right_chunks,
        left_encoded,
        right_encoded,
        cohort_reference=cohort_reference,
        cohort_similarity=cohort_similarity,
    )


@dataclass(frozen=True, slots=True)
class _PreparedPair:
    normalized: tuple[str, str]
    chunks: tuple[list[Chunk], list[Chunk]]
    cohort_reference: Sequence[float] | None
    cohort_similarity: float | None


def _validated_batch_result(
    result: object,
    batch: Sequence[Chunk],
    expected_provenance: tuple[str, str],
) -> tuple[tuple[str, str], tuple[Embedding, ...]]:
    """Reject misaligned or non-finite batch output before scattering it."""
    if not isinstance(result, EncodingResult):
        raise ArtifactError("encoder returned an invalid batch result", code="invalid_feature_encoder_result")
    if not isinstance(result.artifact_id, str) or not result.artifact_id or not isinstance(result.artifact_sha256, str):
        raise ArtifactError("encoder batch provenance is invalid", code="invalid_feature_encoder_provenance")
    observed = (result.artifact_id, result.artifact_sha256)
    if observed != expected_provenance:
        raise ArtifactError("encoder batch provenance differs from the encoder artifact", code="invalid_feature_encoder_provenance")
    if len(result.embeddings) != len(batch):
        raise ArtifactError("encoder batch output length differs from input", code="invalid_feature_encoder_result")
    for chunk, embedding in zip(batch, result.embeddings, strict=True):
        if not isinstance(embedding, Embedding) or embedding.chunk_id != chunk.chunk_id:
            raise ArtifactError("encoder batch output order or chunk ID changed", code="invalid_feature_encoder_result")
        if not isinstance(embedding.vector, tuple) or not embedding.vector:
            raise ArtifactError("encoder batch vector is invalid", code="invalid_feature_encoder_result")
        if any(
            not isinstance(component, (int, float)) or isinstance(component, bool) or not math.isfinite(component)
            for component in embedding.vector
        ):
            raise ArtifactError("encoder batch vector is not finite", code="invalid_feature_encoder_result")
    return observed, tuple(result.embeddings)


def extract_pair_features_batch(
    encoder: Encoder,
    pairs: Sequence[PairFeatureInput],
    *,
    batch_size: int = _MAX_CHUNK_BATCH,
) -> tuple[dict[str, float], ...]:
    """Extract features for ordered pairs using shared across-pair chunk batches.

    Eligible pair sides are ordered by ascending submission ID. Their chunks
    are flattened in input-pair order (left side then right side) with
    pair-scoped, globally unique IDs and sent to ``encoder.encode`` in batches
    of at most 16 chunks (or the smaller explicit ``batch_size``). Returned
    vectors are scattered back by position to their originating pair. Each
    pair's five features are computed from that pair alone; no vectors,
    features, cohort evidence, ordering state, or results are shared between
    pairs. The method does not deduplicate equal texts. One invalid or
    unavailable required signal fails the call with a typed error and no
    partial results. An empty input returns an empty tuple without encoding.

    This composes the existing encoder boundary and fixed features only. It
    adds no cross-pair attention, does not establish real-data effectiveness,
    and is not itself an inference-cost measurement or a formal selection.
    """
    if isinstance(pairs, (str, bytes, bytearray)) or not isinstance(pairs, Sequence):
        raise ValidationError("pairs must be an ordered sequence of PairFeatureInput", code="invalid_feature_batch")
    if not isinstance(batch_size, int) or isinstance(batch_size, bool) or not 1 <= batch_size <= _MAX_CHUNK_BATCH:
        raise ValidationError("batch_size must be an integer in [1, 16]", code="invalid_feature_batch")
    if any(not isinstance(pair, PairFeatureInput) for pair in pairs):
        raise ValidationError("every batch item must be a PairFeatureInput", code="invalid_feature_batch")
    expected_provenance = (
        getattr(encoder, "artifact_id", None),
        getattr(encoder, "artifact_sha256", None),
    )
    if (
        not isinstance(expected_provenance[0], str)
        or not expected_provenance[0]
        or not isinstance(expected_provenance[1], str)
        or not expected_provenance[1]
    ):
        raise ArtifactError("encoder does not expose declared artifact provenance", code="invalid_feature_encoder_provenance")
    prepared: list[_PreparedPair] = []
    for pair in pairs:
        ordered_left, ordered_right = order_pair_texts_by_submission_id(
            pair.left_submission_id, pair.left_text, pair.right_submission_id, pair.right_text
        )
        media = _resolve_media_type(pair.media_type)
        left_normalized = normalize_for_features(ordered_left)
        right_normalized = normalize_for_features(ordered_right)
        if not left_normalized or not right_normalized:
            raise FeatureError(
                "normalized content is required for feature computation", code="required_signal_unavailable"
            )
        prepared.append(
            _PreparedPair(
                normalized=(left_normalized, right_normalized),
                chunks=(
                    _chunks_for_text(left_normalized, "left", media),
                    _chunks_for_text(right_normalized, "right", media),
                ),
                cohort_reference=pair.cohort_reference,
                cohort_similarity=pair.cohort_similarity,
            )
        )
    if not prepared:
        return ()

    flattened: list[Chunk] = []
    routes: list[tuple[int, int]] = []
    for pair_index, item in enumerate(prepared):
        for side_index, side_chunks in enumerate(item.chunks):
            for chunk in side_chunks:
                # The same local chunk IDs repeat on every pair. Scoping makes
                # the shared encoder input valid and preserves routing exactly.
                flattened.append(
                    Chunk(
                        chunk_id=f"pair-{pair_index:06d}-{chunk.chunk_id}",
                        text=chunk.text,
                        media_type=chunk.media_type,
                    )
                )
                routes.append((pair_index, side_index))

    vectors: list[list[list[Embedding]]] = [[[], []] for _ in prepared]
    for start in range(0, len(flattened), batch_size):
        batch = flattened[start : start + batch_size]
        observed, embeddings = _validated_batch_result(encoder.encode(batch), batch, expected_provenance)
        for (pair_index, side_index), embedding in zip(routes[start : start + batch_size], embeddings, strict=True):
            vectors[pair_index][side_index].append(embedding)

    results: list[dict[str, float]] = []
    for item, pair_vectors in zip(prepared, vectors, strict=True):
        results.append(
            _features_from_embeddings(
                item.normalized[0],
                item.normalized[1],
                item.chunks[0],
                item.chunks[1],
                pair_vectors[0],
                pair_vectors[1],
                cohort_reference=item.cohort_reference,
                cohort_similarity=item.cohort_similarity,
            )
        )
    return tuple(results)


def extract_pair_features_for_submissions(
    encoder: Encoder,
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
