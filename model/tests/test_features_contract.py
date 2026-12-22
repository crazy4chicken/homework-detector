"""Focused tests for normalized feature computation and missing-signal semantics."""

from __future__ import annotations

import math
import unittest

from homework_model import FeatureError, extract_pair_features, load_encoder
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


if __name__ == "__main__":
    unittest.main()
