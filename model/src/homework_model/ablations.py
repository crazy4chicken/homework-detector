"""Deterministic content-only REQ-043 ablation scorers.

These functions produce raw score maps for the registered ablation families
that can be computed from locked-split content alone. Missing/cohort-dependent
families remain reported in ``ablation_matrix_missing`` until B/Lead supplies
their frozen peer context.
"""

from __future__ import annotations

import difflib
import math
import unicodedata
from collections.abc import Callable, Mapping, Sequence

from ._canonical import sha256_hex
from .boundary import Chunk, MediaType
from .dataset import DatasetExample
from .encoders import HashingEncoder, cosine_similarity
from .features import (
    extract_pair_features,
    extract_pair_features_for_submissions,
    normalize_for_features,
)
from .scoring import LinearScorer

__all__ = ["content_only_ablation_scores"]

Resolver = Callable[[str], bytes]


def _normalize_alternate(text: str) -> str:
    # Same pipeline as the approved default view, without case folding.
    return " ".join(unicodedata.normalize("NFKC", text).split())


def _chunks(text: str, size: int, overlap: int, *, side: str, casefold: bool = True) -> list[Chunk]:
    normalized = normalize_for_features(text) if casefold else _normalize_alternate(text)
    step = size - overlap
    if step <= 0:
        raise ValueError("chunk overlap must be smaller than chunk size")
    chunks: list[Chunk] = []
    index = 0
    start = 0
    while start < len(normalized):
        end = min(start + size, len(normalized))
        chunks.append(
            Chunk(chunk_id=f"{side}-{index:04d}", text=normalized[start:end], media_type=MediaType.TEXT)
        )
        if end == len(normalized):
            break
        start += step
        index += 1
    return chunks


def _chunk_similarity(
    encoder: HashingEncoder,
    left: str,
    right: str,
    *,
    size: int = 256,
    overlap: int = 64,
    casefold: bool = True,
) -> float:
    left_chunks = _chunks(left, size, overlap, side="left", casefold=casefold)
    right_chunks = _chunks(right, size, overlap, side="right", casefold=casefold)
    if not left_chunks or not right_chunks:
        return 0.0
    left_vectors = encoder.encode(left_chunks).embeddings
    right_vectors = encoder.encode(right_chunks).embeddings
    return max(
        cosine_similarity(l.vector, r.vector)
        for l in left_vectors
        for r in right_vectors
    )


def _whole_document_cosine(encoder: HashingEncoder, left: str, right: str) -> float:
    normalized_left = normalize_for_features(left)
    normalized_right = normalize_for_features(right)
    if not normalized_left or not normalized_right:
        return 0.0
    left_chunk = [Chunk("left-whole", normalized_left, MediaType.TEXT)]
    right_chunk = [Chunk("right-whole", normalized_right, MediaType.TEXT)]
    left_vector = encoder.encode(left_chunk).embeddings[0].vector
    right_vector = encoder.encode(right_chunk).embeddings[0].vector
    return cosine_similarity(left_vector, right_vector)


def _bilateral_coverage(left: str, right: str) -> float:
    left_compact = "".join(normalize_for_features(left).split())
    right_compact = "".join(normalize_for_features(right).split())
    if len(left_compact) < 5 or len(right_compact) < 5:
        return 0.0
    left_grams = {left_compact[i : i + 5] for i in range(len(left_compact) - 4)}
    right_grams = {right_compact[i : i + 5] for i in range(len(right_compact) - 4)}
    covered_left_flags = [False] * len(left_compact)
    for i in range(len(left_compact) - 4):
        if left_compact[i : i + 5] in right_grams:
            for offset in range(5):
                covered_left_flags[i + offset] = True
    covered_right_flags = [False] * len(right_compact)
    for i in range(len(right_compact) - 4):
        if right_compact[i : i + 5] in left_grams:
            for offset in range(5):
                covered_right_flags[i + offset] = True
    covered_left = sum(covered_left_flags)
    covered_right = sum(covered_right_flags)
    return min(covered_left / len(left_compact), covered_right / len(right_compact))


