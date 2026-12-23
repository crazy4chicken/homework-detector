"""Standalone offline debug entry, artifact freeze, and fixture self-checks.

Run from ``model/`` with ``uv run python -m homework_model debug``. The entry
uses the same public library functions as production callers and never builds,
links, starts, or talks to a Rust component or network service.
"""

from __future__ import annotations

import argparse
import json
import os
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, normalized_text_sha256, sha256_hex
from .boundary import Chunk, MediaType
from .calibration import Calibrator, CalibrationReport, CalibrationOutcome, fit_calibrator
from .dataset import CompanionMetadata, DatasetExample, HardNegativeClass, Label, Split
from .encoders import EncoderArtifact, HashingEncoder, cosine_similarity
from .errors import ArtifactError, ModelError
from .evaluation import (
    EVALUATOR_VERSION,
    REQUIRED_ABLATION_FAMILIES,
    EvaluationConfig,
    EvaluationContext,
    EvaluationReport,
    EvidenceSpan,
    FileContentReference,
    ModelEvaluator,
)
from .features import extract_pair_features_for_submissions
from .fixture_data import FIXTURE_ID, FIXTURE_SCHEMA, TOLERANCE, build_development_fixture
from .scoring import LinearScorer
from .training import LinearTrainer, TrainingConfig

__all__ = [
    "DEFAULT_ARTIFACT_DIR",
    "DEFAULT_FIXTURE_PATH",
    "build_artifacts_from_fixture",
    "default_artifact_dir",
    "default_fixture_path",
    "freeze_and_record",
    "load_frozen_bundle",
    "main",
    "run_debug",
    "run_report",
    "write_artifacts",
]

ENCODER_ARTIFACT_ID = "homework-model-hashed-ngram-shared-encoder@1.0.0"
SCORER_ARTIFACT_ID = "homework-model-logistic-scorer@1.1.0"
CALIBRATOR_ARTIFACT_ID = "homework-model-platt-calibrator@1.1.0"
TRAINING_CONFIG = TrainingConfig(
    learning_rate=2.0,
    iterations=900,
    l2=0.001,
    artifact_id=SCORER_ARTIFACT_ID,
    version="1.1.0",
)


def _package_root() -> Path:
    return Path(__file__).resolve().parents[2]


def default_fixture_path() -> Path:
    return _package_root() / "fixtures" / "development.json"


def default_artifact_dir() -> Path:
    override = os.environ.get("HOMEWORK_MODEL_ARTIFACT_DIR")
    if override:
        return Path(override)
    return _package_root() / "artifacts"


DEFAULT_FIXTURE_PATH = default_fixture_path()
DEFAULT_ARTIFACT_DIR = default_artifact_dir()


def _encoder_artifact() -> EncoderArtifact:
    return EncoderArtifact(
        artifact_id=ENCODER_ARTIFACT_ID,
        version="1.0.0",
        dimension=64,
        token_ngram_min=1,
        token_ngram_max=2,
        char_ngram_min=3,
        char_ngram_max=5,
        hash_person="hm-shared-v1",
        normalization="nfkc-casefold-whitespace-v1",
        pooling="l2-normalized-mean",
        sublinear_tf=True,
        token_weight=1.0,
        char_weight=0.5,
    )


def _load_fixture(path: str | Path | None = None) -> dict[str, Any]:
    fixture_path = Path(path) if path is not None else default_fixture_path()
    data = json.loads(fixture_path.read_text(encoding="utf-8"))
    if data.get("schema") != FIXTURE_SCHEMA:
        raise ValueError("unsupported fixture schema")
    if data.get("synthetic") is not True:
        raise ValueError("development fixture must declare synthetic=true")
    return data


def _records(
    fixture: Mapping[str, Any],
) -> tuple[list[DatasetExample], dict[str, CompanionMetadata]]:
    examples: list[DatasetExample] = []
    metadata: dict[str, CompanionMetadata] = {}
    companion = fixture.get("companion_metadata", {})
    for item in fixture["examples"]:
        example = DatasetExample(
            example_id=str(item["example_id"]),
            left_id=str(item["left_id"]),
            right_id=str(item["right_id"]),
            label=Label(item["label"]),
            split=Split(item["split"]),
            source_group_id=str(item["source_group_id"]),
        )
        examples.append(example)
        entry = companion.get(example.example_id)
        if entry is not None:
            hard = entry.get("hard_negative_class")
            metadata[example.example_id] = CompanionMetadata(
                hard_negative_class=HardNegativeClass(hard) if hard else None,
                synthetic=bool(entry["synthetic"]),
                adjudication_id=str(entry["adjudication_id"]),
                component_id=str(entry.get("component_id", "")),
            )
    return examples, metadata


def _media_type(value: str) -> MediaType:
    return MediaType(value)


def _feature_map(
    encoder: HashingEncoder, fixture: Mapping[str, Any], examples: list[DatasetExample]
) -> dict[str, dict[str, float]]:
    submissions = fixture["submissions"]
    features: dict[str, dict[str, float]] = {}
    for example in examples:
        left = submissions[example.left_id]
        right = submissions[example.right_id]
        if left["media_type"] == right["media_type"]:
            media_type = left["media_type"]
        else:
            media_type = "mixed"
        features[example.example_id] = extract_pair_features_for_submissions(
            encoder,
            example.left_id,
            left["text"],
            example.right_id,
            right["text"],
            media_type=_media_type(media_type),
        )
    return features


