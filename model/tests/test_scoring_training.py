"""Focused tests for raw scoring and train-only fitting (REQ-029, REQ-032, REQ-060)."""

from __future__ import annotations

import math
import unittest

from homework_model import (
    FEATURE_NAMES,
    ArtifactError,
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
from homework_model.scoring import (
    V1_FEATURE_NAMES,
    V1_FEATURE_SCHEMA_VERSION,
    V1_MISSINGNESS_RULE,
)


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

    def test_bundled_scorer_without_declarations_remains_parity_only(self) -> None:
        self.assertIsNone(self.scorer.artifact.feature_schema_version)
        self.assertIsNone(self.scorer.artifact.missingness_rule)
        self.assertNotIn("feature_schema_version", self.scorer.artifact.to_dict())
        self.assertNotIn("missingness_rule", self.scorer.artifact.to_dict())
        self.assertFalse(self.scorer.is_v1_compatible)

    def test_explicit_v1_scorer_artifact_roundtrips_with_contract_fields(self) -> None:
        artifact = ScoringArtifact(
            artifact_id="v1-scorer@1",
            version="1",
            features=tuple(reversed(V1_FEATURE_NAMES)),
            weights=(0.0, 0.0, 0.0, 0.0, 0.0),
            bias=0.25,
            feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
            missingness_rule=V1_MISSINGNESS_RULE,
        )
        scorer = LinearScorer.from_artifact(artifact)
        self.assertTrue(scorer.is_v1_compatible)
        data = artifact.to_dict()
        self.assertEqual(data["feature_schema_version"], V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(data["missingness_rule"], V1_MISSINGNESS_RULE)
        restored = ScoringArtifact.from_dict(data)
        self.assertEqual(restored, artifact)
        self.assertEqual(scorer.score({name: 0.5 for name in V1_FEATURE_NAMES}), 0.25)

    def test_incomplete_or_wrong_feature_contract_declarations_are_rejected(self) -> None:
        base = {
            "artifact_id": "bad@1",
            "version": "1",
            "features": list(V1_FEATURE_NAMES),
            "weights": [0.0] * len(V1_FEATURE_NAMES),
            "bias": 0.0,
            "schema": "homework-model.scoring-artifact/1",
        }
        cases = [
            ({"feature_schema_version": V1_FEATURE_SCHEMA_VERSION}, "invalid_feature_contract"),
            ({"missingness_rule": V1_MISSINGNESS_RULE}, "invalid_feature_contract"),
            ({"feature_schema_version": "", "missingness_rule": V1_MISSINGNESS_RULE}, "invalid_feature_contract"),
            ({"feature_schema_version": 1, "missingness_rule": V1_MISSINGNESS_RULE}, "invalid_feature_contract"),
            ({"feature_schema_version": "v2", "missingness_rule": V1_MISSINGNESS_RULE}, "unsupported_feature_contract"),
            ({"feature_schema_version": V1_FEATURE_SCHEMA_VERSION, "missingness_rule": "other"}, "unsupported_feature_contract"),
        ]
        for fields, code in cases:
            with self.subTest(code=code, fields=fields):
                with self.assertRaises(ArtifactError) as context:
                    ScoringArtifact.from_dict({**base, **fields})
                self.assertEqual(context.exception.code, code)
        wrong_features = list(V1_FEATURE_NAMES)
        wrong_features[-1] = "document_length"
        with self.assertRaises(ArtifactError) as context:
            ScoringArtifact.from_dict(
                {
                    **base,
                    "features": wrong_features,
                    "feature_schema_version": V1_FEATURE_SCHEMA_VERSION,
                    "missingness_rule": V1_MISSINGNESS_RULE,
                }
            )
        self.assertEqual(context.exception.code, "feature_schema_mismatch")

    def test_malformed_feature_contract_in_training_config_is_rejected(self) -> None:
        for kwargs, code in (
            ({"feature_schema_version": V1_FEATURE_SCHEMA_VERSION}, "invalid_feature_contract"),
            ({"feature_schema_version": "v9", "missingness_rule": V1_MISSINGNESS_RULE}, "unsupported_feature_contract"),
        ):
            with self.subTest(code=code):
                with self.assertRaises(TrainingError) as context:
                    TrainingConfig(**kwargs)
                self.assertEqual(context.exception.code, code)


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

    def test_trainer_excludes_uncertain_not_evaluated_and_missing_signal_rows(self) -> None:
        rows = feature_rows()
        extra = [example("u1", label=Label.UNCERTAIN), example("u2", label=Label.UNRELATED_NEGATIVE)]
        base = [
            example("train-pos-1"),
            example("train-pos-2"),
            example("train-neg-1", label=Label.UNRELATED_NEGATIVE, group="group-b"),
            example("train-neg-2", label=Label.UNRELATED_NEGATIVE, group="group-b"),
        ]
        baseline = LinearTrainer(rows).train(base)
        trainer = LinearTrainer(
            {
                **rows,
                "nan-row": {"content_similarity": math.nan, "shared_ngram": 0.1},
                "flag-row": rows["train-pos-2"],
            }
        )
        filtered = trainer.train(
            [
                *base,
                example("nan-row", label=Label.UNRELATED_NEGATIVE),
                example("flag-row", label=Label.COPYING_POSITIVE),
                *extra,
                example("missing-row", label=Label.COPYING_POSITIVE),
            ],
            not_evaluated={"flag-row": True, "u2": True},
        )
        self.assertEqual(filtered.artifact_sha256, baseline.artifact_sha256)
        self.assertEqual(
            dict(trainer.exclusions),
            {"uncertain": 1, "not_evaluated": 2, "missing_required_signal": 2},
        )
        self.assertEqual(trainer.excluded_example_ids["not_evaluated"], ("flag-row", "u2"))
        self.assertEqual(trainer.excluded_example_ids["missing_required_signal"], ("nan-row", "missing-row"))
        with self.assertRaises(TrainingError) as context:
            LinearTrainer({}).train([example("u1", label=Label.UNCERTAIN)])
        self.assertEqual(context.exception.code, "empty_training_set")
        with self.assertRaises(SplitLeakageError) as leaked:
            trainer.train([example("cal", split="calibration")], not_evaluated={"cal": True})
        self.assertEqual(leaked.exception.code, "training_requires_train_split")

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
        self.assertEqual(missing_features.exception.code, "empty_training_set")

    def test_v1_trainer_excludes_partial_rows_and_rejects_unknown_features(self) -> None:
        config = TrainingConfig(
            feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
            missingness_rule=V1_MISSINGNESS_RULE,
        )
        complete = {
            name: {feature: 0.1 * (index + 1) for index, feature in enumerate(V1_FEATURE_NAMES)}
            for name in ("p1", "p2", "n1", "n2")
        }
        complete["p2"]["max_cosine"] = 0.8
        complete["n1"]["max_cosine"] = 0.2
        complete["n2"]["max_cosine"] = 0.3
        examples = [
            example("p1"),
            example("p2"),
            example("n1", label=Label.UNRELATED_NEGATIVE, group="group-b"),
            example("n2", label=Label.UNRELATED_NEGATIVE, group="group-b"),
        ]
        scorer = LinearTrainer(complete, config=config).train(
            [*examples, example("partial",), example("absent")]
        )
        self.assertTrue(scorer.is_v1_compatible)
        self.assertEqual(tuple(sorted(scorer.feature_names)), V1_FEATURE_NAMES)
        partial = LinearTrainer(
            {**complete, "partial": {"max_cosine": 0.9}},
            config=config,
        )
        partial.train([*examples, example("partial")])
        self.assertEqual(partial.exclusions["missing_required_signal"], 1)
        self.assertEqual(partial.excluded_example_ids["missing_required_signal"], ("partial",))
        with self.assertRaises(FeatureError) as unknown:
            LinearTrainer(
                {**complete, "p1": {**complete["p1"], "filename": 1.0}}, config=config
            ).train(examples)
        self.assertEqual(unknown.exception.code, "unknown_feature")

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