def content_only_ablation_scores(
    examples: Sequence[DatasetExample],
    resolver: Resolver,
    encoder: HashingEncoder,
    *,
    scorer: LinearScorer | None = None,
    cohort_references: Mapping[str, Sequence[float]] | None = None,
    candidate_evaluated_ids: frozenset[str] | None = None,
    calibrator: object | None = None,
    small_cohort_example_ids: frozenset[str] | None = None,
    small_cohort_safe_scores: Mapping[str, float] | None = None,
) -> dict[str, dict[str, float]]:
    """Return score maps for content-only registered ablation configs.

    The caller must supply the same locked-split examples and authorized content
    resolver used for the primary evaluation. No labels are read here.
    """
    by_example: list[tuple[DatasetExample, bytes, bytes]] = []
    for example in examples:
        left = resolver(example.left_id)
        right = resolver(example.right_id)
        if not isinstance(left, (bytes, bytearray)) or not isinstance(right, (bytes, bytearray)):
            raise TypeError("ablation resolver must return bytes")
        by_example.append((example, bytes(left), bytes(right)))

    exact: dict[str, float] = {}
    lexical: dict[str, float] = {}
    whole: dict[str, float] = {}
    chunked: dict[str, float] = {}
    norm_default: dict[str, float] = {}
    norm_alternate: dict[str, float] = {}
    small: dict[str, float] = {}
    large_overlap: dict[str, float] = {}
    coverage: dict[str, float] = {}
    for example, left_bytes, right_bytes in by_example:
        left = left_bytes.decode("utf-8")
        right = right_bytes.decode("utf-8")
        eid = example.example_id
        exact[eid] = 1.0 if sha256_hex(left_bytes) == sha256_hex(right_bytes) else 0.0
        lexical[eid] = difflib.SequenceMatcher(
            None, normalize_for_features(left), normalize_for_features(right), autojunk=False
        ).ratio()
        whole[eid] = _whole_document_cosine(encoder, left, right)
        chunked[eid] = _chunk_similarity(encoder, left, right)
        norm_default[eid] = chunked[eid]
        norm_alternate[eid] = _chunk_similarity(encoder, left, right, casefold=False)
        small[eid] = _chunk_similarity(encoder, left, right, size=128, overlap=32)
        large_overlap[eid] = _chunk_similarity(encoder, left, right, size=256, overlap=128)
        coverage[eid] = _bilateral_coverage(left, right)
    result = {
        "exact_hash_baseline:default": exact,
        "lexical_fuzzy_baseline:default": lexical,
        "whole_document_pooling:default": whole,
        "chunked_shared_encoder:default": chunked,
        "normalization_view_variants:default": norm_default,
        "normalization_view_variants:alternate": norm_alternate,
        "chunk_size_overlap_variants:small": small,
        "chunk_size_overlap_variants:large_overlap": large_overlap,
        "aggregation:top_1": dict(chunked),
        "aggregation:coverage_top_k": coverage,
    }
    if scorer is not None:
        cohort_off: dict[str, float] = {}
        cohort_on: dict[str, float] | None = {}
        for example, left_bytes, right_bytes in by_example:
            left = left_bytes.decode("utf-8")
            right = right_bytes.decode("utf-8")
            eid = example.example_id
            features = extract_pair_features_for_submissions(
                encoder, example.left_id, left, example.right_id, right
            )
            features["robust_cohort_anomaly"] = 0.0
            features["missingness_flag"] = 0.0
            cohort_off[eid] = scorer.score(features)
            if cohort_on is not None and cohort_references is not None and eid in cohort_references:
                on_features = extract_pair_features_for_submissions(
                    encoder,
                    example.left_id,
                    left,
                    example.right_id,
                    right,
                    cohort_reference=cohort_references[eid],
                )
                if on_features["missingness_flag"] == 1.0:
                    cohort_on = None
                else:
                    cohort_on[eid] = scorer.score(on_features)
            else:
                cohort_on = None
        result["cohort_normalization:off"] = cohort_off
        if cohort_on:
            result["cohort_normalization:on"] = cohort_on
    # Common-source handling: strong lexical graph edges >= 0.5; possible
    # common source is a component of >= 3 submissions with density >= 0.8.
    contents: dict[str, str] = {}
    for example, left_bytes, right_bytes in by_example:
        contents[example.left_id] = left_bytes.decode("utf-8")
        contents[example.right_id] = right_bytes.decode("utf-8")
    submission_ids = sorted(contents)
    adjacency: dict[str, set[str]] = {sid: set() for sid in submission_ids}
    for i, left_id in enumerate(submission_ids):
        for right_id in submission_ids[i + 1 :]:
            ratio = difflib.SequenceMatcher(
                None,
                normalize_for_features(contents[left_id]),
                normalize_for_features(contents[right_id]),
                autojunk=False,
            ).ratio()
            if ratio >= 0.5:
                adjacency[left_id].add(right_id)
                adjacency[right_id].add(left_id)
    seen_nodes: set[str] = set()
    possible_components: set[frozenset[str]] = set()
    for start in submission_ids:
        if start in seen_nodes:
            continue
        stack = [start]
        component: set[str] = set()
        while stack:
            node = stack.pop()
            if node in component:
                continue
            component.add(node)
            stack.extend(adjacency[node] - component)
        seen_nodes |= component
        if len(component) >= 3:
            edge_count = sum(len(adjacency[node] & component) for node in component) // 2
            density = edge_count / (len(component) * (len(component) - 1) / 2)
            if density >= 0.8:
                possible_components.add(frozenset(component))
    result["common_source_handling:off"] = dict(chunked)
    result["common_source_handling:on"] = {
        example.example_id: (
            0.0
            if any(
                example.left_id in component and example.right_id in component
                for component in possible_components
            )
            else chunked[example.example_id]
        )
        for example, _, _ in by_example
    }
    if candidate_evaluated_ids is not None:
        result["evaluation_mode:exhaustive"] = dict(chunked)
        result["evaluation_mode:candidate"] = {
            example.example_id: chunked[example.example_id]
            for example, _, _ in by_example
            if example.example_id in candidate_evaluated_ids
        }
    result["calibration:off"] = dict(chunked)
    if calibrator is not None:
        calibrated: dict[str, float] = {}
        valid = True
        for example, _, _ in by_example:
            outcome = calibrator.calibrate(chunked[example.example_id])  # type: ignore[attr-defined]
            if outcome.probability is None:
                valid = False
                break
            calibrated[example.example_id] = float(outcome.probability)
        if valid:
            result["calibration:on"] = calibrated
    if small_cohort_example_ids is not None:
        small = set(small_cohort_example_ids)
        result["small_cohort_fallback:off"] = {
            example.example_id: chunked[example.example_id]
            for example, _, _ in by_example
            if example.example_id not in small
        }
        if small_cohort_safe_scores is not None and all(eid in small_cohort_safe_scores for eid in small):
            on_map = dict(chunked)
            for eid in small:
                on_map[eid] = float(small_cohort_safe_scores[eid])
            result["small_cohort_fallback:on"] = on_map
    return result