class _Built:
    """Container for recomputed artifacts and their byte representations."""

    def __init__(
        self,
        encoder: HashingEncoder,
        scorer: LinearScorer,
        calibrator: Calibrator,
        report: CalibrationReport,
        manifest: dict[str, Any],
        file_bytes: dict[str, bytes],
        examples: list[DatasetExample],
        metadata: dict[str, CompanionMetadata],
        feature_map: dict[str, dict[str, float]],
        exclusions: Any | None = None,
    ) -> None:
        self.encoder = encoder
        self.scorer = scorer
        self.calibrator = calibrator
        self.report = report
        self.manifest = manifest
        self.file_bytes = file_bytes
        self.examples = examples
        self.metadata = metadata
        self.feature_map = feature_map
        self.exclusions = exclusions


def build_artifacts_from_fixture(fixture: Mapping[str, Any]) -> _Built:
    """Rebuild encoder, scorer, calibration, and manifest from the fixture."""
    encoder_artifact = _encoder_artifact()
    encoder_bytes = canonical_json(encoder_artifact.to_dict())
    encoder = HashingEncoder(encoder_artifact, sha256_hex(encoder_bytes))
    examples, metadata = _records(fixture)
    feature_map = _feature_map(encoder, fixture, examples)

    train_examples = [example for example in examples if example.split == Split.TRAIN]
    trainer = LinearTrainer(
        {example.example_id: feature_map[example.example_id] for example in train_examples},
        config=TRAINING_CONFIG,
    )
    scorer = trainer.train(train_examples)
    scorer_bytes = canonical_json(scorer.artifact.to_dict())

    calibration_examples = [example for example in examples if example.split == Split.CALIBRATION]
    calibration_scores = {
        example.example_id: scorer.score(feature_map[example.example_id])
        for example in calibration_examples
    }
    strata = fixture.get("strata", {})
    calibrator, report = fit_calibrator(
        calibration_examples,
        calibration_scores,
        strata=strata,
        calibration_parts=fixture.get("calibration_parts", {}),
        component_ids={
            example.example_id: metadata[example.example_id].component_id or ""
            for example in calibration_examples
        },
        artifact_id=CALIBRATOR_ARTIFACT_ID,
        version="1.1.0",
    )
    calibrator_bytes = canonical_json(calibrator.artifact.to_dict())

    lock_path = _package_root() / "uv.lock"
    lock_hash = normalized_text_sha256(lock_path.read_bytes()) if lock_path.is_file() else "unavailable"
    protocol_path = _package_root() / "evaluation-protocol.md"
    protocol_hash = normalized_text_sha256(protocol_path.read_bytes()) if protocol_path.is_file() else "unavailable"
    default_config = EvaluationConfig()
    manifest = {
        "schema": "homework-model.artifact-manifest/1",
        "manifest_version": "1.0.0",
        "fixture_id": fixture.get("fixture_id", FIXTURE_ID),
        "scope": "synthetic development fixture only; not a locked-test evaluation",
        "evaluator_version": EVALUATOR_VERSION,
        "artifacts": {
            "encoder": {
                "file": "encoder.json",
                "artifact_id": encoder.artifact_id,
                "sha256": encoder.artifact_sha256,
            },
            "scorer": {
                "file": "scorer.json",
                "artifact_id": scorer.artifact_id,
                "sha256": scorer.artifact_sha256,
            },
            "calibrator": {
                "file": "calibrator.json",
                "artifact_id": calibrator.artifact_id,
                "sha256": calibrator.artifact_sha256,
            },
        },
        "seeds": {"training": 0, "evaluation_bootstrap": default_config.bootstrap_seed},
        "tolerance": dict(fixture.get("tolerance", TOLERANCE)),
        "python_requires": ">=3.11",
        "parity_python": "3.12",
        "runtime": "python-stdlib-only",
        "uv_lock_sha256": lock_hash,
        "protocol_version": "1.1.0",
        "protocol_sha256": protocol_hash,
        "ablation_families": list(REQUIRED_ABLATION_FAMILIES),
        "evaluation_config": {
            "bootstrap_resamples": default_config.bootstrap_resamples,
            "bootstrap_seed": default_config.bootstrap_seed,
            "confidence_level": default_config.confidence_level,
            "review_budget_k": default_config.review_budget_k,
            "review_capacity": default_config.review_capacity,
            "fixed_precision": default_config.fixed_precision,
            "min_group_size": default_config.min_group_size,
        },
        "calibration_quality_status": report.quality.status,
        "supported_strata": list(report.supported_strata),
        "unsupported_strata": list(report.unsupported_strata),
    }
    return _Built(
        encoder=encoder,
        scorer=scorer,
        calibrator=calibrator,
        report=report,
        manifest=manifest,
        file_bytes={
            "encoder.json": encoder_bytes,
            "scorer.json": scorer_bytes,
            "calibrator.json": calibrator_bytes,
            "manifest.json": canonical_json(manifest),
        },
        examples=examples,
        metadata=metadata,
        feature_map=feature_map,
    )


def write_artifacts(built: _Built, artifact_dir: str | Path | None = None) -> Path:
    directory = Path(artifact_dir) if artifact_dir is not None else default_artifact_dir()
    directory.mkdir(parents=True, exist_ok=True)
    for name, data in built.file_bytes.items():
        (directory / name).write_bytes(data)
    return directory


