"""Focused tests for raw scoring and train-only fitting (REQ-029, REQ-032, REQ-060)."""

from __future__ import annotations

import math
import unittest

from homework_model import (
    FEATURE_NAMES,
    DatasetExample,
    FeatureError,
    Label,
    LinearScorer,
    LinearTrainer,
    ScoringArtifact,
    SplitLeakageError,
    Trainer,
    TrainingConfig,
    TrainingError,
)
from homework_model.debug import default_artifact_dir


def example(
    example_id: str,
    *,
    split: str = "train",
    label: Label = Label.COPYING_POSITIVE,
    group: str = "group-a",
) -> DatasetExample:
    return DatasetExample(
        example_id=example_id,
        left_id="left",
        right_id="right",
        label=label,
        split=split,  # type: ignore[arg-type]
        source_group_id=group,
    )


def feature_rows() -> dict[str, dict[str, float]]:
    return {
        "train-pos-1": {"content_similarity": 0.95, "shared_ngram": 0.9},
        "train-pos-2": {"content_similarity": 0.85, "shared_ngram": 0.8},
        "train-neg-1": {"content_similarity": 0.10, "shared_ngram": 0.05},
        "train-neg-2": {"content_similarity": 0.20, "shared_ngram": 0.15},
    }


class ScoringTests(unittest.TestCase):
    def setUp(self) -> None:
        self.scorer = LinearScorer.load(default_artifact_dir() / "scorer.json")
        self.features = {
            "bilateral_min_coverage": 0.5,
            "max_char5_jaccard": 0.3,
            "max_cosine": 0.4,
            "robust_cohort_anomaly": 0.1,
            "missingness_flag": 0.0,
        }

    def test_scorer_declares_content_feature_set(self) -> None:
        self.assertEqual(set(self.scorer.feature_names), set(FEATURE_NAMES))
        self.assertTrue(math.isfinite(self.scorer.score(self.features)))

    def test_score_is_order_independent(self) -> None:
        reordered = {
            "max_cosine": self.features["max_cosine"],
            "bilateral_min_coverage": self.features["bilateral_min_coverage"],
            "missingness_flag": self.features["missingness_flag"],
            "max_char5_jaccard": self.features["max_char5_jaccard"],
            "robust_cohort_anomaly": self.features["robust_cohort_anomaly"],
        }
        self.assertEqual(self.scorer.score(self.features), self.scorer.score(reordered))
        self.assertIsInstance(self.scorer.score(self.features), float)

    def test_unknown_missing_and_prohibited_features_are_rejected(self) -> None:
        prohibited = dict(self.features)
        prohibited["author_id"] = 1.0
        cases = [
            (prohibited, "unknown_feature"),
            ({"max_cosine": 0.5}, "missing_feature"),
            ({**self.features, "max_cosine": math.nan}, "non_finite_feature"),
            ({**self.features, "max_cosine": True}, "invalid_feature_value"),
        ]
        for features, code in cases:
            with self.subTest(code=code):
                with self.assertRaises(FeatureError) as context:
                    self.scorer.score(features)  # type: ignore[arg-type]
                self.assertEqual(context.exception.code, code)

    def test_scoring_artifact_roundtrip_is_hash_pinned(self) -> None:
        artifact = ScoringArtifact(
            artifact_id="test-scorer@1",
            version="1",
            features=("a", "b"),
            weights=(1.5, -0.5),
            bias=0.25,
        )
        scorer = LinearScorer.from_artifact(artifact)
        self.assertEqual(scorer.score({"b": 2.0, "a": 1.0}), 0.75)
        reloaded = LinearScorer.load(default_artifact_dir() / "scorer.json")
        self.assertEqual(reloaded.artifact_sha256, self.scorer.artifact_sha256)


class TrainerTests(unittest.TestCase):
    def test_trainer_conforms_to_protocol(self) -> None:
        trainer = LinearTrainer(feature_rows())
        self.assertIsInstance(trainer, Trainer)

    def test_trainer_fits_train_split_and_is_order_independent(self) -> None:
        rows = feature_rows()
        train_examples = [
            example("train-pos-1", label=Label.COPYING_POSITIVE),
            example("train-pos-2", label=Label.COPYING_POSITIVE),
            example("train-neg-1", label=Label.UNRELATED_NEGATIVE, group="group-b"),
            example("train-neg-2", label=Label.UNRELATED_NEGATIVE, group="group-b"),
        ]
        config = TrainingConfig(learning_rate=1.5, iterations=300)
        first = LinearTrainer(rows, config=config).train(train_examples)
        second = LinearTrainer(rows, config=config).train(list(reversed(train_examples)))
        self.assertEqual(first.artifact_sha256, second.artifact_sha256)
        self.assertEqual(first.artifact_id, second.artifact_id)
        positive_score = first.score({"content_similarity": 0.9, "shared_ngram": 0.8})
        negative_score = first.score({"content_similarity": 0.1, "shared_ngram": 0.1})
        self.assertGreater(positive_score, negative_score)

    def test_trainer_rejects_calibration_and_test_splits(self) -> None:
        for split in ("calibration", "test"):
            with self.subTest(split=split):
                with self.assertRaises(SplitLeakageError) as context:
                    LinearTrainer({}).train([example("held-out", split=split)])
                self.assertEqual(context.exception.code, "training_requires_train_split")

    def test_trainer_rejects_uncertain_label(self) -> None:
        with self.assertRaises(TrainingError) as context:
            LinearTrainer({}).train([example("u1", label=Label.UNCERTAIN)])
        self.assertEqual(context.exception.code, "uncertain_label")

    def test_trainer_requires_both_classes_and_known_features(self) -> None:
        rows = feature_rows()
        with self.assertRaises(TrainingError) as single:
            LinearTrainer(rows).train(
                [
                    example("train-pos-1"),
                    example("train-pos-2"),
                ]
            )
        self.assertEqual(single.exception.code, "single_class_training_set")
        with self.assertRaises(TrainingError) as missing_features:
            LinearTrainer({}).train(
                [
                    example("train-pos-1"),
                    example("train-neg-1", label=Label.UNRELATED_NEGATIVE),
                ]
            )
        self.assertEqual(missing_features.exception.code, "missing_training_features")

    def test_trained_scorer_rejects_metadata_feature_names(self) -> None:
        rows = feature_rows()
        scorer = LinearTrainer(rows).train(
            [
                example("train-pos-1"),
                example("train-neg-1", label=Label.UNRELATED_NEGATIVE),
            ]
        )
        with self.assertRaises(FeatureError) as context:
            scorer.score({"content_similarity": 0.5, "shared_ngram": 0.5, "filename": 1.0})
        self.assertEqual(context.exception.code, "unknown_feature")


if __name__ == "__main__":
    unittest.main()
