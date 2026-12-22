"""Focused tests for content-only REQ-043 ablation score maps."""

from __future__ import annotations

import unittest

from homework_model import DatasetExample, Label, LinearScorer, Split, load_encoder
from homework_model.ablations import content_only_ablation_scores
from homework_model.debug import default_artifact_dir


class AblationScorerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.encoder = load_encoder(default_artifact_dir() / "encoder.json")
        cls.examples = [
            DatasetExample("same", "a", "b", Label.COPYING_POSITIVE, Split.TEST, "g1"),
            DatasetExample("diff", "a", "c", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
        ]
        cls.contents = {"a": b"Alpha beta gamma delta epsilon zeta", "b": b"Alpha beta gamma delta epsilon zeta", "c": b"unrelated content only here"}

    def test_content_only_maps_cover_registered_non_cohort_families(self) -> None:
        maps = content_only_ablation_scores(self.examples, lambda key: self.contents[key], self.encoder)
        expected = {
            "exact_hash_baseline:default",
            "lexical_fuzzy_baseline:default",
            "whole_document_pooling:default",
            "chunked_shared_encoder:default",
            "normalization_view_variants:default",
            "normalization_view_variants:alternate",
            "chunk_size_overlap_variants:small",
            "chunk_size_overlap_variants:large_overlap",
            "aggregation:top_1",
            "aggregation:coverage_top_k",
        }
        self.assertEqual(set(maps), expected)
        for name, scores in maps.items():
            self.assertEqual(set(scores), {"same", "diff"}, name)
            for value in scores.values():
                self.assertGreaterEqual(value, 0.0, name)
                self.assertLessEqual(value, 1.000001, name)

    def test_exact_hash_and_lexical_baselines_follow_declared_rules(self) -> None:
        maps = content_only_ablation_scores(self.examples, lambda key: self.contents[key], self.encoder)
        self.assertEqual(maps["exact_hash_baseline:default"]["same"], 1.0)
        self.assertEqual(maps["exact_hash_baseline:default"]["diff"], 0.0)
        self.assertEqual(maps["lexical_fuzzy_baseline:default"]["same"], 1.0)
        self.assertLess(maps["lexical_fuzzy_baseline:default"]["diff"], 1.0)
        self.assertAlmostEqual(maps["whole_document_pooling:default"]["same"], 1.0, places=6)
        self.assertAlmostEqual(maps["chunked_shared_encoder:default"]["same"], 1.0, places=6)

    def test_cohort_normalization_requires_scorer_and_peer_references(self) -> None:
        scorer = LinearScorer.load(default_artifact_dir() / "scorer.json")
        maps = content_only_ablation_scores(
            self.examples, lambda key: self.contents[key], self.encoder, scorer=scorer
        )
        self.assertIn("cohort_normalization:off", maps)
        self.assertNotIn("cohort_normalization:on", maps)
        references = {example.example_id: [0.1 * i for i in range(10, 20)] for example in self.examples}
        with_on = content_only_ablation_scores(
            self.examples,
            lambda key: self.contents[key],
            self.encoder,
            scorer=scorer,
            cohort_references=references,
        )
        self.assertIn("cohort_normalization:on", with_on)
        self.assertEqual(with_on["cohort_normalization:on"].keys(), maps["cohort_normalization:off"].keys())


if __name__ == "__main__":
    unittest.main()