def load_frozen_bundle(
    artifact_dir: str | Path | None = None,
) -> tuple[HashingEncoder, LinearScorer, Calibrator, dict[str, Any]]:
    """Load and hash-verify frozen artifacts against a typed frozen manifest.

    Malformed entries, path escapes and artifact identity mismatches are
    reported as typed ``ArtifactError`` failures rather than leaked Python
    exceptions. Binary artifact bytes are loaded only from plain filenames
    resolved inside the bundle directory.
    """
    directory = Path(artifact_dir) if artifact_dir is not None else default_artifact_dir()
    from .handoff import _load_manifest, _required_artifact_entries

    manifest = _load_manifest(directory)
    artifacts = _required_artifact_entries(manifest, directory)
    loaded: dict[str, object] = {}
    loaders = {
        "encoder": HashingEncoder.load,
        "scorer": LinearScorer.load,
        "calibrator": Calibrator.load,
    }
    for name, loader in loaders.items():
        entry = artifacts[name]
        try:
            obj = loader(directory / entry["file"], expected_sha256=entry["sha256"])
        except ArtifactError as exc:
            code = "invalid_artifact_entry" if exc.code == "artifact_error" else exc.code
            raise ArtifactError(exc.message, code=code) from exc
        if obj.artifact_id != entry["artifact_id"]:
            raise ArtifactError(
                f"{name} artifact id does not match manifest",
                code="artifact_id_mismatch",
            )
        loaded[name] = obj
    encoder = loaded["encoder"]
    scorer = loaded["scorer"]
    calibrator = loaded["calibrator"]
    return encoder, scorer, calibrator, manifest


def _evidence_spans(evidence: Mapping[str, Any]) -> tuple[dict[str, tuple[EvidenceSpan, ...]], dict[str, tuple[EvidenceSpan, ...]]]:
    def convert(items: Mapping[str, list[Mapping[str, Any]]] | None) -> dict[str, tuple[EvidenceSpan, ...]]:
        result: dict[str, tuple[EvidenceSpan, ...]] = {}
        for example_id, spans in (items or {}).items():
            result[example_id] = tuple(
                EvidenceSpan(
                    side=str(span["side"]),
                    start=int(span["start"]),
                    end=int(span["end"]),
                    content_hash=span.get("content_hash"),
                    file_id=span.get("file_id"),
                )
                for span in spans
            )
        return result

    return convert(evidence.get("gold_spans")), convert(evidence.get("predicted_spans"))


def _evaluate_test_split(
    fixture: Mapping[str, Any],
    built: _Built,
    *,
    config: EvaluationConfig | None = None,
) -> EvaluationReport:
    examples = built.examples
    metadata = built.metadata
    test_examples = [example for example in examples if example.split == Split.TEST]
    test_ids = {example.example_id for example in test_examples}
    raw_scores = {
        example.example_id: built.scorer.score(built.feature_map[example.example_id])
        for example in test_examples
        if example.label != Label.UNCERTAIN
    }
    strata = {key: value for key, value in fixture.get("strata", {}).items() if key in test_ids}
    gold, predicted = _evidence_spans(fixture.get("evidence", {}))
    submissions = fixture["submissions"]

    def resolve(ref: FileContentReference) -> bytes:
        return str(submissions[ref.file_id]["text"]).encode("utf-8")

    fully_explained = frozenset(
        example.example_id
        for example in test_examples
        if example.label in (Label.SHARED_SOURCE_NEGATIVE, Label.PERMITTED_COLLABORATION_NEGATIVE)
    )
    context = EvaluationContext(
        raw_scores=raw_scores,
        strata=strata,
        assignments=dict(fixture.get("assignments", {})),
        gold_spans={key: value for key, value in gold.items() if key in test_ids},
        predicted_spans={key: value for key, value in predicted.items() if key in test_ids},
        file_content_resolver=resolve,
        mode="exhaustive",
        fully_explained_ids=fully_explained,
    )
    evaluator = ModelEvaluator(
        scorer=built.scorer,
        calibrator=built.calibrator,
        context=context,
        config=config or EvaluationConfig(),
        provenance={
            "fixture_id": str(fixture.get("fixture_id", FIXTURE_ID)),
            "encoder_artifact_id": built.encoder.artifact_id,
            "encoder_artifact_sha256": built.encoder.artifact_sha256,
        },
    )
    subset_metadata = {example.example_id: metadata[example.example_id] for example in test_examples if example.example_id in metadata}
    return evaluator.evaluate(test_examples, subset_metadata or None)


def _evaluation_summary(report: EvaluationReport) -> dict[str, Any]:
    return {
        "n_examples": report.dataset["n_examples"],
        "average_precision": report.metrics["average_precision"].value,
        "recall_at_k": report.metrics["recall_at_k"].value,
        "precision_at_capacity": report.metrics["precision_at_capacity"].value,
        "calibration_outcomes": dict(report.calibration.get("outcome_status_counts", {})),
        "evidence_offset_hash_validity": report.evidence.get("offset_hash_validity"),
        "evidence_status": report.evidence.get("status"),
        "coverage_mode": report.coverage.get("mode"),
        "coverage_status": report.coverage.get("status"),
        "ablation_matrix_missing": list(report.ablation_matrix_missing),
    }


