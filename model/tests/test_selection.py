"""Focused tests for train-split candidate comparison (REQ-044, M1 plan)."""

from __future__ import annotations

import copy
import json
import unittest

from homework_model.debug import default_fixture_path
from homework_model.selection import compare_candidates


def load_fixture() -> dict:
    return json.loads(default_fixture_path().read_text(encoding="utf-8"))


class CandidateComparisonTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fixture = load_fixture()
        self.report = compare_candidates(self.fixture)

    def test_compares_registered_candidates_on_train_split_only(self) -> None:
        self.assertEqual(self.report["schema"], "homework-model.candidate-comparison/1")
        self.assertEqual(self.report["split"], "train")
        self.assertTrue(self.report["synthetic"])
        names = {candidate["name"] for candidate in self.report["candidates"]}
        self.assertEqual(
            names,
            {
                "exact_hash_baseline",
                "lexical_fuzzy_baseline",
                "stub_simple_hashing_encoder",
                "hashed_ngram_shared_encoder",
                "hashed_ngram_chunked_encoder",
            },
        )
        self.assertIn(self.report["selected_candidate"], names)
        for candidate in self.report["candidates"]:
            self.assertEqual(candidate["status"], "ok")
            self.assertEqual(candidate["compute_cost"]["pairs_scored"], 10)
            self.assertIsNotNone(candidate["metrics"]["average_precision"]["value"])

    def test_comparison_is_deterministic(self) -> None:
        again = compare_candidates(self.fixture)
        self.assertEqual(self.report, again)

    def test_calibration_and_test_records_do_not_affect_selection(self) -> None:
        train_only = copy.deepcopy(self.fixture)
        train_only["examples"] = [
            example for example in train_only["examples"] if example["split"] == "train"
        ]
        result = compare_candidates(train_only)
        self.assertEqual(result, self.report)

        modified = copy.deepcopy(self.fixture)
        for example in modified["examples"]:
            if example["split"] != "train":
                example["label"] = "copying_positive"
        modified["submissions"] = {
            key: (
                {"media_type": value["media_type"], "text": "completely different " + value["text"]}
                if key not in {item["left_id"] for item in modified["examples"] if item["split"] == "train"}
                and key not in {item["right_id"] for item in modified["examples"] if item["split"] == "train"}
                else value
            )
            for key, value in modified["submissions"].items()
        }
        # Only records still referenced by train examples are read; held-out label
        # changes must not alter candidate metrics or selection.
        modified_result = compare_candidates(modified)
        self.assertEqual(modified_result["candidates"], self.report["candidates"])
        self.assertEqual(modified_result["selected_candidate"], self.report["selected_candidate"])


if __name__ == "__main__":
    unittest.main()
