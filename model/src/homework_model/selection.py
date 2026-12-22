"""Deterministic train-split candidate comparison (REQ-044, M1/M3 selection input)."""

from __future__ import annotations

import difflib
import hashlib
import math
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import debug as _debug
from .dataset import DatasetExample, Label, Split
from .encoders import HashingEncoder, simple_encoder
from .evaluation import EvaluationConfig, EvaluationContext, ModelEvaluator
from .features import (
    extract_pair_features,
    normalize_for_features,
    order_pair_texts_by_submission_id,
)

__all__ = ["compare_candidates"]

_SCHEMA = "homework-model.candidate-comparison/1"
SELECTION_RULE = (
    "highest train-split average_precision for the synthetic structural comparison; "
    "an average_precision tie remains unresolved without valid comparable frozen "
    "matched inference-cost evidence; no proxy metric or candidate ID breaks a tie"
)


@dataclass(frozen=True, slots=True)
class _Candidate:
    name: str
    kind: str
    description: str
    vector_dimension: int | None
    artifact_id: str | None
    artifact_sha256: str | None
    score_texts: Callable[[str, str, str], float]


def _exact_hash_score(left: str, right: str, media_type: str) -> float:
    del media_type
    return 1.0 if hashlib.sha256(left.encode("utf-8")).hexdigest() == hashlib.sha256(right.encode("utf-8")).hexdigest() else 0.0


def _lexical_fuzzy_score(left: str, right: str, media_type: str) -> float:
    del media_type
    return difflib.SequenceMatcher(
        None, normalize_for_features(left), normalize_for_features(right), autojunk=False
    ).ratio()


def _feature_score(encoder: HashingEncoder, feature_name: str) -> Callable[[str, str, str], float]:
    def score(left: str, right: str, media_type: str) -> float:
        features = extract_pair_features(encoder, left, right, media_type=media_type)
        return float(features[feature_name])

    return score


def _candidates(artifact_dir: str | Path | None) -> tuple[list[_Candidate], dict[str, Any]]:
    encoder, _scorer, _calibrator, manifest = _debug.load_frozen_bundle(artifact_dir)
    stub = simple_encoder()
    return (
        [
            _Candidate(
                name="exact_hash_baseline",
                kind="baseline",
                description="exact raw UTF-8 SHA-256 equality baseline (1.0 equal, 0.0 otherwise)",
                vector_dimension=None,
                artifact_id=None,
                artifact_sha256=None,
                score_texts=_exact_hash_score,
            ),
            _Candidate(
                name="lexical_fuzzy_baseline",
                kind="baseline",
                description="difflib.SequenceMatcher ratio over NFKC-casefold-whitespace normalized text",
                vector_dimension=None,
                artifact_id=None,
                artifact_sha256=None,
                score_texts=_lexical_fuzzy_score,
            ),
            _Candidate(
                name="stub_simple_hashing_encoder",
                kind="encoder",
                description="pinned simple/stub hashing encoder, whole-document embedding cosine",
                vector_dimension=stub.artifact.dimension,
                artifact_id=stub.artifact_id,
                artifact_sha256=stub.artifact_sha256,
                score_texts=_feature_score(stub, "max_cosine"),
            ),
            _Candidate(
                name="hashed_ngram_shared_encoder",
                kind="encoder",
                description="frozen offline hashed n-gram shared encoder, whole-document embedding cosine",
                vector_dimension=encoder.artifact.dimension,
                artifact_id=encoder.artifact_id,
                artifact_sha256=encoder.artifact_sha256,
                score_texts=_feature_score(encoder, "max_cosine"),
            ),
            _Candidate(
                name="hashed_ngram_chunked_encoder",
                kind="encoder",
                description="frozen offline hashed n-gram shared encoder, maximum chunk-pair cosine",
                vector_dimension=encoder.artifact.dimension,
                artifact_id=encoder.artifact_id,
                artifact_sha256=encoder.artifact_sha256,
                score_texts=_feature_score(encoder, "max_cosine"),
            ),
        ],
        manifest,
    )


def _pair_media_type(fixture: Mapping[str, Any], example: DatasetExample) -> str:
    submissions = fixture["submissions"]
    left_type = str(submissions[example.left_id]["media_type"])
    right_type = str(submissions[example.right_id]["media_type"])
    return left_type if left_type == right_type else "mixed"