def _capture_error_code(callable_: Any) -> str | None:
    try:
        callable_()
    except ModelError as exc:
        return exc.code
    return None


def _error_cases(
    encoder: HashingEncoder,
    scorer: LinearScorer,
    examples: list[DatasetExample],
) -> dict[str, str | None]:
    features = {name: 0.5 for name in scorer.feature_names}
    one_missing = dict(features)
    one_missing.pop(sorted(features)[0])
    one_unknown = dict(features)
    one_unknown["unexpected_feature"] = 1.0
    one_non_finite = dict(features)
    one_non_finite[sorted(features)[0]] = float("nan")
    train_example = next(example for example in examples if example.split == Split.TRAIN)
    calibration_example = next(example for example in examples if example.split == Split.CALIBRATION)
    positive_example = next(example for example in examples if example.label == Label.COPYING_POSITIVE)
    test_example = next(
        example
        for example in examples
        if example.split == Split.TEST and example.label != Label.UNCERTAIN
    )
    evaluation_config = EvaluationConfig(bootstrap_resamples=0)

    def _missing_metadata() -> None:
        ModelEvaluator(
            context=EvaluationContext(raw_scores={test_example.example_id: 0.5}),
            config=evaluation_config,
        ).evaluate([test_example], {})

    def _conflicting_metadata() -> None:
        metadata = {
            positive_example.example_id: CompanionMetadata(
                HardNegativeClass.COMMON_LIBRARY_OR_BOILERPLATE, False, "adj-conflict", "component-conflict"
            )
        }
        ModelEvaluator(
            context=EvaluationContext(raw_scores={positive_example.example_id: 0.5}),
            config=evaluation_config,
        ).evaluate([positive_example], metadata)

    def _duplicate_example() -> None:
        ModelEvaluator(
            context=EvaluationContext(raw_scores={test_example.example_id: 0.5}),
            config=evaluation_config,
        ).evaluate([test_example, test_example], None)

    def _split_lock() -> None:
        ModelEvaluator(
            context=EvaluationContext(
                raw_scores={
                    test_example.example_id: 0.5,
                    calibration_example.example_id: 0.5,
                }
            ),
            config=evaluation_config,
        ).evaluate([test_example, calibration_example], None)

    def _evidence_case(content: bytes, content_hash: str) -> None:
        example = DatasetExample("evt", "evt-left", "evt-right", Label.COPYING_POSITIVE, Split.TEST, "evt-group")
        context = EvaluationContext(
            raw_scores={"evt": 0.5},
            gold_spans={"evt": (EvidenceSpan("left", 0, len(content), content_hash, "evt-file"),)},
            predicted_spans={"evt": (EvidenceSpan("left", 0, len(content), content_hash, "evt-file"),)},
            file_content_resolver=lambda _reference: content,
        )
        ModelEvaluator(context=context, config=evaluation_config).evaluate([example], None)

    return {
        "invalid_media_type": _capture_error_code(
            lambda: encoder.encode([Chunk("c1", "text", "binary")])  # type: ignore[arg-type]
        ),
        "duplicate_chunk_id": _capture_error_code(
            lambda: encoder.encode(
                [Chunk("c1", "text", MediaType.TEXT), Chunk("c1", "other", MediaType.CODE)]
            )
        ),
        "invalid_chunk_id": _capture_error_code(
            lambda: encoder.encode([Chunk("", "text", MediaType.TEXT)])
        ),
        "unknown_feature": _capture_error_code(lambda: scorer.score(one_unknown)),
        "missing_feature": _capture_error_code(lambda: scorer.score(one_missing)),
        "non_finite_feature": _capture_error_code(lambda: scorer.score(one_non_finite)),
        "training_requires_train_split": _capture_error_code(
            lambda: LinearTrainer({}).train([calibration_example])
        ),
        "calibration_requires_calibration_split": _capture_error_code(
            lambda: fit_calibrator([train_example], {train_example.example_id: 0.5})
        ),
        "missing_companion_metadata": _capture_error_code(_missing_metadata),
        "conflicting_companion_metadata": _capture_error_code(_conflicting_metadata),
        "duplicate_example_id": _capture_error_code(_duplicate_example),
        "split_lock_violation": _capture_error_code(_split_lock),
        "content_hash_mismatch": _capture_error_code(
            lambda: _evidence_case(b"alpha beta", "0" * 64)
        ),
        "invalid_utf8": _capture_error_code(
            lambda: _evidence_case(b"\xff\xfe invalid", sha256_hex(b"\xff\xfe invalid"))
        ),
    }


