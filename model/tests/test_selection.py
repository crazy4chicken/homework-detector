"""Focused tests for train-split candidate comparison (REQ-044, M1 plan)."""

from __future__ import annotations

import copy
import json
import unittest

from homework_model.debug import default_fixture_path
from homework_model.selection import _select_by_average_precision, compare_candidates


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
        self.assertEqual(self.report["selected_candidate"], "stub_simple_hashing_encoder")
        self.assertEqual(self.report["selection_status"], "unique_highest_average_precision")
        self.assertNotIn("recall_at_k", self.report["selection_rule"])
        self.assertNotIn("vector dimension", self.report["selection_rule"])
        for candidate in self.report["candidates"]:
            self.assertEqual(candidate["status"], "ok")
            self.assertEqual(candidate["compute_cost"]["pairs_scored"], 10)
            self.assertIsNotNone(candidate["metrics"]["average_precision"]["value"])

    def test_comparison_is_deterministic(self) -> None:
        again = compare_candidates(self.fixture)
        self.assertEqual(self.report, again)

    def test_swapping_exchange_sides_preserves_scores_and_selection(self) -> None:
        reversed_rows = copy.deepcopy(self.fixture)
        for example in reversed_rows["examples"]:
            example["left_id"], example["right_id"] = example["right_id"], example["left_id"]
        result = compare_candidates(reversed_rows)
        self.assertEqual(result, self.report)
        self.assertEqual(result["selected_candidate"], self.report["selected_candidate"])

    def test_ap_ties_are_unresolved_and_never_broken_by_proxies_or_candidate_id(self) -> None:
        ranked = [
            {"name": "zeta", "status": "ok", "metrics": {"average_precision": {"value": 0.75}}},
            {"name": "alpha", "status": "ok", "metrics": {"average_precision": {"value": 0.75}}},
            {
                "name": "small_vector",
                "status": "ok",
                "metrics": {
                    "average_precision": {"value": 0.4},
                    "recall_at_k": {"value": 1.0},
                    "precision_at_capacity": {"value": 1.0},
                },
                "vector_dimension": 8,
            },
        ]
        self.assertEqual(
            _select_by_average_precision(ranked),
            (None, "average_precision_tie_unresolved"),
        )
        self.assertEqual(
            _select_by_average_precision(
                [{**ranked[0]}, {**ranked[1], "name": "beta"}]
            ),
            (None, "average_precision_tie_unresolved"),
        )
        self.assertEqual(
            _select_by_average_precision(
                [{"name": "missing", "status": "ok", "metrics": {"average_precision": {"value": None}}}]
            ),
            (None, "average_precision_unavailable"),
        )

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
