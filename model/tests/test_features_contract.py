"""Focused tests for normalized feature computation and missing-signal semantics."""

from __future__ import annotations

import math
import unittest

from homework_model import FeatureError, ValidationError, extract_pair_features, load_encoder
from homework_model.features import (
    extract_pair_features_for_submissions,
    order_pair_texts_by_submission_id,
)
from homework_model.debug import default_artifact_dir


class FeatureContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.encoder = load_encoder(default_artifact_dir() / "encoder.json")

    def test_empty_normalized_content_is_required_signal_unavailable(self) -> None:
        with self.assertRaises(FeatureError) as context:
            extract_pair_features(self.encoder, "   \n\t", "alpha beta gamma")
        self.assertEqual(context.exception.code, "required_signal_unavailable")

    def test_missing_cohort_anomaly_is_zero_with_missingness_flag(self) -> None:
        features = extract_pair_features(self.encoder, "alpha beta gamma", "alpha beta delta")
        self.assertEqual(features["robust_cohort_anomaly"], 0.0)
        self.assertEqual(features["missingness_flag"], 1.0)
        with_reference = extract_pair_features(
            self.encoder,
            "alpha beta gamma",
            "alpha beta delta",
            cohort_reference=[0.1 * index for index in range(10, 20)],
        )
        self.assertEqual(with_reference["missingness_flag"], 0.0)
        self.assertTrue(math.isfinite(with_reference["robust_cohort_anomaly"]))

    def test_nfkc_casefold_and_whitespace_equivalent_texts_have_same_features(self) -> None:
        first = extract_pair_features(self.encoder, "ＡＬＰＨＡ   beta", "alpha beta")
        second = extract_pair_features(self.encoder, "alpha beta", "alpha beta")
        for name, value in second.items():
            if name == "max_cosine":
                self.assertAlmostEqual(first[name], value, places=6)
            else:
                self.assertAlmostEqual(first[name], value)

    def test_pair_sides_are_ordered_by_submission_id_not_exchange_orientation(self) -> None:
        left, right = "Alpha beta gamma delta", "alpha beta completely other"
        self.assertEqual(order_pair_texts_by_submission_id("a", left, "b", right), (left, right))
        self.assertEqual(order_pair_texts_by_submission_id("b", right, "a", left), (left, right))
        self.assertEqual(
            order_pair_texts_by_submission_id("same", left, "same", right), (left, right)
        )
        forward = extract_pair_features_for_submissions(self.encoder, "a", left, "b", right)
        reversed_row = extract_pair_features_for_submissions(self.encoder, "b", right, "a", left)
        self.assertEqual(forward, reversed_row)
        self.assertEqual(len(reversed_row), 5)
        for value in reversed_row.values():
            self.assertTrue(math.isfinite(value))
        # The ordered extractor equals the direct feature computation on ordered texts.
        direct = extract_pair_features(self.encoder, left, right)
        self.assertEqual(reversed_row, direct)

    def test_pair_ordering_rejects_invalid_submission_ids_and_texts(self) -> None:
        for ids in (("", "b"), ("a", ""), (None, "b"), ("a", 3)):
            with self.subTest(ids=ids):
                with self.assertRaises(ValidationError) as context:
                    order_pair_texts_by_submission_id(ids[0], "left", ids[1], "right")  # type: ignore[arg-type]
                self.assertEqual(context.exception.code, "invalid_submission_id")
        for texts in (("left", None), (b"left", "right")):
            with self.subTest(texts=texts):
                with self.assertRaises(ValidationError) as context:
                    order_pair_texts_by_submission_id("a", texts[0], "b", texts[1])  # type: ignore[arg-type]
                self.assertEqual(context.exception.code, "invalid_text")


if __name__ == "__main__":
    unittest.main()