def _compute_expected(fixture: Mapping[str, Any], built: _Built) -> dict[str, Any]:
    submissions = fixture["submissions"]

    def doc_vector(submission_id: str) -> tuple[float, ...]:
        item = submissions[submission_id]
        encoded = built.encoder.encode(
            [Chunk("doc", str(item["text"]), _media_type(str(item["media_type"])))]
        )
        return encoded.embeddings[0].vector

    cosine_pairs = [("s01", "s02"), ("s01", "s04"), ("s06", "s07"), ("s09", "s10"), ("s01", "s23")]
    cosine = [
        {
            "left": left,
            "right": right,
            "value": cosine_similarity(doc_vector(left), doc_vector(right)),
        }
        for left, right in cosine_pairs
    ]
    raw_scores: dict[str, float] = {}
    for example in built.examples:
        if example.label == Label.UNCERTAIN:
            continue
        raw_scores[example.example_id] = built.scorer.score(
            built.feature_map[example.example_id]
        )
    calibration_probabilities: dict[str, float] = {}
    for example in built.examples:
        if example.split != Split.CALIBRATION or example.label == Label.UNCERTAIN:
            continue
        outcome = built.calibrator.calibrate(
            raw_scores[example.example_id],
            stratum=fixture.get("strata", {}).get(example.example_id),
        )
        if outcome.status == "calibrated" and len(calibration_probabilities) < 5:
            calibration_probabilities[example.example_id] = float(outcome.probability)
    report = _evaluate_test_split(fixture, built)
    return {
        "artifact_hashes": {
            "encoder": built.encoder.artifact_sha256,
            "scorer": built.scorer.artifact_sha256,
            "calibrator": built.calibrator.artifact_sha256,
        },
        "cosine_similarity": cosine,
        "raw_scores": raw_scores,
        "calibration_probability": calibration_probabilities,
        "typed_error_codes": _error_cases(built.encoder, built.scorer, built.examples),
        "evaluation": _evaluation_summary(report),
    }


def _approx_equal(actual: float | None, expected: float | None, tolerance: float) -> bool:
    if actual is None or expected is None:
        return actual is None and expected is None
    return abs(float(actual) - float(expected)) <= tolerance


def _structured_match(actual: Any, expected: Any, tolerance: float) -> bool:
    """Match JSON structure exactly and bound floating-point differences."""
    if isinstance(actual, bool) or isinstance(expected, bool):
        return type(actual) is type(expected) and actual == expected
    if isinstance(actual, float) or isinstance(expected, float):
        return (
            isinstance(actual, float)
            and isinstance(expected, float)
            and abs(actual - expected) <= tolerance
        )
    if isinstance(actual, dict) or isinstance(expected, dict):
        return (
            isinstance(actual, dict)
            and isinstance(expected, dict)
            and actual.keys() == expected.keys()
            and all(_structured_match(actual[key], expected[key], tolerance) for key in actual)
        )
    if isinstance(actual, list) or isinstance(expected, list):
        return (
            isinstance(actual, list)
            and isinstance(expected, list)
            and len(actual) == len(expected)
            and all(
                _structured_match(actual_item, expected_item, tolerance)
                for actual_item, expected_item in zip(actual, expected, strict=True)
            )
        )
    return type(actual) is type(expected) and actual == expected


def _manifest_metadata(manifest: Mapping[str, Any]) -> dict[str, Any]:
    """Return manifest metadata with artifact byte hashes excluded."""
    return {
        **{key: value for key, value in manifest.items() if key != "artifacts"},
        "artifacts": {
            name: {"file": entry["file"], "artifact_id": entry["artifact_id"]}
            for name, entry in manifest["artifacts"].items()
        },
    }