def _select_by_average_precision(results: list[dict[str, Any]]) -> tuple[str | None, str]:
    """Return a unique synthetic AP leader or an unresolved status.

    This local fixture comparison has no inner-validation partition or frozen
    matched inference-cost measurements. It therefore never breaks an AP tie,
    and never derives a tie-break from recall, precision, vector dimension,
    candidate name, or another proxy.
    """
    available: list[tuple[str, float]] = []
    for item in results:
        metric = item.get("metrics", {}).get("average_precision", {})
        value = metric.get("value") if isinstance(metric, Mapping) else None
        if (
            item.get("status") == "ok"
            and isinstance(value, (int, float))
            and not isinstance(value, bool)
            and math.isfinite(float(value))
        ):
            available.append((str(item["name"]), float(value)))
    if not available:
        return None, "average_precision_unavailable"
    highest = max(value for _, value in available)
    leaders = [name for name, value in available if value == highest]
    if len(leaders) != 1:
        return None, "average_precision_tie_unresolved"
    return leaders[0], "unique_highest_average_precision"


def compare_candidates(
    fixture: Mapping[str, Any],
    *,
    artifact_dir: str | Path | None = None,
    config: EvaluationConfig | None = None,
) -> dict[str, Any]:
    """Compare candidate encoders and baselines on the ``train`` split only.

    Calibration and test records are never read or scored: the candidate
    comparison filters the supplied fixture to ``split == train`` records and
    uses only deterministic content-derived scores. Results are synthetic
    development evidence, not a formal evaluation claim.
    """
    examples, metadata = _debug._records(fixture)
    train_examples = [
        example for example in examples if example.split == Split.TRAIN and example.label != Label.UNCERTAIN
    ]
    if not train_examples:
        raise ValueError("fixture has no train-split examples")
    submissions = fixture["submissions"]
    strata = fixture.get("strata", {})
    candidates, manifest = _candidates(artifact_dir)
    evaluation_config = config or EvaluationConfig()

    results: list[dict[str, Any]] = []
    for candidate in candidates:
        raw_scores: dict[str, float] = {}
        for example in train_examples:
            left_text = str(submissions[example.left_id]["text"])
            right_text = str(submissions[example.right_id]["text"])
            left_text, right_text = order_pair_texts_by_submission_id(
                example.left_id, left_text, example.right_id, right_text
            )
            raw_scores[example.example_id] = float(
                candidate.score_texts(left_text, right_text, _pair_media_type(fixture, example))
            )
        context = EvaluationContext(
            raw_scores=raw_scores,
            strata={example.example_id: strata.get(example.example_id, {}) for example in train_examples},
        )
        evaluator = ModelEvaluator(
            context=context,
            config=evaluation_config,
            provenance={
                "fixture_id": str(fixture.get("fixture_id", "")),
                "candidate_name": candidate.name,
                "comparison_split": "train",
            },
        )
        report = evaluator.evaluate(train_examples, {example.example_id: metadata[example.example_id] for example in train_examples})
        metrics = {
            name: {
                "value": estimate.value,
                "ci_low": estimate.ci_low,
                "ci_high": estimate.ci_high,
                "n": estimate.n,
                "status": estimate.status,
            }
            for name, estimate in report.metrics.items()
        }
        results.append(
            {
                "name": candidate.name,
                "kind": candidate.kind,
                "description": candidate.description,
                "vector_dimension": candidate.vector_dimension,
                "artifact_id": candidate.artifact_id,
                "artifact_sha256": candidate.artifact_sha256,
                "metrics": metrics,
                "compute_cost": {
                    "pairs_scored": len(train_examples),
                    "vector_dimension": candidate.vector_dimension,
                    "bootstrap_resamples": evaluation_config.bootstrap_resamples,
                },
                "status": "ok",
            }
        )

    selected_candidate, selection_status = _select_by_average_precision(results)
    return {
        "schema": _SCHEMA,
        "fixture_id": fixture.get("fixture_id"),
        "synthetic": bool(fixture.get("synthetic", False)),
        "split": "train",
        "selection_rule": SELECTION_RULE,
        "evaluation_config": {
            "bootstrap_resamples": evaluation_config.bootstrap_resamples,
            "bootstrap_seed": evaluation_config.bootstrap_seed,
            "review_budget_k": evaluation_config.review_budget_k,
            "review_capacity": evaluation_config.review_capacity,
            "fixed_precision": evaluation_config.fixed_precision,
        },
        "candidates": results,
        "selected_candidate": selected_candidate,
        "selection_status": selection_status,
        "manifest_fixture_id": manifest.get("fixture_id"),
        "notes": [
            "synthetic structural ordering only; not an M3 model-selection decision or authorized real-data claim",
            "calibration and test-split records are excluded from candidate comparison",
            "AP ties are not resolved: no matched frozen inference-cost measurements exist for this fixture",
            "optional Qwen3-Embedding-0.6B and + LoRA experiments are not run",
        ],
    }