def run_debug(
    fixture_path: str | Path | None = None,
    artifact_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Run all standalone fixture checks against the committed frozen artifacts."""
    fixture = _load_fixture(fixture_path)
    tolerance = fixture.get("tolerance", TOLERANCE)
    checks: list[dict[str, Any]] = []
    loaded_encoder, loaded_scorer, loaded_calibrator, manifest = load_frozen_bundle(artifact_dir)
    rebuilt = build_artifacts_from_fixture(fixture)
    expected = fixture.get("expected", {})
    directory = Path(artifact_dir) if artifact_dir is not None else default_artifact_dir()
    artifact_names = ("encoder", "scorer", "calibrator")
    artifact_tolerance_keys = {"encoder": "cosine", "scorer": "score", "calibrator": "probability"}

    recomputed_hashes = {
        "encoder": rebuilt.encoder.artifact_sha256,
        "scorer": rebuilt.scorer.artifact_sha256,
        "calibrator": rebuilt.calibrator.artifact_sha256,
    }
    manifest_hashes = {
        "encoder": manifest["artifacts"]["encoder"]["sha256"],
        "scorer": manifest["artifacts"]["scorer"]["sha256"],
        "calibrator": manifest["artifacts"]["calibrator"]["sha256"],
    }
    loaded_hashes = {
        "encoder": loaded_encoder.artifact_sha256,
        "scorer": loaded_scorer.artifact_sha256,
        "calibrator": loaded_calibrator.artifact_sha256,
    }
    published_file_hashes = {
        name: sha256_hex(
            (directory / manifest["artifacts"][name]["file"]).read_bytes()
        )
        for name in artifact_names
    }
    rebuilt_manifest_hashes = {
        name: rebuilt.manifest["artifacts"][name]["sha256"] for name in artifact_names
    }
    rebuilt_file_hashes = {
        name: sha256_hex(
            rebuilt.file_bytes[rebuilt.manifest["artifacts"][name]["file"]]
        )
        for name in artifact_names
    }
    loaded_ids = {
        "encoder": loaded_encoder.artifact_id,
        "scorer": loaded_scorer.artifact_id,
        "calibrator": loaded_calibrator.artifact_id,
    }
    manifest_ids = {
        name: manifest["artifacts"][name]["artifact_id"] for name in artifact_names
    }
    rebuilt_ids = {
        "encoder": rebuilt.encoder.artifact_id,
        "scorer": rebuilt.scorer.artifact_id,
        "calibrator": rebuilt.calibrator.artifact_id,
    }
    rebuilt_manifest_ids = {
        name: rebuilt.manifest["artifacts"][name]["artifact_id"] for name in artifact_names
    }
    published_payloads = {
        name: json.loads(
            (directory / manifest["artifacts"][name]["file"]).read_text(encoding="utf-8")
        )
        for name in artifact_names
    }
    rebuilt_payloads = {
        name: json.loads(
            rebuilt.file_bytes[rebuilt.manifest["artifacts"][name]["file"]].decode("utf-8")
        )
        for name in artifact_names
    }
    artifact_payload_matches = {
        name: _structured_match(
            rebuilt_payloads[name],
            published_payloads[name],
            float(tolerance[artifact_tolerance_keys[name]]),
        )
        for name in artifact_names
    }
    manifest_entries_ok = all(
        set(data["artifacts"]) == set(artifact_names)
        and all(
            set(entry) == {"file", "artifact_id", "sha256"}
            for entry in data["artifacts"].values()
        )
        for data in (manifest, rebuilt.manifest)
    )
    manifest_metadata_matches = manifest_entries_ok and _structured_match(
        _manifest_metadata(rebuilt.manifest),
        _manifest_metadata(manifest),
        0.0,
    )
    own_bytes_ok = (
        published_file_hashes == manifest_hashes == loaded_hashes
        and rebuilt_file_hashes == rebuilt_manifest_hashes == recomputed_hashes
        and manifest_ids == loaded_ids
        and rebuilt_manifest_ids == rebuilt_ids
    )
    checks.append(
        {
            "name": "artifacts.recomputed_match_manifest",
            "passed": own_bytes_ok
            and manifest_metadata_matches
            and all(artifact_payload_matches.values()),
            "detail": {
                "recomputed": recomputed_hashes,
                "manifest": manifest_hashes,
                "published_file_hashes": published_file_hashes,
                "rebuilt_file_hashes": rebuilt_file_hashes,
                "artifact_payload_matches": artifact_payload_matches,
                "manifest_metadata_matches": manifest_metadata_matches,
            },
        }
    )
    checks.append(
        {
            "name": "artifacts.match_expected_fixture_hashes",
            "passed": (
                expected.get("artifact_hashes")
                == manifest_hashes
                == published_file_hashes
                == loaded_hashes
            ),
            "detail": {
                "expected": expected.get("artifact_hashes"),
                "manifest": manifest_hashes,
                "published_file_hashes": published_file_hashes,
            },
        }
    )

    # Encoder similarity expectations from the committed fixture.
    submissions = fixture["submissions"]
    cosine_ok = True
    cosine_details: list[dict[str, Any]] = []
    for item in expected.get("cosine_similarity", []):
        left = submissions[item["left"]]
        right = submissions[item["right"]]
        encoded = rebuilt.encoder.encode(
            [
                Chunk("left", str(left["text"]), _media_type(str(left["media_type"]))),
                Chunk("right", str(right["text"]), _media_type(str(right["media_type"]))),
            ]
        )
        actual = cosine_similarity(encoded.embeddings[0].vector, encoded.embeddings[1].vector)
        passed = _approx_equal(actual, float(item["value"]), float(tolerance["cosine"]))
        cosine_ok = cosine_ok and passed
        cosine_details.append({"left": item["left"], "right": item["right"], "actual": actual, "passed": passed})
    checks.append({"name": "encoder.cosine_expectations", "passed": cosine_ok, "detail": cosine_details})

    # Raw score expectations.
    score_ok = True
    score_details: list[dict[str, Any]] = []
    for example_id, expected_score in sorted(expected.get("raw_scores", {}).items()):
        actual = rebuilt.scorer.score(rebuilt.feature_map[example_id])
        passed = _approx_equal(actual, float(expected_score), float(tolerance["score"]))
        score_ok = score_ok and passed
        score_details.append({"example_id": example_id, "actual": actual, "passed": passed})
    checks.append({"name": "scorer.raw_score_expectations", "passed": score_ok, "detail": score_details})

    # Calibration probability expectations.
    probability_ok = True
    probability_details: list[dict[str, Any]] = []
    for example_id, expected_probability in sorted(expected.get("calibration_probability", {}).items()):
        score = rebuilt.scorer.score(rebuilt.feature_map[example_id])
        outcome = rebuilt.calibrator.calibrate(
            score, stratum=fixture.get("strata", {}).get(example_id)
        )
        actual = outcome.probability
        passed = outcome.status == "calibrated" and _approx_equal(
            actual, float(expected_probability), float(tolerance["probability"])
        )
        probability_ok = probability_ok and passed
        probability_details.append(
            {
                "example_id": example_id,
                "status": outcome.status,
                "probability": actual,
                "passed": passed,
            }
        )
    checks.append(
        {"name": "calibration.probability_expectations", "passed": probability_ok, "detail": probability_details}
    )

    # Typed error codes.
    actual_errors = _error_cases(rebuilt.encoder, rebuilt.scorer, rebuilt.examples)
    expected_errors = expected.get("typed_error_codes", {})
    errors_ok = all(actual_errors.get(key) == code for key, code in expected_errors.items())
    checks.append(
        {
            "name": "typed_error_codes",
            "passed": errors_ok,
            "detail": {"actual": actual_errors, "expected": expected_errors},
        }
    )

    # Synthetic test-split evaluation checks.
    evaluation = _evaluate_test_split(fixture, rebuilt)
    expected_evaluation = expected.get("evaluation", {})
    actual_evaluation = _evaluation_summary(evaluation)
    evaluation_ok = True
    evaluation_details: dict[str, Any] = {"actual": actual_evaluation, "expected": expected_evaluation}
    for key in ("n_examples", "calibration_outcomes", "evidence_offset_hash_validity", "coverage_mode", "coverage_status"):
        if key in expected_evaluation and expected_evaluation[key] != actual_evaluation[key]:
            evaluation_ok = False
    for key in ("average_precision", "recall_at_k", "precision_at_capacity"):
        if key in expected_evaluation and not _approx_equal(
            actual_evaluation[key], expected_evaluation[key], float(tolerance["score"])
        ):
            evaluation_ok = False
    if "ablation_matrix_missing" in expected_evaluation and expected_evaluation["ablation_matrix_missing"] != actual_evaluation["ablation_matrix_missing"]:
        evaluation_ok = False
    checks.append({"name": "evaluation.fixture_expectations", "passed": evaluation_ok, "detail": evaluation_details})

    # Fully explained pairs must have no calibrated probability/band.
    fully_explained_ok = True
    for example in rebuilt.examples:
        if example.split != Split.TEST or example.label != Label.SHARED_SOURCE_NEGATIVE:
            continue
        outcome = rebuilt.calibrator.calibrate(
            rebuilt.scorer.score(rebuilt.feature_map[example.example_id]),
            stratum=fixture.get("strata", {}).get(example.example_id),
            fully_explained=True,
        )
        fully_explained_ok = fully_explained_ok and outcome.status == "fully_explained" and outcome.probability is None
    checks.append({"name": "calibration.fully_explained_no_probability", "passed": fully_explained_ok, "detail": {}})

    # Order preservation and symmetry through the public boundary.
    sample_chunks = [
        Chunk("first", "alpha beta gamma", MediaType.TEXT),
        Chunk("second", "def alpha():\n    return beta", MediaType.CODE),
    ]
    forward = rebuilt.encoder.encode(sample_chunks)
    reversed_encoded = rebuilt.encoder.encode(list(reversed(sample_chunks)))
    vectors = {item.chunk_id: item.vector for item in forward.embeddings}
    reversed_vectors = {item.chunk_id: item.vector for item in reversed_encoded.embeddings}
    order_ok = [item.chunk_id for item in forward.embeddings] == ["first", "second"]
    vectors_ok = all(
        len(vectors[chunk_id]) == len(reversed_vectors[chunk_id])
        and all(a == b for a, b in zip(vectors[chunk_id], reversed_vectors[chunk_id], strict=True))
        for chunk_id in vectors
    )
    similarity_1 = cosine_similarity(vectors["first"], vectors["second"])
    similarity_2 = cosine_similarity(vectors["second"], vectors["first"])
    symmetry_ok = abs(similarity_1 - similarity_2) <= float(tolerance["cosine"])
    checks.append(
        {
            "name": "encoder.order_and_symmetry",
            "passed": order_ok and vectors_ok and symmetry_ok,
            "detail": {"order_ok": order_ok, "vectors_ok": vectors_ok, "symmetry_ok": symmetry_ok},
        }
    )

    return {
        "fixture_id": fixture.get("fixture_id"),
        "synthetic": True,
        "ok": all(check["passed"] for check in checks),
        "checks": checks,
        "artifact_hashes": recomputed_hashes,
        "evaluation_summary": actual_evaluation,
        "limitations": [
            "synthetic development fixture only; no real authorized data or locked-test evaluation",
            "M2 PyO3 embedded parity, M3 real-data calibration, and B independent evaluation are pending external handoffs",
        ],
    }


def freeze_and_record(
    fixture_path: str | Path | None = None,
    artifact_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Rebuild artifacts from the fixture, record expectations, and write files."""
    fixture_file = Path(fixture_path) if fixture_path is not None else default_fixture_path()
    fixture = _load_fixture(fixture_file)
    rebuilt = build_artifacts_from_fixture(fixture)
    fixture["expected"] = _compute_expected(fixture, rebuilt)
    fixture_file.write_text(
        json.dumps(fixture, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    write_artifacts(rebuilt, artifact_dir)
    return rebuilt.manifest


def run_report(
    fixture_path: str | Path | None = None,
    artifact_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Evaluate the synthetic test split and return a full typed report."""
    fixture = _load_fixture(fixture_path)
    loaded_encoder, loaded_scorer, loaded_calibrator, manifest = load_frozen_bundle(artifact_dir)
    examples, metadata = _records(fixture)
    rebuilt = _Built(
        encoder=loaded_encoder,
        scorer=loaded_scorer,
        calibrator=loaded_calibrator,
        report=getattr(loaded_calibrator, "report", None),
        manifest=manifest,
        file_bytes={},
        examples=examples,
        metadata=metadata,
        feature_map=_feature_map(loaded_encoder, fixture, examples),
    )
    report = _evaluate_test_split(fixture, rebuilt)
    return {
        "schema": "homework-model.development-evaluation-report/1",
        "synthetic": True,
        "fixture_id": fixture.get("fixture_id"),
        "scope": "synthetic development fixture only; not a formal locked-test evaluation",
        "report": report.to_dict(),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="homework-model", description="Offline model debug entry")
    subparsers = parser.add_subparsers(dest="command")
    debug_parser = subparsers.add_parser("debug", help="run deterministic fixture self-checks")
    debug_parser.add_argument("--fixture", default=None)
    debug_parser.add_argument("--artifacts", default=None)
    freeze_parser = subparsers.add_parser("freeze", help="rebuild frozen artifacts from the fixture")
    freeze_parser.add_argument("--fixture", default=None)
    freeze_parser.add_argument("--artifacts", default=None)
    report_parser = subparsers.add_parser("report", help="evaluate synthetic test split and print report")
    report_parser.add_argument("--fixture", default=None)
    report_parser.add_argument("--artifacts", default=None)
    report_parser.add_argument("--output", default=None)
    compare_parser = subparsers.add_parser("compare", help="compare train-split encoder candidates")
    compare_parser.add_argument("--fixture", default=None)
    compare_parser.add_argument("--artifacts", default=None)
    compare_parser.add_argument("--output", default=None)
    verify_parser = subparsers.add_parser("verify-handoff", help="verify frozen artifact handoff")
    verify_parser.add_argument("--artifacts", default=None)
    smoke_parser = subparsers.add_parser("smoke", help="run structural encoder smoke on a pilot package")
    smoke_parser.add_argument("--package", required=True)
    smoke_parser.add_argument(
        "--device",
        default="auto",
        help="device selector: auto (CUDA > MPS > CPU), cpu, cuda, or mps",
    )
    smoke_encoder_group = smoke_parser.add_mutually_exclusive_group()
    smoke_encoder_group.add_argument("--artifacts", default=None)
    smoke_encoder_group.add_argument(
        "--pretrained-encoder",
        default=None,
        help="local offline pretrained snapshot directory (for example Qwen3-Embedding-0.6B)",
    )
    train_package_parser = subparsers.add_parser(
        "train-development-package",
        help="train and calibrate from a locked development_subset package without test access",
    )
    train_package_parser.add_argument("--package", required=True)
    train_package_parser.add_argument("--artifacts", default=None)
    args = parser.parse_args(argv)
    if args.command == "freeze":
        manifest = freeze_and_record(args.fixture, args.artifacts)
        print(json.dumps(manifest, ensure_ascii=False, indent=2, sort_keys=True))
        return 0
    if args.command == "report":
        result = run_report(args.fixture, args.artifacts)
        text = json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True)
        if args.output:
            Path(args.output).write_text(text + "\n", encoding="utf-8")
        print(text)
        return 0
    if args.command == "compare":
        from .selection import compare_candidates

        fixture = _load_fixture(args.fixture)
        result = compare_candidates(fixture, artifact_dir=args.artifacts)
        text = json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True)
        if args.output:
            Path(args.output).write_text(text + "\n", encoding="utf-8")
        print(text)
        return 0
    if args.command == "verify-handoff":
        from .handoff import verify_frozen_package

        try:
            result = verify_frozen_package(args.artifacts)
        except ModelError as exc:
            print(
                json.dumps(
                    {"ok": False, "error": {"code": exc.code, "message": exc.message}},
                    ensure_ascii=False,
                    indent=2,
                    sort_keys=True,
                )
            )
            return 1
        print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
        return 0
    if args.command == "smoke":
        from .pilot_package import PilotPackageResolver
        from .smoke import run_encoder_smoke

        try:
            resolver = PilotPackageResolver(args.package)
            result = run_encoder_smoke(
                resolver,
                artifact_dir=args.artifacts,
                pretrained_encoder=args.pretrained_encoder,
                device=args.device,
            )
        except (OSError, json.JSONDecodeError, ModelError) as exc:
            code = exc.code if isinstance(exc, ModelError) else "invalid_smoke_input"
            message = exc.message if isinstance(exc, ModelError) else "smoke input could not be read"
            print(
                json.dumps(
                    {"ok": False, "error": {"code": code, "message": message}},
                    ensure_ascii=False,
                    indent=2,
                    sort_keys=True,
                )
            )
            return 1
        print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
        return 0 if result["ok"] else 1
    if args.command == "train-development-package":
        from .development_package import build_development_artifacts

        try:
            built = build_development_artifacts(args.package)
            directory = write_artifacts(built, args.artifacts)
            result = {
                "ok": True,
                "package_id": built.manifest["fixture_id"],
                "artifacts_dir": str(directory),
                "scorer_artifact_id": built.scorer.artifact_id,
                "calibrator_artifact_id": built.calibrator.artifact_id,
                "calibration_quality_status": built.report.quality.status,
                "supported_strata": list(built.report.supported_strata),
                "unsupported_strata": list(built.report.unsupported_strata),
            }
        except ModelError as exc:
            print(
                json.dumps(
                    {"ok": False, "error": {"code": exc.code, "message": exc.message}},
                    ensure_ascii=False,
                    indent=2,
                    sort_keys=True,
                )
            )
            return 1
        print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
        return 0
    if args.command in (None, "debug"):
        fixture_path = getattr(args, "fixture", None)
        artifact_dir = getattr(args, "artifacts", None)
        result = run_debug(fixture_path, artifact_dir)
        print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))
        return 0 if result["ok"] else 1
    parser.error("unknown command")
    return 2
