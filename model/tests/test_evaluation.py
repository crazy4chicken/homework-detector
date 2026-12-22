"""Focused evaluator tests (REQ-041–REQ-045, REQ-066)."""

from __future__ import annotations

import hashlib
import json
import unittest

from homework_model import (
    ABLATION_FAMILIES,
    REQUIRED_ABLATION_FAMILIES,
    Calibrator,
    CompanionMetadata,
    DatasetExample,
    EvaluationConfig,
    EvaluationContext,
    EvaluationError,
    EvidenceSpan,
    FeatureError,
    FileContentReference,
    FrozenThreshold,
    PairJoin,
    HardNegativeClass,
    Label,
    LinearScorer,
    ModelEvaluator,
    Split,
    fit_calibrator,
)
from homework_model._canonical import canonical_json, sha256_hex
from homework_model.debug import _encoder_artifact, default_artifact_dir
from homework_model.encoders import HashingEncoder
from homework_model.features import extract_pair_features_for_submissions
from homework_model.scoring import (
    ScoringArtifact,
    V1_FEATURE_NAMES,
    V1_FEATURE_SCHEMA_VERSION,
    V1_MISSINGNESS_RULE,
)


def build_examples() -> list[DatasetExample]:
    return [
        DatasetExample("p1", "l1", "r1", Label.COPYING_POSITIVE, Split.TEST, "g1"),
        DatasetExample("n1", "l1", "r2", Label.UNRELATED_NEGATIVE, Split.TEST, "g1"),
        DatasetExample("p2", "l2", "r3", Label.COPYING_POSITIVE, Split.TEST, "g2"),
        DatasetExample("n2", "l3", "r4", Label.SHARED_SOURCE_NEGATIVE, Split.TEST, "g2"),
        DatasetExample("u1", "l5", "r6", Label.UNCERTAIN, Split.TEST, "g3"),
    ]


SCORES = {"p1": 0.9, "n1": 0.8, "p2": 0.4, "n2": 0.1, "u1": 0.99}
STRATA = {
    "p1": {"modality": "text"},
    "n1": {"modality": "text"},
    "p2": {"modality": "code"},
    "n2": {"modality": "code"},
    "u1": {"modality": "text"},
}


def build_metadata() -> dict[str, CompanionMetadata]:
    return {
        "p1": CompanionMetadata(None, False, "adj-1", "component-1"),
        "n1": CompanionMetadata(None, False, "adj-2", "component-1"),
        "p2": CompanionMetadata(None, False, "adj-3", "component-2"),
        "n2": CompanionMetadata(HardNegativeClass.COMMON_LIBRARY_OR_BOILERPLATE, False, "adj-4", "component-2"),
        "u1": CompanionMetadata(None, True, "adj-5", "component-3"),
    }


def config() -> EvaluationConfig:
    return EvaluationConfig(
        bootstrap_resamples=80,
        bootstrap_seed=7,
        review_budget_k=2,
        review_capacity=2,
        fixed_precision=0.8,
        min_group_size=2,
    )


def build_verified_calibrator(*, supported: bool = True, target_precision: float = 0.9):
    examples = []
    scores = {}
    parts = {}
    components = {}
    for partition in ("fit", "check"):
        for group_index in range(5):
            component = f"{partition}-g{group_index}"
            for item in range(4):
                for label, offset in (
                    (Label.COPYING_POSITIVE, 0.72 + 0.04 * item + 0.01 * group_index),
                    (Label.UNRELATED_NEGATIVE, 0.08 + 0.03 * item + 0.01 * group_index),
                ):
                    example_id = f"{partition}-g{group_index}-{label.value}-{item}"
                    examples.append(
                        DatasetExample(
                            example_id,
                            f"{example_id}-l",
                            f"{example_id}-r",
                            label,
                            Split.CALIBRATION,
                            component,
                        )
                    )
                    scores[example_id] = offset
                    parts[example_id] = partition
                    components[example_id] = component
    calibrator, report = fit_calibrator(
        examples,
        scores,
        calibration_parts=parts,
        component_ids=components,
        min_groups=5 if supported else 6,
        scorer_artifact_id="test-scorer@1",
        scorer_artifact_sha256="a" * 64,
        scorer_schema="homework-model.scoring-artifact/1",
        scorer_features=("test_feature",),
        target_precision=target_precision,
    )
    return calibrator, report


def build_frozen_threshold(
    calibrator: Calibrator,
    *,
    raw_score_threshold: float | None = None,
    target_precision: float | None = None,
    calibration_artifact_id: str | None = None,
    calibration_artifact_sha256: str | None = None,
    provenance: dict | None = None,
    provenance_overrides: dict[str, str] | None = None,
) -> FrozenThreshold:
    report = calibrator.report
    threshold = report.threshold if report is not None else None
    available = threshold is not None and threshold.status == "available"
    if raw_score_threshold is None:
        raw_score_threshold = (
            threshold.raw_score_threshold if available and threshold.raw_score_threshold is not None else 0.75
        )
    if target_precision is None:
        target_precision = threshold.target_precision if threshold is not None else 0.5
    scorer = report.scorer if report is not None else None
    default_provenance = {
        "quality_report_sha256": calibrator.report_sha256 or "",
        "calibration_part": "check",
        "split": "calibration",
        "scorer_artifact_id": scorer.artifact_id if scorer is not None else "test-scorer@1",
        "scorer_artifact_sha256": scorer.artifact_sha256 if scorer is not None else "a" * 64,
        "scorer_schema": scorer.schema if scorer is not None else "homework-model.scoring-artifact/1",
        "achieved_check_precision": (
            format(threshold.achieved_check_precision, ".17g")
            if available and threshold.achieved_check_precision is not None
            else "0"
        ),
    }
    if provenance is None:
        provenance = default_provenance
        if provenance_overrides is not None:
            provenance.update(provenance_overrides)
    return FrozenThreshold(
        raw_score_threshold=raw_score_threshold,
        target_precision=target_precision,
        calibration_artifact_id=calibration_artifact_id or calibrator.artifact_id,
        calibration_artifact_sha256=calibration_artifact_sha256 or calibrator.artifact_sha256,
        provenance=provenance,
    )


class MetricTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples = build_examples()
        self.metadata = build_metadata()
        self.context = EvaluationContext(raw_scores=SCORES, strata=STRATA)
        self.evaluator = ModelEvaluator(context=self.context, config=config(), provenance={"encoder_artifact_id": "enc@1"})

    def test_primary_metrics_match_hand_computed_values(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.metrics["average_precision"].value, (1.0 + 2.0 / 3.0) / 2.0)
        self.assertAlmostEqual(report.metrics["recall_at_k"].value, 0.5)
        self.assertAlmostEqual(report.metrics["precision_at_capacity"].value, 0.5)
        self.assertIsNone(report.metrics["recall_at_fixed_precision"].value)
        self.assertEqual(report.metrics["recall_at_fixed_precision"].status, "unavailable")
        self.assertAlmostEqual(report.metrics["pr_auc"].value, 0.5 + 0.5 * (0.5 + 2.0 / 3.0) / 2.0)
        self.assertEqual(report.metrics["average_precision"].n, 4)
        self.assertEqual(report.precision_target["status"], "unavailable")
        self.assertIn("average_precision", report.precision_target["fallback_to"])
        self.assertIsNone(report.precision_target["recall_at_target_precision"])

    def test_every_primary_metric_has_ci_slice_and_coverage_context(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        for name, estimate in report.metrics.items():
            if name in ("recall_at_fixed_precision", "recall_at_target_precision", "precision_at_target_precision"):
                self.assertEqual(estimate.status, "unavailable", name)
                self.assertIsNone(estimate.value, name)
                continue
            # Only 2 independent groups are present (<5), so intervals must be unavailable.
            self.assertEqual(estimate.status, "ci_unavailable", name)
            self.assertIsNone(estimate.ci_low, name)
            self.assertIsNone(estimate.ci_high, name)
            self.assertEqual(estimate.bootstrap_draws, 80, name)
            self.assertEqual(estimate.valid_draws, 0, name)
        self.assertEqual(report.slices["modality"]["text"]["average_precision"].value, 1.0)
        self.assertEqual(
            report.slices["modality"]["text"]["recall_at_fixed_precision"].status, "unavailable"
        )
        self.assertEqual(set(report.slices["modality"]), {"text", "code"})
        self.assertEqual(report.coverage["mode"], "exhaustive")
        self.assertEqual(report.dataset["n_uncertain_excluded"], 1)
        self.assertEqual(report.dataset["n_usable"], 4)

    def test_evaluation_is_deterministic_and_json_serializable(self) -> None:
        first = self.evaluator.evaluate(self.examples, self.metadata)
        second = self.evaluator.evaluate(self.examples, self.metadata)
        self.assertEqual(first, second)
        payload = json.dumps(first.to_dict(), sort_keys=True)
        self.assertIn("average_precision", payload)
        self.assertEqual(first.provenance["encoder_artifact_id"], "enc@1")
        self.assertEqual(first.provenance["bootstrap_seed"], "7")

    def test_hard_negative_fpr_is_reported_by_class(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        self.assertIn("CommonLibraryOrBoilerplate", report.hard_negative_fpr)
        estimate = report.hard_negative_fpr["CommonLibraryOrBoilerplate"]
        self.assertEqual(estimate.value, 0.0)
        self.assertEqual(estimate.n, 1)
        self.assertEqual(estimate.status, "ok")

    def test_missing_component_id_is_a_typed_metadata_error(self) -> None:
        metadata = dict(self.metadata)
        entry = metadata["p1"]
        metadata["p1"] = CompanionMetadata(
            entry.hard_negative_class, entry.synthetic, entry.adjudication_id
        )
        with self.assertRaises(EvaluationError) as context:
            self.evaluator.evaluate(self.examples, metadata)
        self.assertEqual(context.exception.code, "missing_component_id")

    def test_synthetic_accounting_and_companion_metadata_are_used(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        accounting = report.synthetic_accounting
        self.assertTrue(accounting["supplied"])
        self.assertEqual(accounting["synthetic"], 1)
        self.assertEqual(accounting["real"], 4)
        self.assertEqual(accounting["adjudication_ids"], 5)

    def test_groups_overmerge_metric_uses_independent_units(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        self.assertEqual(report.groups["groups"], 2)
        self.assertEqual(report.groups["large_groups"], 2)
        self.assertIsNotNone(report.groups["overmerge_false_high_risk_rate"])
        self.assertEqual(report.compute_cost["examples_evaluated"], 4)

    def test_missing_scores_and_mixed_splits_and_missing_metadata_errors(self) -> None:
        empty = ModelEvaluator(context=EvaluationContext(), config=config())
        with self.assertRaises(EvaluationError) as missing:
            empty.evaluate(self.examples, self.metadata)
        self.assertEqual(missing.exception.code, "missing_scores")

        mixed = list(self.examples)
        mixed[0] = DatasetExample("p1", "l1", "r1", Label.COPYING_POSITIVE, Split.CALIBRATION, "g1")
        with self.assertRaises(EvaluationError) as mixed_error:
            self.evaluator.evaluate(mixed, self.metadata)
        self.assertEqual(mixed_error.exception.code, "split_lock_violation")

        partial = dict(self.metadata)
        partial.pop("p1")
        with self.assertRaises(EvaluationError) as metadata_error:
            self.evaluator.evaluate(self.examples, partial)
        self.assertEqual(metadata_error.exception.code, "missing_companion_metadata")

    def test_evaluator_does_not_refit_or_rescore_when_scores_are_frozen(self) -> None:
        class CountingScorer:
            artifact_id = "counting-scorer@1"
            artifact_sha256 = "a" * 64

            def __init__(self) -> None:
                self.calls = 0

            def score(self, features: dict[str, float]) -> float:  # pragma: no cover - must not be called
                self.calls += 1
                return 0.0

        scorer = CountingScorer()
        evaluator = ModelEvaluator(
            scorer=scorer,  # type: ignore[arg-type]
            context=EvaluationContext(raw_scores=SCORES, strata=STRATA),
            config=config(),
        )
        report = evaluator.evaluate(self.examples, self.metadata)
        self.assertEqual(scorer.calls, 0)
        self.assertEqual(report.provenance["scorer_artifact_id"], "counting-scorer@1")
        self.assertEqual(report.provenance["scorer_artifact_sha256"], "a" * 64)


class CoverageAndAblationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples = build_examples()
        self.metadata = build_metadata()

    def test_candidate_coverage_is_unknown_without_exhaustive_reference(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            coverage_ledger={"eligible": 10, "evaluated": 4, "not_evaluated": 6},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(report.coverage["status"], "incomplete_coverage")
        self.assertEqual(report.coverage["recall"]["status"], "unknown")
        self.assertEqual(report.coverage["ledger"]["eligible"], 10)

    def test_candidate_recall_uses_explicit_full_pair_counts(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            coverage_ledger={
                "eligible": 5,
                "evaluated": 3,
                "exhaustive_reference_pair_count": 5,
                "exhaustive_reference_mapped_pair_count": 5,
                "exhaustive_reference_unmapped_pair_count": 0,
                "candidate_evaluated_reference_pair_count": 3,
            },
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2", "u1"}),
            candidate_evaluated_ids=frozenset({"p1", "n1", "p2"}),
            exhaustive_reference_complete=True,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.coverage["recall"]["value"], 3.0 / 5.0)
        self.assertEqual(report.coverage["recall"]["n"], 5)
        self.assertEqual(report.coverage["recall"]["status"], "ok")

    def test_candidate_copying_positive_recall_keeps_missed_positives_in_denominator(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2"}),
            candidate_evaluated_ids=frozenset({"p1", "n1"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=True,
            coverage_ledger={
                "eligible": 4,
                "candidate": 2,
                "exhaustive_reference_pair_count": 4,
                "exhaustive_reference_mapped_pair_count": 4,
                "exhaustive_reference_unmapped_pair_count": 0,
                "candidate_evaluated_reference_pair_count": 2,
            },
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.coverage["recall"]["value"], 0.5)
        self.assertAlmostEqual(report.coverage["copying_positive_recall"]["value"], 0.5)
        self.assertEqual(report.coverage["missed_positive_count"], 1)
        self.assertEqual(report.coverage["missed_positive_ids"], ("p2",))

    def test_full_pair_recall_is_not_inferred_from_split_subset(self) -> None:
        subset_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=frozenset({"p1"}),
        )
        subset = ModelEvaluator(context=subset_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertIsNone(subset.coverage["recall"]["value"])
        self.assertEqual(subset.coverage["recall"]["status"], "unknown")
        self.assertIsNone(subset.coverage["copying_positive_recall"]["value"])
        self.assertEqual(subset.coverage["copying_positive_recall"]["status"], "unknown")
        self.assertIsNone(subset.coverage["missed_positive_ids"])

        partial_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            coverage_ledger={"exhaustive_reference_pair_count": 6},
        )
        partial = ModelEvaluator(context=partial_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertIsNone(partial.coverage["recall"]["value"])
        self.assertEqual(partial.coverage["recall"]["status"], "unknown")
        self.assertEqual(partial.coverage["recall"]["n"], 6)

        incomplete_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            coverage_ledger={
                "exhaustive_reference_pair_count": 6,
                "candidate_evaluated_reference_pair_count": 1,
            },
        )
        incomplete = ModelEvaluator(context=incomplete_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertIsNone(incomplete.coverage["recall"]["value"])
        self.assertEqual(incomplete.coverage["recall"]["status"], "unknown")
        self.assertEqual(incomplete.coverage["recall"]["n"], 6)
        self.assertEqual(incomplete.coverage["copying_positive_recall"]["status"], "unknown")

        complete_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=True,
            coverage_ledger={
                "exhaustive_reference_pair_count": 2,
                "exhaustive_reference_mapped_pair_count": 2,
                "exhaustive_reference_unmapped_pair_count": 0,
                "candidate_evaluated_reference_pair_count": 1,
            },
        )
        complete = ModelEvaluator(context=complete_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertAlmostEqual(complete.coverage["recall"]["value"], 1.0 / 2.0)
        self.assertEqual(complete.coverage["recall"]["n"], 2)
        self.assertEqual(complete.coverage["recall"]["status"], "ok")
        self.assertAlmostEqual(complete.coverage["copying_positive_recall"]["value"], 0.5)
        self.assertEqual(complete.coverage["missed_positive_ids"], ("p2",))

    def test_explicit_not_evaluated_is_honored_before_scoring_and_keeps_retrieval_coverage(self) -> None:
        class ForbiddenScorer:
            artifact_id = "forbidden-scorer@1"
            artifact_sha256 = "b" * 64

            def __init__(self) -> None:
                self.calls = 0

            def score(self, features: dict[str, float]) -> float:  # pragma: no cover - must not run
                self.calls += 1
                raise AssertionError("scorer must not run for not_evaluated examples")

        scorer = ForbiddenScorer()
        provider_calls: list[str] = []

        def provider(example: DatasetExample) -> dict[str, float]:
            provider_calls.append(example.example_id)
            raise AssertionError("feature provider must not run for not_evaluated examples")

        context = EvaluationContext(
            raw_scores={"p1": 0.9, "n1": 0.8, "n2": 0.1},
            strata=STRATA,
            mode="candidate",
            not_evaluated_ids=frozenset({"p2"}),
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2"}),
            candidate_evaluated_ids=frozenset({"p1", "n1", "p2", "n2"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=True,
            coverage_ledger={
                "exhaustive_reference_pair_count": 4,
                "exhaustive_reference_mapped_pair_count": 4,
                "exhaustive_reference_unmapped_pair_count": 0,
                "candidate_evaluated_reference_pair_count": 4,
            },
        )
        report = ModelEvaluator(
            scorer=scorer,  # type: ignore[arg-type]
            feature_provider=provider,
            context=context,
            config=config(),
        ).evaluate(self.examples, self.metadata)
        self.assertEqual(scorer.calls, 0)
        self.assertEqual(provider_calls, [])
        self.assertEqual(report.exclusions["not_evaluated"], 1)
        self.assertEqual(report.dataset["n_usable"], 3)
        self.assertEqual(report.metrics["average_precision"].n, 3)
        self.assertAlmostEqual(report.metrics["average_precision"].value, 1.0)
        self.assertAlmostEqual(report.coverage["recall"]["value"], 1.0)
        self.assertEqual(report.coverage["recall"]["n"], 4)
        self.assertAlmostEqual(report.coverage["copying_positive_recall"]["value"], 1.0)
        self.assertEqual(report.coverage["missed_positive_count"], 0)
        self.assertEqual(report.coverage["missed_positive_ids"], ())

    def test_scoreless_evidence_includes_retrieved_and_exhaustive_but_rejects_budget_miss(self) -> None:
        examples = [self.examples[0], self.examples[2]]
        metadata = {key: self.metadata[key] for key in ("p1", "p2")}
        contents = {"p1": b"alpha beta gamma", "p2": b"another sample"}
        hashes = {key: hashlib.sha256(value).hexdigest() for key, value in contents.items()}
        gold = {
            key: (EvidenceSpan("left", 0, len(value), hashes[key], "notes.txt"),)
            for key, value in contents.items()
        }
        predicted = dict(gold)

        def resolve(ref: FileContentReference) -> bytes:
            return contents[ref.example_id]

        candidate_context = EvaluationContext(
            raw_scores={},
            mode="candidate",
            not_evaluated_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=True,
            coverage_ledger={
                "exhaustive_reference_pair_count": 2,
                "exhaustive_reference_mapped_pair_count": 2,
                "exhaustive_reference_unmapped_pair_count": 0,
                "candidate_evaluated_reference_pair_count": 1,
            },
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
        )
        report = ModelEvaluator(context=candidate_context, config=config()).evaluate(examples, metadata)
        self.assertEqual(report.exclusions["not_evaluated"], 2)
        self.assertEqual(report.dataset["n_usable"], 0)
        self.assertAlmostEqual(report.coverage["recall"]["value"], 0.5)
        self.assertAlmostEqual(report.coverage["copying_positive_recall"]["value"], 0.5)
        self.assertEqual(report.coverage["missed_positive_ids"], ("p2",))
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["total_spans"], 2)
        self.assertEqual(report.evidence["gold_spans"], 1)
        self.assertEqual(report.evidence["predicted_spans"], 1)
        self.assertEqual(report.evidence["span_precision"], 1.0)
        self.assertEqual(report.evidence["span_recall"], 1.0)

        exhaustive_context = EvaluationContext(
            raw_scores={},
            mode="exhaustive",
            not_evaluated_ids=frozenset({"p1", "p2"}),
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
        )
        exhaustive = ModelEvaluator(context=exhaustive_context, config=config()).evaluate(
            examples, metadata
        )
        self.assertEqual(exhaustive.exclusions["not_evaluated"], 2)
        self.assertEqual(exhaustive.evidence["total_spans"], 4)
        self.assertEqual(exhaustive.evidence["status"], "ok")

    def test_candidate_coverage_accounts_for_empty_and_unknown_exhaustive_references(self) -> None:
        empty_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset(),
            candidate_evaluated_ids=frozenset({"p1"}),
        )
        empty = ModelEvaluator(context=empty_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertIsNone(empty.coverage["recall"]["value"])
        self.assertEqual(empty.coverage["recall"]["status"], "insufficient_data")
        self.assertIsNone(empty.coverage["copying_positive_recall"]["value"])
        self.assertEqual(empty.coverage["copying_positive_recall"]["status"], "insufficient_data")
        self.assertEqual(empty.coverage["missed_positive_count"], 0)

        unknown_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "p2"}),
            candidate_evaluated_ids=None,
        )
        unknown = ModelEvaluator(context=unknown_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertIsNone(unknown.coverage["recall"]["value"])
        self.assertEqual(unknown.coverage["recall"]["status"], "unknown")
        self.assertEqual(unknown.coverage["recall"]["n"], 0)
        self.assertIsNone(unknown.coverage["copying_positive_recall"]["value"])
        self.assertEqual(unknown.coverage["copying_positive_recall"]["status"], "unknown")
        self.assertIsNone(unknown.coverage["missed_positive_count"])
        self.assertIsNone(unknown.coverage["missed_positive_ids"])

    def test_unmapped_exhaustive_reference_stays_unknown_and_preserves_ledger(self) -> None:
        ledger = {
            "eligible_pairs": 7,
            "evaluated_pairs": 4,
            "partial_pairs": 2,
            "not_evaluated_pairs": 3,
        }
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "ghost"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=False,
            exhaustive_reference_labels_determinate=False,
            coverage_ledger=ledger,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            self.examples, self.metadata
        )
        cover = report.coverage
        self.assertEqual(cover["ledger"], ledger)
        self.assertEqual(cover["recall"]["status"], "unknown")
        self.assertEqual(cover["copying_positive_recall"]["status"], "unknown")
        self.assertIsNone(cover["copying_positive_recall"]["value"])
        self.assertIsNone(cover["missed_positive_count"])
        self.assertIsNone(cover["missed_positive_ids"])
        self.assertEqual(cover["scoring_coverage"]["eligible_examples"], 4)
        self.assertEqual(cover["scoring_coverage"]["evaluated_examples"], 4)
        self.assertEqual(cover["retrieval_coverage"]["reference_examples"], 2)
        self.assertEqual(cover["retrieval_coverage"]["retrieved_examples"], 1)

    def test_exhaustive_incomplete_reference_refuses_recall_claim(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="exhaustive",
            exhaustive_reference_ids=frozenset({"p1"}),
            candidate_evaluated_ids=frozenset({"p1"}),
            exhaustive_reference_complete=False,
            exhaustive_reference_mapped_complete=False,
            exhaustive_reference_labels_determinate=False,
            coverage_ledger={
                "exhaustive_reference_pair_count": 6,
                "candidate_evaluated_reference_pair_count": 1,
                "exhaustive_reference_positive_count": 1,
                "candidate_evaluated_reference_positive_count": 1,
            },
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            self.examples, self.metadata
        )
        cover = report.coverage
        self.assertEqual(cover["status"], "exhaustive")
        self.assertIsNone(cover["recall"]["value"])
        self.assertEqual(cover["recall"]["status"], "unknown")
        self.assertEqual(cover["recall"]["n"], 6)
        self.assertIsNone(cover["copying_positive_recall"]["value"])
        self.assertEqual(cover["copying_positive_recall"]["status"], "unknown")
        self.assertIsNone(cover["missed_positive_count"])
        self.assertIsNone(cover["missed_positive_ids"])

    def test_incomplete_reference_and_indeterminate_labels_do_not_claim_recall(self) -> None:
        ledger = {
            "eligible_pairs": 4,
            "candidate_pairs": 4,
            "exhaustive_reference_pair_count": 4,
            "candidate_evaluated_reference_pair_count": 4,
            "exhaustive_reference_mapped_pair_count": 4,
            "exhaustive_reference_unmapped_pair_count": 0,
            "exhaustive_reference_positive_count": 2,
            "candidate_evaluated_reference_positive_count": 2,
            "exhaustive_reference_indeterminate_label_pair_count": 1,
        }
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2"}),
            candidate_evaluated_ids=frozenset({"p1", "n1", "p2", "n2"}),
            exhaustive_reference_complete=True,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=False,
            exhaustive_reference_indeterminate_label_pair_count=1,
            coverage_ledger=ledger,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            self.examples, self.metadata
        )
        cover = report.coverage
        self.assertEqual(cover["ledger"], ledger)
        self.assertEqual(cover["recall"]["status"], "ok")
        self.assertEqual(cover["copying_positive_recall"]["status"], "unknown")
        self.assertEqual(cover["copying_positive_recall"]["n"], 2)
        self.assertIsNone(cover["missed_positive_count"])
        self.assertIsNone(cover["missed_positive_ids"])
        self.assertEqual(cover["retrieval_coverage"]["indeterminate_label_pair_count"], 1)
        self.assertFalse(cover["retrieval_coverage"]["reference_labels_determinate"])

        incomplete_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2"}),
            candidate_evaluated_ids=frozenset({"p1", "n1", "p2", "n2"}),
            exhaustive_reference_complete=False,
            exhaustive_reference_mapped_complete=True,
            exhaustive_reference_labels_determinate=True,
            coverage_ledger=ledger,
        )
        incomplete = ModelEvaluator(context=incomplete_context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertEqual(incomplete.coverage["ledger"], ledger)
        self.assertEqual(incomplete.coverage["recall"]["status"], "unknown")
        self.assertIsNone(incomplete.coverage["recall"]["value"])
        self.assertEqual(incomplete.coverage["recall"]["n"], 4)
        self.assertEqual(incomplete.coverage["copying_positive_recall"]["status"], "ok")
        self.assertAlmostEqual(
            incomplete.coverage["copying_positive_recall"]["value"], 1.0
        )
        self.assertEqual(incomplete.coverage["missed_positive_ids"], ())

    def test_ablation_registry_has_twelve_required_families(self) -> None:
        self.assertEqual(len(REQUIRED_ABLATION_FAMILIES), 12)
        self.assertIn("cohort_normalization", REQUIRED_ABLATION_FAMILIES)
        self.assertIn("calibration", REQUIRED_ABLATION_FAMILIES)

    def test_complete_ablation_matrix_has_no_missing_families(self) -> None:
        ablation_scores = {
            f"{family}:{variant}": SCORES
            for family, variants in ABLATION_FAMILIES.items()
            for variant in variants
        }
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            ablation_scores=ablation_scores,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(report.ablation_matrix_missing, ())
        self.assertEqual(len(report.ablations), len(ablation_scores))
        for entry in report.ablations.values():
            self.assertEqual(entry["status"], "ok")
            self.assertIsNotNone(entry["metrics"]["average_precision"])
            self.assertEqual(entry["compute_cost"]["examples_scored"], 4)

    def test_ablations_report_metrics_and_missing_families(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            ablation_scores={
                "cohort_normalization:off": SCORES,
                "cohort_normalization:on": SCORES,
            },
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertIn("cohort_normalization:off", report.ablations)
        self.assertIn("cohort_normalization:on", report.ablations)
        self.assertAlmostEqual(
            report.ablations["cohort_normalization:on"]["metrics"]["average_precision"],
            report.metrics["average_precision"].value,
        )
        self.assertNotIn("cohort_normalization", report.ablation_matrix_missing)
        self.assertEqual(len(report.ablation_matrix_missing), 11)
        self.assertEqual(report.ablations["cohort_normalization:on"]["compute_cost"]["examples_scored"], 4)

    def test_unknown_ablation_family_is_rejected(self) -> None:
        context = EvaluationContext(raw_scores=SCORES, ablation_scores={"unknown_family:on": SCORES})
        with self.assertRaises(EvaluationError) as context_error:
            ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(context_error.exception.code, "unknown_ablation_family")

    def test_pair_joins_supply_assignment_and_canonical_tie_key(self) -> None:
        joins = {
            "p1": PairJoin("assignment-a", "pair-1", "swapped"),
            "n1": PairJoin("assignment-a", "pair-2"),
            "p2": PairJoin("assignment-b", "pair-3"),
            "n2": PairJoin("assignment-b", "pair-4"),
            "u1": PairJoin("assignment-c", "pair-5"),
        }
        context = EvaluationContext(raw_scores=SCORES, strata=STRATA, pair_joins=joins)
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.metrics["average_precision"].value, (1.0 + 2.0 / 3.0) / 2.0)
        with self.assertRaises(EvaluationError) as invalid:
            PairJoin("assignment-a", "pair-1", "sideways")
        self.assertEqual(invalid.exception.code, "invalid_pair_join")


class EvidenceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples = [build_examples()[0], build_examples()[1], build_examples()[2]]
        self.metadata = build_metadata()
        self.content = {
            "l1": b"alpha beta gamma",
            "r1": b"alpha beta delta",
            "r2": b"unrelated words",
            "l2": b"another sample",
            "r3": b"another example",
        }

    def resolver(self, submission_id: str) -> bytes:
        return self.content[submission_id]

    def make_context(self, predicted: dict[str, tuple[EvidenceSpan, ...]], gold: dict[str, tuple[EvidenceSpan, ...]]) -> EvaluationContext:
        return EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=lambda reference: self.content[reference.file_id],
        )

    def test_evidence_span_precision_recall_iou_and_validity(self) -> None:
        left_hash = hashlib.sha256(self.content["l1"]).hexdigest()
        right_hash = hashlib.sha256(self.content["r1"]).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, left_hash, "l1"), EvidenceSpan("right", 0, 10, right_hash, "r1"))}
        predicted = {"p1": (EvidenceSpan("left", 0, 10, left_hash, "l1"), EvidenceSpan("right", 0, 10, right_hash, "r1"))}
        report = ModelEvaluator(context=self.make_context(predicted, gold), config=config()).evaluate(
            self.examples, self.metadata
        )
        evidence = report.evidence
        self.assertEqual(evidence["status"], "ok")
        self.assertEqual(evidence["offset_validity"], 1.0)
        self.assertEqual(evidence["hash_validity"], 1.0)
        self.assertEqual(evidence["offset_hash_validity"], 1.0)
        self.assertEqual(evidence["span_precision"], 1.0)
        self.assertEqual(evidence["span_recall"], 1.0)
        self.assertEqual(evidence["mean_iou"], 1.0)
        self.assertEqual(evidence["top_evidence_contains_copied_passage_rate"], 1.0)

    def test_invalid_span_offset_fails_validity(self) -> None:
        left_hash = hashlib.sha256(self.content["l1"]).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, left_hash, "l1"),)}
        predicted = {"p1": (EvidenceSpan("left", 0, 999, left_hash, "l1"),)}
        report = ModelEvaluator(context=self.make_context(predicted, gold), config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertEqual(report.evidence["status"], "failed")
        self.assertLess(report.evidence["offset_validity"], 1.0)

    def test_hash_mismatch_from_resolver_raises_typed_error(self) -> None:
        wrong_hash = "0" * 64
        left_hash = hashlib.sha256(self.content["l1"]).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, wrong_hash, "l1"),)}
        predicted = {"p1": (EvidenceSpan("left", 0, 10, left_hash, "l1"),)}
        with self.assertRaises(EvaluationError) as context:
            ModelEvaluator(context=self.make_context(predicted, gold), config=config()).evaluate(
                self.examples, self.metadata
            )
        self.assertEqual(context.exception.code, "content_hash_mismatch")

    def test_non_utf8_resolver_content_raises_typed_error(self) -> None:
        data = b"\xff\xfe invalid utf8"
        self.content["l1"] = data
        span_hash = hashlib.sha256(data).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, len(data), span_hash, "l1"),)}
        predicted = {"p1": (EvidenceSpan("left", 0, len(data), span_hash, "l1"),)}
        with self.assertRaises(EvaluationError) as context:
            ModelEvaluator(context=self.make_context(predicted, gold), config=config()).evaluate(
                self.examples, self.metadata
            )
        self.assertEqual(context.exception.code, "invalid_utf8")

    def test_evidence_unavailable_without_spans(self) -> None:
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores=SCORES, strata=STRATA), config=config()
        ).evaluate(self.examples, self.metadata)
        self.assertEqual(report.evidence["status"], "unavailable")

    def test_file_aware_evidence_uses_structured_reference(self) -> None:
        left_data = b"alpha beta gamma"
        right_data = b"alpha beta delta"
        left_hash = hashlib.sha256(left_data).hexdigest()
        right_hash = hashlib.sha256(right_data).hexdigest()
        gold = {
            "p1": (
                EvidenceSpan("left", 0, 10, left_hash, "file-left"),
                EvidenceSpan("right", 0, 10, right_hash, "file-right"),
            )
        }
        predicted = {
            "p1": (
                EvidenceSpan("left", 0, 10, left_hash, "file-left"),
                EvidenceSpan("right", 0, 10, right_hash, "file-right"),
            )
        }
        seen: list[tuple[str, str, str, str]] = []

        def resolve(ref: FileContentReference) -> bytes:
            seen.append((ref.example_id, ref.side, ref.file_id, ref.content_sha256))
            self.assertEqual(ref.example_id, "p1")
            return left_data if ref.file_id == "file-left" else right_data

        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["span_precision"], 1.0)
        self.assertEqual(report.evidence["offset_hash_validity"], 1.0)
        self.assertTrue(any(item[2] == "file-left" for item in seen))

    def test_utf8_scalar_boundaries_are_enforced_before_iou(self) -> None:
        data = "café".encode("utf-8")
        digest = hashlib.sha256(data).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, len(data), digest, "café.txt"),)}
        invalid = {"p1": (EvidenceSpan("left", 4, len(data), digest, "café.txt"),)}
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans=gold,
            predicted_spans=invalid,
            file_content_resolver=lambda _reference: data,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            self.examples, self.metadata
        )
        self.assertEqual(report.evidence["status"], "failed")
        self.assertLess(report.evidence["offset_validity"], 1.0)
        self.assertEqual(report.evidence["matched_spans"], 0)

        valid = ModelEvaluator(
            context=EvaluationContext(
                raw_scores=SCORES,
                strata=STRATA,
                gold_spans=gold,
                predicted_spans=gold,
                file_content_resolver=lambda _reference: data,
            ),
            config=config(),
        ).evaluate(self.examples, self.metadata)
        self.assertEqual(valid.evidence["status"], "ok")
        self.assertEqual(valid.evidence["offset_hash_validity"], 1.0)

    def test_file_aware_evidence_rejects_fileless_or_hashless_spans(self) -> None:
        data = b"alpha beta gamma"
        digest = hashlib.sha256(data).hexdigest()
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans={"p1": (EvidenceSpan("left", 0, 10, None, "file-left"),)},
            predicted_spans={"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)},
            file_content_resolver=lambda ref: data,
        )
        with self.assertRaises(EvaluationError) as error:
            ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(error.exception.code, "missing_content_hash")
        context2 = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans={"p1": (EvidenceSpan("left", 0, 10, digest),)},
            predicted_spans={"p1": (EvidenceSpan("left", 0, 10, None, "file-left"),)},
            file_content_resolver=lambda ref: data,
        )
        with self.assertRaises(EvaluationError) as error2:
            ModelEvaluator(context=context2, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(error2.exception.code, "missing_file_id")
        scoped = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans={"p1": (EvidenceSpan("left", 0, 10, digest),)},
            predicted_spans={"p1": (EvidenceSpan("left", 0, 10, digest),)},
            file_content_resolver=lambda ref: data,
            pair_joins={"p1": PairJoin("assignment-a", "pair-1")},
        )
        with self.assertRaises(EvaluationError) as error3:
            ModelEvaluator(context=scoped, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(error3.exception.code, "missing_file_id")
        scoped_hashless = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans={"p1": (EvidenceSpan("left", 0, 10, None, "notes.txt"),)},
            predicted_spans={"p1": (EvidenceSpan("left", 0, 10, digest, "notes.txt"),)},
            file_content_resolver=lambda ref: data,
            pair_joins={"p1": PairJoin("assignment-a", "pair-1")},
        )
        with self.assertRaises(EvaluationError) as error4:
            ModelEvaluator(context=scoped_hashless, config=config()).evaluate(
                self.examples, self.metadata
            )
        self.assertEqual(error4.exception.code, "missing_content_hash")

    def test_swapped_join_file_resolver_uses_original_exchange_submission(self) -> None:
        example = DatasetExample(
            "s1", "z-left", "a-right", Label.COPYING_POSITIVE, Split.TEST, "g1"
        )
        metadata = {"s1": CompanionMetadata(None, False, "adj-s1", "component-s1")}
        submissions = {"z-left": b"alpha beta gamma", "a-right": b"delta epsilon zeta"}
        left_hash = hashlib.sha256(submissions["z-left"]).hexdigest()
        right_hash = hashlib.sha256(submissions["a-right"]).hexdigest()
        gold = {
            "s1": (
                EvidenceSpan("left", 0, 16, left_hash, "notes.txt"),
                EvidenceSpan("right", 0, 16, right_hash, "notes.txt"),
            )
        }
        predicted = gold
        seen: list[tuple[str, str]] = []

        def resolve(ref: FileContentReference) -> bytes:
            seen.append((ref.example_id, ref.side))
            submission_id = example.left_id if ref.side == "left" else example.right_id
            return submissions[submission_id]

        context = EvaluationContext(
            raw_scores={"s1": 0.9},
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
            pair_joins={"s1": PairJoin("assignment-s", "pair-s", "swapped")},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate([example], metadata)
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["hash_validity"], 1.0)
        self.assertEqual(report.evidence["span_precision"], 1.0)
        self.assertEqual(report.evidence["span_recall"], 1.0)
        self.assertEqual(
            sorted(set(seen)),
            [("s1", "left"), ("s1", "right")],
        )

    def test_swapped_join_resolves_exchange_oriented_distinct_files(self) -> None:
        example = DatasetExample(
            "s1", "submission-b", "submission-a", Label.COPYING_POSITIVE, Split.TEST, "g1"
        )
        metadata = {"s1": CompanionMetadata(None, False, "adj-s1", "component-s1")}
        left_data = b"alpha beta gamma"
        right_data = b"delta epsilon zeta"
        left_hash = hashlib.sha256(left_data).hexdigest()
        right_hash = hashlib.sha256(right_data).hexdigest()
        gold = {
            "s1": (
                EvidenceSpan("left", 0, len(left_data), left_hash, "notes.txt"),
                EvidenceSpan("right", 0, len(right_data), right_hash, "notes.txt"),
            )
        }
        predicted = {
            "s1": (
                EvidenceSpan("left", 0, len(left_data), left_hash, "notes.txt"),
                EvidenceSpan("right", 0, len(right_data), right_hash, "notes.txt"),
            )
        }
        seen: list[tuple[str, str, str, str]] = []

        def resolve(ref: FileContentReference) -> bytes:
            seen.append((ref.example_id, ref.side, ref.file_id, ref.content_sha256))
            return left_data if ref.side == "left" else right_data

        context = EvaluationContext(
            raw_scores={"s1": 0.9},
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
            pair_joins={"s1": PairJoin("assignment-s", "pair-s", "swapped")},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate([example], metadata)
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["span_precision"], 1.0)
        self.assertEqual(report.evidence["span_recall"], 1.0)
        self.assertEqual(report.evidence["mean_iou"], 1.0)
        self.assertEqual(
            sorted(set(seen)),
            [
                ("s1", "left", "notes.txt", left_hash),
                ("s1", "right", "notes.txt", right_hash),
            ],
        )

    def test_file_aware_evidence_requires_matching_verified_content_hash(self) -> None:
        example = DatasetExample(
            "s1", "submission-b", "submission-a", Label.COPYING_POSITIVE, Split.TEST, "g1"
        )
        metadata = {"s1": CompanionMetadata(None, False, "adj-s1", "component-s1")}
        left_data = b"alpha beta gamma"
        other_data = b"alpha beta delta"
        left_hash = hashlib.sha256(left_data).hexdigest()
        other_hash = hashlib.sha256(other_data).hexdigest()
        gold = {"s1": (EvidenceSpan("left", 0, len(left_data), left_hash, "notes.txt"),)}
        predicted = {"s1": (EvidenceSpan("left", 0, len(left_data), other_hash, "notes.txt"),)}
        contents = {left_hash: left_data, other_hash: other_data}
        context = EvaluationContext(
            raw_scores={"s1": 0.9},
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=lambda ref: contents[ref.content_sha256],
            pair_joins={"s1": PairJoin("assignment-s", "pair-s", "swapped")},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate([example], metadata)
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["matched_spans"], 0)
        self.assertEqual(report.evidence["span_precision"], 0.0)
        self.assertEqual(report.evidence["span_recall"], 0.0)

    def test_swapped_join_asymmetric_evidence_keeps_direction_and_exact_iou(self) -> None:
        example = DatasetExample(
            "s1", "submission-b", "submission-a", Label.COPYING_POSITIVE, Split.TEST, "g1"
        )
        metadata = {"s1": CompanionMetadata(None, False, "adj-s1", "component-s1")}
        left_data = b"alpha beta gamma"
        right_data = b"alpha beta delta"
        left_hash = hashlib.sha256(left_data).hexdigest()
        right_hash = hashlib.sha256(right_data).hexdigest()
        gold = {
            "s1": (
                EvidenceSpan("left", 0, 10, left_hash, "notes.txt"),
                EvidenceSpan("right", 0, 10, right_hash, "notes.txt"),
            )
        }
        predicted = {"s1": (EvidenceSpan("left", 2, 10, left_hash, "notes.txt"),)}

        def resolve(ref: FileContentReference) -> bytes:
            return left_data if ref.side == "left" else right_data

        context = EvaluationContext(
            raw_scores={"s1": 0.9},
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=resolve,
            pair_joins={"s1": PairJoin("assignment-s", "pair-s", "swapped")},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate([example], metadata)
        evidence = report.evidence
        self.assertEqual(evidence["status"], "ok")
        self.assertEqual(evidence["matched_spans"], 1)
        self.assertEqual(evidence["predicted_spans"], 1)
        self.assertEqual(evidence["gold_spans"], 2)
        self.assertEqual(evidence["span_precision"], 1.0)
        self.assertAlmostEqual(evidence["span_recall"], 0.5)
        self.assertAlmostEqual(evidence["mean_iou"], 0.8)
        self.assertEqual(evidence["top_evidence_contains_copied_passage_rate"], 0.5)

    def test_explicit_empty_predictions_yield_zero_recall_while_missing_output_is_unavailable(self) -> None:
        data = b"alpha beta gamma"
        digest = hashlib.sha256(data).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)}
        resolver = lambda _reference: data

        explicit = ModelEvaluator(
            context=EvaluationContext(
                raw_scores=SCORES,
                strata=STRATA,
                gold_spans=gold,
                predicted_spans={"p1": ()},
                file_content_resolver=resolver,
            ),
            config=config(),
        ).evaluate(self.examples, self.metadata)
        evidence = explicit.evidence
        self.assertEqual(evidence["status"], "ok")
        self.assertEqual(evidence["gold_spans"], 1)
        self.assertEqual(evidence["predicted_spans"], 0)
        self.assertEqual(evidence["matched_spans"], 0)
        self.assertEqual(evidence["span_recall"], 0.0)
        self.assertIsNone(evidence["span_precision"])
        self.assertIsNone(evidence["mean_iou"])
        self.assertEqual(evidence["top_evidence_contains_copied_passage_rate"], 0.0)
        self.assertEqual(evidence["offset_hash_validity"], 1.0)
        self.assertEqual(evidence["excluded_missing_prediction_examples"], 0)

        missing = ModelEvaluator(
            context=EvaluationContext(
                raw_scores=SCORES,
                strata=STRATA,
                gold_spans=gold,
                predicted_spans={},
                file_content_resolver=resolver,
            ),
            config=config(),
        ).evaluate(self.examples, self.metadata)
        self.assertEqual(missing.evidence["status"], "unavailable")
        self.assertEqual(missing.evidence["reason"], "predicted evidence output is missing")
        self.assertEqual(missing.evidence["excluded_missing_prediction_examples"], 1)
        self.assertEqual(
            missing.evidence["exclusion_reason_counts"],
            {"missing_prediction_output": 1},
        )

    def test_mixed_explicit_empty_and_missing_predictions_exclude_only_missing_records(self) -> None:
        examples = [self.examples[0], self.examples[2]]
        contents = {"p1": b"alpha beta gamma", "p2": b"another sample"}
        gold = {
            example_id: (
                EvidenceSpan(
                    "left",
                    0,
                    len(data),
                    hashlib.sha256(data).hexdigest(),
                    f"{example_id}-file",
                ),
            )
            for example_id, data in contents.items()
        }
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans=gold,
            predicted_spans={"p1": ()},
            file_content_resolver=lambda reference: contents[reference.example_id],
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            examples, self.metadata
        )
        evidence = report.evidence
        self.assertEqual(evidence["status"], "ok")
        self.assertEqual(evidence["gold_spans"], 1)
        self.assertEqual(evidence["predicted_spans"], 0)
        self.assertEqual(evidence["span_recall"], 0.0)
        self.assertEqual(evidence["excluded_missing_prediction_examples"], 1)
        self.assertEqual(
            evidence["exclusion_reason_counts"], {"missing_prediction_output": 1}
        )

    def test_skipped_gold_and_evidence_exclusion_counts_are_preserved(self) -> None:
        examples = [self.examples[0], self.examples[2]]
        contents = {"p1": b"alpha beta gamma", "p2": b"another sample"}
        gold = {
            example_id: (
                EvidenceSpan(
                    "left",
                    0,
                    len(data),
                    hashlib.sha256(data).hexdigest(),
                    f"{example_id}-file",
                ),
            )
            for example_id, data in contents.items()
        }
        resolver = lambda reference: contents[reference.example_id]
        explicit = ModelEvaluator(
            context=EvaluationContext(
                raw_scores=SCORES,
                strata=STRATA,
                mode="candidate",
                candidate_evaluated_ids=frozenset({"p1"}),
                gold_spans=gold,
                predicted_spans={"p1": ()},
                file_content_resolver=resolver,
                evidence_exclusions={"not_evaluated_evidence": 2},
            ),
            config=config(),
        ).evaluate(examples, self.metadata)
        evidence = explicit.evidence
        self.assertEqual(evidence["status"], "ok")
        self.assertEqual(evidence["gold_spans"], 1)
        self.assertEqual(evidence["predicted_spans"], 0)
        self.assertEqual(evidence["span_recall"], 0.0)
        self.assertEqual(evidence["excluded_missing_prediction_examples"], 0)
        self.assertEqual(evidence["excluded_skipped_gold_examples"], 1)
        self.assertEqual(
            evidence["exclusion_reason_counts"],
            {"not_evaluated_evidence": 2, "skipped_gold": 1},
        )

        missing = ModelEvaluator(
            context=EvaluationContext(
                raw_scores=SCORES,
                strata=STRATA,
                mode="candidate",
                candidate_evaluated_ids=frozenset({"p1"}),
                gold_spans=gold,
                predicted_spans={},
                file_content_resolver=resolver,
                evidence_exclusions={"not_evaluated_evidence": 2},
            ),
            config=config(),
        ).evaluate(examples, self.metadata)
        self.assertEqual(missing.evidence["status"], "unavailable")
        self.assertEqual(missing.evidence["reason"], "predicted evidence output is missing")
        self.assertEqual(missing.evidence["excluded_missing_prediction_examples"], 1)
        self.assertEqual(missing.evidence["excluded_skipped_gold_examples"], 1)
        self.assertEqual(
            missing.evidence["exclusion_reason_counts"],
            {
                "not_evaluated_evidence": 2,
                "missing_prediction_output": 1,
                "skipped_gold": 1,
            },
        )

    def test_swapped_orientation_remaps_evidence_sides(self) -> None:
        data = b"alpha beta gamma"
        digest = hashlib.sha256(data).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)}
        predicted = {"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)}
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            gold_spans=gold,
            predicted_spans=predicted,
            file_content_resolver=lambda ref: data,
            pair_joins={"p1": PairJoin("assignment-a", "pair-1", "swapped")},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertEqual(report.evidence["status"], "ok")
        self.assertEqual(report.evidence["span_precision"], 1.0)


class ProtocolAndIntegrityTests(unittest.TestCase):
    def test_evaluator_conforms_to_protocol_and_does_not_mutate_inputs(self) -> None:
        from homework_model import Evaluator

        examples = build_examples()
        before = list(examples)
        scores = dict(SCORES)
        evaluator = ModelEvaluator(context=EvaluationContext(raw_scores=scores, strata=STRATA), config=config())
        self.assertIsInstance(evaluator, Evaluator)
        evaluator.evaluate(examples, build_metadata())
        self.assertEqual(examples, before)
        self.assertEqual(scores, SCORES)

    def test_frozen_scorer_provenance_is_reported_and_unchanged(self) -> None:
        scorer = LinearScorer.load(default_artifact_dir() / "scorer.json")
        before = scorer.artifact_sha256
        evaluator = ModelEvaluator(
            scorer=scorer,
            context=EvaluationContext(raw_scores=SCORES, strata=STRATA),
            config=config(),
        )
        report = evaluator.evaluate(build_examples(), build_metadata())
        self.assertEqual(scorer.artifact_sha256, before)
        self.assertEqual(report.provenance["scorer_artifact_sha256"], before)
        self.assertEqual(report.provenance["evaluator_version"], "1.1.0")


class FeatureProviderScoringTests(unittest.TestCase):
    """v1 scorer + content-derived provider path in the frozen evaluator."""

    @classmethod
    def setUpClass(cls) -> None:
        encoder_artifact = _encoder_artifact()
        cls.encoder = HashingEncoder(
            encoder_artifact, sha256_hex(canonical_json(encoder_artifact.to_dict()))
        )
        cls.scorer = LinearScorer.from_artifact(
            ScoringArtifact(
                artifact_id="test-v1-scorer@1",
                version="1",
                features=V1_FEATURE_NAMES,
                weights=(0.1, 0.1, 0.1, 0.0, 0.2),
                bias=-0.5,
                feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
                missingness_rule=V1_MISSINGNESS_RULE,
            )
        )
        cls.texts = {
            "a": "Alpha beta gamma delta epsilon",
            "b": "Alpha beta gamma delta epsilon",
            "c": "unrelated content only here",
            "d": "   \n\t ",
            "e": "another entirely different passage",
        }

    def _examples_and_metadata(self):
        rows = [
            ("p-good", "a", "b", Label.COPYING_POSITIVE, Split.TEST, "g1"),
            ("n-good", "a", "e", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
            ("nan", "a", "c", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
            ("missing", "a", "c", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
            ("blank", "a", "d", Label.COPYING_POSITIVE, Split.TEST, "g3"),
            ("declared", "a", "b", Label.COPYING_POSITIVE, Split.TEST, "g4"),
        ]
        examples = [
            DatasetExample(eid, left, right, label, split, group)
            for eid, left, right, label, split, group in rows
        ]
        metadata = {
            eid: CompanionMetadata(None, False, f"adj-{eid}", f"component-{eid}")
            for eid, *_ in rows
        }
        return examples, metadata

    def _provider(self, *, called: list[str] | None = None):
        def provider(example: DatasetExample) -> dict[str, float]:
            if called is not None:
                called.append(example.example_id)
            if example.example_id == "blank":
                return extract_pair_features_for_submissions(
                    self.encoder, example.left_id, "", example.right_id, ""
                )
            features = extract_pair_features_for_submissions(
                self.encoder,
                example.left_id,
                self.texts[example.left_id],
                example.right_id,
                self.texts[example.right_id],
            )
            if example.example_id == "nan":
                features["max_cosine"] = float("nan")
            elif example.example_id == "missing":
                del features["max_cosine"]
            return features

        return provider

    def test_legacy_or_declaration_free_scorer_is_rejected_before_provider_runs(self) -> None:
        called: list[str] = []
        legacy = LinearScorer.load(default_artifact_dir() / "scorer.json")
        examples, metadata = self._examples_and_metadata()
        with self.assertRaises(EvaluationError) as context:
            ModelEvaluator(
                scorer=legacy,
                feature_provider=self._provider(called=called),
                config=EvaluationConfig(bootstrap_resamples=0),
            ).evaluate([examples[0]], {examples[0].example_id: metadata[examples[0].example_id]})
        self.assertEqual(context.exception.code, "scorer_not_v1_compatible")
        self.assertEqual(called, [])
        # Frozen raw scores remain the explicit score path and are not rescored.
        report = ModelEvaluator(
            scorer=legacy,
            context=EvaluationContext(raw_scores={"p-good": 0.9, "n-good": 0.1}),
            config=EvaluationConfig(bootstrap_resamples=0),
        ).evaluate([examples[0], examples[1]], {key: metadata[key] for key in ("p-good", "n-good")})
        self.assertEqual(report.exclusions["not_evaluated"], 0)
        self.assertEqual(report.dataset["n_usable"], 2)

    def test_v1_provider_scores_complete_rows_and_types_missing_signals(self) -> None:
        examples, metadata = self._examples_and_metadata()
        called: list[str] = []
        report = ModelEvaluator(
            scorer=self.scorer,
            feature_provider=self._provider(called=called),
            context=EvaluationContext(not_evaluated_ids=frozenset({"declared"})),
            config=EvaluationConfig(bootstrap_resamples=10),
            provenance={"encoder_artifact_id": self.encoder.artifact_id},
        ).evaluate(examples, metadata)
        self.assertEqual(called, ["p-good", "n-good", "nan", "missing", "blank"])
        self.assertEqual(
            report.not_evaluated_reasons,
            {
                "blank": "required_signal_unavailable",
                "declared": "declared_not_evaluated",
                "missing": "required_signal_unavailable",
                "nan": "required_signal_unavailable",
            },
        )
        self.assertEqual(report.exclusions["not_evaluated"], 4)
        self.assertEqual(report.dataset["n_usable"], 2)
        self.assertEqual(report.metrics["average_precision"].n, 2)
        self.assertAlmostEqual(report.metrics["average_precision"].value, 1.0)
        scoring = report.coverage["scoring_coverage"]
        self.assertEqual(scoring["eligible_examples"], 6)
        self.assertEqual(scoring["evaluated_examples"], 2)
        self.assertEqual(scoring["excluded_examples"], 4)
        self.assertEqual(
            scoring["not_evaluated_by_reason"],
            {
                "declared_not_evaluated": 1,
                "required_signal_unavailable": 3,
            },
        )
        self.assertEqual(report.provenance["scorer_artifact_id"], "test-v1-scorer@1")
        self.assertEqual(report.provenance["scorer_artifact_sha256"], self.scorer.artifact_sha256)
        self.assertEqual(report.provenance["encoder_artifact_id"], self.encoder.artifact_id)
        serialized = report.to_dict()
        self.assertEqual(serialized["not_evaluated_reasons"], dict(report.not_evaluated_reasons))
        self.assertEqual(
            serialized["coverage"]["scoring_coverage"]["not_evaluated_by_reason"],
            scoring["not_evaluated_by_reason"],
        )
        # A complete record with anomaly unavailable is scored as 0 + flag=1 by
        # a v1 scorer, not silently dropped or treated as low risk.
        flag_features = self._provider()(examples[0])
        self.assertEqual(flag_features["missingness_flag"], 1.0)
        self.assertEqual(flag_features["robust_cohort_anomaly"], 0.0)
        self.assertIsInstance(self.scorer.score(flag_features), float)

    def test_unknown_feature_and_wrong_scorer_contract_remain_typed_errors(self) -> None:
        examples, metadata = self._examples_and_metadata()
        first = examples[:1]
        base = {name: 0.5 for name in V1_FEATURE_NAMES}
        malformed_cases = [
            ("missing_anomaly", {k: v for k, v in base.items() if k != "robust_cohort_anomaly"}, "missing_feature"),
            ("missing_flag", {k: v for k, v in base.items() if k != "missingness_flag"}, "missing_feature"),
            ("nan_anomaly", {**base, "robust_cohort_anomaly": float("nan")}, "non_finite_feature"),
            ("nan_flag", {**base, "missingness_flag": float("nan")}, "non_finite_feature"),
            ("bool_value", {**base, "max_cosine": True}, "invalid_feature_value"),
            ("string_value", {**base, "max_cosine": "0.5"}, "invalid_feature_value"),
            ("none_value", {**base, "max_cosine": None}, "invalid_feature_value"),
            ("not_mapping", ["not", "a", "mapping"], "invalid_features"),
        ]
        for label, features, code in malformed_cases:
            with self.subTest(label=label):
                with self.assertRaises(FeatureError) as malformed:
                    ModelEvaluator(
                        scorer=self.scorer,
                        feature_provider=lambda _example, features=features: features,
                        config=EvaluationConfig(bootstrap_resamples=0),
                    ).evaluate(first, {"p-good": metadata["p-good"]})
                self.assertEqual(malformed.exception.code, code)
                self.assertEqual(getattr(malformed.exception, "category", None), "feature")

        # Malformed numeric values cannot hide behind a different missing or
        # non-finite required signal.
        for label, features in (
            (
                "missing_cosine_with_bool_jaccard",
                {k: v for k, v in base.items() if k != "max_cosine"} | {"max_char5_jaccard": True},
            ),
            (
                "nan_cosine_with_string_coverage",
                {**base, "max_cosine": float("nan"), "bilateral_min_coverage": "bad"},
            ),
        ):
            with self.subTest(label=label):
                with self.assertRaises(FeatureError):
                    ModelEvaluator(
                        scorer=self.scorer,
                        feature_provider=lambda _example, features=features: features,
                        config=EvaluationConfig(bootstrap_resamples=0),
                    ).evaluate(first, {"p-good": metadata["p-good"]})

        # Absent or non-finite required non-anomaly signals are unavailability,
        # not malformed records: no raw score is emitted and the row is counted
        # as typed not_evaluated with required_signal_unavailable.
        unavailable_cases = [
            ("missing_required", {k: v for k, v in base.items() if k != "max_cosine"}),
            ("nan_required", {**base, "max_cosine": float("nan")}),
            ("inf_required", {**base, "max_cosine": float("inf")}),
            ("finite_anomaly_absent_required", {"robust_cohort_anomaly": 0.0, "missingness_flag": 1.0}),
            ("empty_mapping", {}),
        ]
        for label, features in unavailable_cases:
            with self.subTest(label=label):
                report = ModelEvaluator(
                    scorer=self.scorer,
                    feature_provider=lambda _example, features=features: features,
                    config=EvaluationConfig(bootstrap_resamples=0),
                ).evaluate(first, {"p-good": metadata["p-good"]})
                self.assertEqual(
                    report.not_evaluated_reasons, {"p-good": "required_signal_unavailable"}
                )
                self.assertEqual(report.exclusions["not_evaluated"], 1)
                self.assertEqual(report.dataset["n_usable"], 0)
                self.assertEqual(report.metrics["average_precision"].status, "insufficient_data")
                self.assertIsNone(report.metrics["average_precision"].value)
                self.assertEqual(report.coverage["scoring_coverage"]["evaluated_examples"], 0)
                self.assertEqual(
                    report.coverage["scoring_coverage"]["not_evaluated_by_reason"],
                    {"required_signal_unavailable": 1},
                )

        def unknown_provider(_example):
            return {**self._provider()(_example), "author_id": 1.0}

        with self.assertRaises(FeatureError) as bad:
            ModelEvaluator(
                scorer=self.scorer,
                feature_provider=unknown_provider,
                config=EvaluationConfig(bootstrap_resamples=0),
            ).evaluate(first, {k: metadata[k] for k in ("p-good",)})
        self.assertEqual(bad.exception.code, "unknown_feature")
        self.assertEqual(getattr(bad.exception, "category", None), "feature")

        mismatched = LinearScorer.from_artifact(
            ScoringArtifact("wrong-names@1", "1", ("max_cosine", "missingness_flag"), (0.1, 0.0), 0.0)
        )
        with self.assertRaises(EvaluationError) as wrong:
            ModelEvaluator(
                scorer=mismatched,
                feature_provider=self._provider(),
                config=EvaluationConfig(bootstrap_resamples=0),
            ).evaluate(first, {k: metadata[k] for k in ("p-good",)})
        self.assertEqual(wrong.exception.code, "scorer_not_v1_compatible")


class AmendedContractTests(unittest.TestCase):
    def _examples_groups(self, n_groups: int = 5, per_group: int = 2):
        examples = []
        metadata = {}
        scores = {}
        assignments = {}
        for group_index in range(n_groups):
            for item_index in range(per_group):
                example_id = f"g{group_index}-{item_index}"
                positive = item_index % 2 == 0
                examples.append(
                    DatasetExample(
                        example_id,
                        f"{example_id}-l",
                        f"{example_id}-r",
                        Label.COPYING_POSITIVE if positive else Label.UNRELATED_NEGATIVE,
                        Split.TEST,
                        f"group-{group_index}",
                    )
                )
                metadata[example_id] = CompanionMetadata(None, False, f"adj-{example_id}", f"component-{group_index}")
                scores[example_id] = (0.85 - 0.02 * group_index) if positive else (0.15 + 0.01 * group_index)
                assignments[example_id] = "assignment-a"
        return examples, metadata, scores, assignments

    def test_default_bootstrap_contract_is_1000_draws_seed_42_and_90_percent_target(self) -> None:
        default = EvaluationConfig()
        self.assertEqual(default.bootstrap_resamples, 1000)
        self.assertEqual(default.bootstrap_seed, 42)
        self.assertEqual(default.fixed_precision, 0.90)
        self.assertEqual(default.review_budget_k, 10)
        self.assertEqual(default.confidence_level, 0.95)

    def test_frozen_threshold_controls_recall_and_precision_at_target(self) -> None:
        calibrator, calibration_report = build_verified_calibrator(target_precision=0.9)
        self.assertEqual(calibration_report.threshold.status, "available")
        threshold = build_frozen_threshold(calibrator)
        cutoff = threshold.raw_score_threshold
        target = threshold.target_precision
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            frozen_threshold=threshold,
        )
        report = ModelEvaluator(calibrator=calibrator, context=context, config=config()).evaluate(
            build_examples(), build_metadata()
        )
        eligible_ids = ("p1", "n1", "p2", "n2")
        positives = {"p1", "p2"}
        flagged = {key for key in eligible_ids if SCORES[key] >= cutoff}
        expected_recall = len(flagged & positives) / len(positives)
        expected_precision = (
            len(flagged & positives) / len(flagged) if flagged else None
        )
        expected_status = (
            "met"
            if expected_precision is not None and expected_precision >= target
            else ("unavailable" if expected_precision is None else "target_unmet")
        )
        self.assertEqual(report.precision_target["status"], expected_status)
        self.assertEqual(report.precision_target["raw_score_threshold"], cutoff)
        self.assertEqual(report.precision_target["calibration_artifact_id"], calibrator.artifact_id)
        self.assertEqual(
            report.precision_target["calibration_artifact_sha256"], calibrator.artifact_sha256
        )
        self.assertAlmostEqual(report.metrics["recall_at_target_precision"].value, expected_recall)
        if expected_precision is not None:
            self.assertAlmostEqual(
                report.metrics["precision_at_target_precision"].value, expected_precision
            )
        self.assertAlmostEqual(report.metrics["recall_at_fixed_precision"].value, expected_recall)
        self.assertTrue(report.calibration["quality_verified"])
        for modality, ids, positive_ids in (
            ("text", ("p1", "n1"), {"p1"}),
            ("code", ("p2", "n2"), {"p2"}),
        ):
            slice_flagged = {key for key in ids if SCORES[key] >= cutoff}
            expected_slice_recall = len(slice_flagged & positive_ids) / len(positive_ids)
            expected_slice_precision = (
                len(slice_flagged & positive_ids) / len(slice_flagged)
                if slice_flagged
                else None
            )
            self.assertAlmostEqual(
                report.slices["modality"][modality]["recall_at_target_precision"].value,
                expected_slice_recall,
            )
            if expected_slice_precision is None:
                self.assertIsNone(
                    report.slices["modality"][modality]["precision_at_target_precision"].value
                )
            else:
                self.assertAlmostEqual(
                    report.slices["modality"][modality]["precision_at_target_precision"].value,
                    expected_slice_precision,
                )

        met_scores = {
            **SCORES,
            "p1": cutoff + 1.0,
            "p2": cutoff + 0.5,
            "n1": cutoff - 1.0,
            "n2": cutoff - 2.0,
            "u1": 0.0,
        }
        met = ModelEvaluator(
            calibrator=calibrator,
            context=EvaluationContext(
                raw_scores=met_scores, strata=STRATA, frozen_threshold=threshold
            ),
            config=config(),
        ).evaluate(build_examples(), build_metadata())
        self.assertEqual(met.precision_target["status"], "met")
        self.assertAlmostEqual(met.metrics["precision_at_target_precision"].value, 1.0)
        self.assertAlmostEqual(met.metrics["recall_at_target_precision"].value, 1.0)
        self.assertEqual(met.precision_target["fallback_to"], [])

        unmet_scores = {
            **SCORES,
            "p1": cutoff - 1.0,
            "p2": cutoff - 0.5,
            "n1": cutoff + 1.0,
            "n2": cutoff - 0.5,
            "u1": 0.0,
        }
        unmet = ModelEvaluator(
            calibrator=calibrator,
            context=EvaluationContext(
                raw_scores=unmet_scores, strata=STRATA, frozen_threshold=threshold
            ),
            config=config(),
        ).evaluate(build_examples(), build_metadata())
        self.assertEqual(unmet.precision_target["status"], "target_unmet")
        self.assertAlmostEqual(unmet.metrics["precision_at_target_precision"].value, 0.0)
        self.assertAlmostEqual(unmet.metrics["recall_at_target_precision"].value, 0.0)
        self.assertEqual(unmet.precision_target["fallback_to"], [])

    def test_frozen_threshold_provenance_mismatch_is_rejected(self) -> None:
        calibrator, _ = build_verified_calibrator()
        base = build_frozen_threshold(calibrator)
        invalid_thresholds = [
            build_frozen_threshold(
                calibrator,
                provenance_overrides={"quality_report_sha256": "0" * 64},
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"calibration_part": "fit"}
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"split": "test"}
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"achieved_check_precision": "0"}
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"scorer_artifact_id": "other@1"}
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"scorer_artifact_sha256": "b" * 64}
            ),
            build_frozen_threshold(
                calibrator, provenance_overrides={"scorer_schema": "other-schema"}
            ),
            build_frozen_threshold(
                calibrator, raw_score_threshold=base.raw_score_threshold + 0.01
            ),
            build_frozen_threshold(
                calibrator, target_precision=base.target_precision / 2.0
            ),
            build_frozen_threshold(calibrator, calibration_artifact_id="other-calibrator@1"),
            build_frozen_threshold(calibrator, calibration_artifact_sha256="f" * 64),
        ]
        for threshold in invalid_thresholds:
            with self.subTest(provenance=dict(threshold.provenance)):
                context = EvaluationContext(
                    raw_scores=SCORES, strata=STRATA, frozen_threshold=threshold
                )
                with self.assertRaises(EvaluationError) as error:
                    ModelEvaluator(
                        calibrator=calibrator, context=context, config=config()
                    ).evaluate(build_examples(), build_metadata())
                self.assertEqual(error.exception.code, "frozen_threshold_provenance_mismatch")

        no_calibrator_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            frozen_threshold=base,
        )
        with self.assertRaises(EvaluationError) as error:
            ModelEvaluator(context=no_calibrator_context, config=config()).evaluate(
                build_examples(), build_metadata()
            )
        self.assertEqual(error.exception.code, "frozen_threshold_provenance_mismatch")

    def test_frozen_threshold_without_supported_verified_quality_is_unavailable(self) -> None:
        calibrator, _ = build_verified_calibrator(supported=False)
        threshold = build_frozen_threshold(calibrator)
        report = ModelEvaluator(
            calibrator=calibrator,
            context=EvaluationContext(
                raw_scores=SCORES, strata=STRATA, frozen_threshold=threshold
            ),
            config=config(),
        ).evaluate(build_examples(), build_metadata())
        self.assertEqual(report.precision_target["status"], "unavailable")
        self.assertEqual(
            report.precision_target["reason"], "calibration_quality_unavailable"
        )
        self.assertEqual(
            report.precision_target["fallback_output"], "ordinal_uncalibrated_only"
        )
        self.assertIn("average_precision", report.precision_target["fallback_to"])
        self.assertIsNone(report.metrics["recall_at_target_precision"].value)
        self.assertEqual(
            report.metrics["recall_at_target_precision"].status, "unavailable"
        )
        self.assertIsNone(report.metrics["precision_at_target_precision"].value)
        self.assertIsNone(report.metrics["recall_at_fixed_precision"].value)
        self.assertNotIn("raw_score_threshold", report.precision_target)
        self.assertNotIn("calibration_artifact_id", report.precision_target)
        self.assertFalse(report.calibration["quality_verified"])

    def test_unverified_calibration_report_does_not_claim_quality_or_threshold(self) -> None:
        calibrator, report = build_verified_calibrator()
        unverified = Calibrator(calibrator.artifact, calibrator.artifact_sha256, report=report)
        threshold = build_frozen_threshold(calibrator)
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            frozen_threshold=threshold,
        )
        result = ModelEvaluator(
            calibrator=unverified, context=context, config=config()
        ).evaluate(build_examples(), build_metadata())
        self.assertFalse(result.calibration["quality_verified"])
        self.assertNotIn("quality", result.calibration)
        self.assertEqual(result.precision_target["status"], "unavailable")
        self.assertEqual(result.precision_target["reason"], "calibration_quality_unavailable")

        with self.assertRaises(EvaluationError) as error:
            ModelEvaluator(context=context, config=config()).evaluate(
                build_examples(), build_metadata()
            )
        self.assertEqual(error.exception.code, "frozen_threshold_provenance_mismatch")

        without_threshold = ModelEvaluator(
            context=EvaluationContext(raw_scores=SCORES, strata=STRATA),
            config=config(),
        ).evaluate(build_examples(), build_metadata())
        self.assertEqual(without_threshold.precision_target["status"], "unavailable")
        self.assertEqual(
            without_threshold.precision_target["reason"], "no_verified_frozen_threshold"
        )
        self.assertIsNone(without_threshold.metrics.get("recall_at_target_precision"))

    def test_precision_target_unavailable_on_calibration_uses_fallback(self) -> None:
        examples = build_examples()
        metadata = build_metadata()
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            target_precision_available_on_calibration=False,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(examples, metadata)
        self.assertEqual(report.precision_target["status"], "unavailable_on_calibration")
        self.assertEqual(report.precision_target["fallback_output"], "ordinal_uncalibrated_only")
        self.assertIn("average_precision", report.precision_target["fallback_to"])
        self.assertIsNone(report.metrics["recall_at_fixed_precision"].value)
        self.assertEqual(report.metrics["recall_at_fixed_precision"].status, "unavailable_on_calibration")

    def test_calibration_available_without_verified_threshold_is_unavailable_not_met(self) -> None:
        examples = [
            DatasetExample("p", "p-l", "p-r", Label.COPYING_POSITIVE, Split.TEST, "g1"),
            DatasetExample("n", "n-l", "n-r", Label.UNRELATED_NEGATIVE, Split.TEST, "g2"),
        ]
        metadata = {
            "p": CompanionMetadata(None, False, "adj-p", "component-p"),
            "n": CompanionMetadata(None, False, "adj-n", "component-n"),
        }
        context = EvaluationContext(
            raw_scores={"p": 0.5, "n": 0.9},
            target_precision_available_on_calibration=True,
        )
        report = ModelEvaluator(
            context=context,
            config=EvaluationConfig(bootstrap_resamples=0, fixed_precision=0.90),
        ).evaluate(examples, metadata)
        self.assertEqual(report.precision_target["status"], "unavailable")
        self.assertEqual(report.precision_target["reason"], "no_verified_frozen_threshold")
        self.assertIn("average_precision", report.precision_target["fallback_to"])
        self.assertIsNone(report.metrics["recall_at_fixed_precision"].value)
        self.assertEqual(report.metrics["recall_at_fixed_precision"].status, "unavailable")

    def test_five_groups_yield_deterministic_bootstrap_ci(self) -> None:
        examples, metadata, scores, assignments = self._examples_groups()
        context = EvaluationContext(raw_scores=scores, assignments=assignments)
        cfg = EvaluationConfig(bootstrap_resamples=40, bootstrap_seed=42, review_budget_k=10)
        first = ModelEvaluator(context=context, config=cfg).evaluate(examples, metadata)
        second = ModelEvaluator(context=context, config=cfg).evaluate(examples, metadata)
        self.assertEqual(first, second)
        estimate = first.metrics["average_precision"]
        self.assertEqual(estimate.status, "ok")
        self.assertIsNotNone(estimate.ci_low)
        self.assertIsNotNone(estimate.ci_high)
        self.assertEqual(estimate.bootstrap_draws, 40)
        self.assertGreater(estimate.valid_draws, 0)
        self.assertEqual(first.metrics["precision_at_k_per_assignment"].value, 0.5)
        self.assertEqual(first.metrics["recall_at_k_per_assignment"].value, 1.0)

    def test_bootstrap_groups_use_component_id_not_source_group_id(self) -> None:
        examples, metadata, scores, assignments = self._examples_groups()
        for example in examples:
            entry = metadata[example.example_id]
            metadata[example.example_id] = CompanionMetadata(
                entry.hard_negative_class, entry.synthetic, entry.adjudication_id, "one-component"
            )
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores=scores, assignments=assignments),
            config=EvaluationConfig(bootstrap_resamples=20, bootstrap_seed=42),
        ).evaluate(examples, metadata)
        estimate = report.metrics["average_precision"]
        self.assertEqual(estimate.status, "ci_unavailable")
        self.assertEqual(estimate.valid_draws, 0)

    def test_synthetic_examples_are_excluded_from_test_metrics_and_counted(self) -> None:
        examples, metadata, scores, assignments = self._examples_groups()
        metadata["g0-0"] = CompanionMetadata(None, True, "adj-g0-0", "component-g0-0")
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores=scores, assignments=assignments),
            config=EvaluationConfig(bootstrap_resamples=10, bootstrap_seed=42),
        ).evaluate(examples, metadata)
        self.assertEqual(report.exclusions["synthetic"], 1)
        self.assertEqual(report.dataset["n_usable"], len(examples) - 1)
        self.assertEqual(report.dataset["n_synthetic_excluded"], 1)

    def test_synthetic_examples_are_excluded_from_calibration_and_test_metrics(self) -> None:
        for split in (Split.CALIBRATION, Split.TEST):
            with self.subTest(split=split.value):
                examples = [
                    DatasetExample("p", "p-l", "p-r", Label.COPYING_POSITIVE, split, "g1"),
                    DatasetExample("n", "n-l", "n-r", Label.UNRELATED_NEGATIVE, split, "g2"),
                    DatasetExample("s", "s-l", "s-r", Label.COPYING_POSITIVE, split, "g3"),
                ]
                metadata = {
                    "p": CompanionMetadata(None, False, "adj-p", "component-p"),
                    "n": CompanionMetadata(None, False, "adj-n", "component-n"),
                    "s": CompanionMetadata(None, True, "adj-s", "component-s"),
                }
                scores = {"p": 0.9, "n": 0.1, "s": 0.99}
                report = ModelEvaluator(
                    context=EvaluationContext(raw_scores=scores),
                    config=EvaluationConfig(bootstrap_resamples=10),
                ).evaluate(examples, metadata)
                self.assertEqual(report.exclusions["synthetic"], 1)
                self.assertEqual(report.dataset["n_usable"], 2)
                self.assertEqual(report.metrics["average_precision"].n, 2)
                self.assertAlmostEqual(report.metrics["average_precision"].value, 1.0)
                self.assertEqual(report.synthetic_accounting["synthetic"], 1)
        # Authorized synthetic train-only supplements remain usable on train.
        train_examples = [
            DatasetExample("p", "p-l", "p-r", Label.COPYING_POSITIVE, Split.TRAIN, "g1"),
            DatasetExample("n", "n-l", "n-r", Label.UNRELATED_NEGATIVE, Split.TRAIN, "g2"),
            DatasetExample("s", "s-l", "s-r", Label.COPYING_POSITIVE, Split.TRAIN, "g3"),
        ]
        synthetic_train = {
            "p": CompanionMetadata(None, False, "adj-p", "component-p"),
            "n": CompanionMetadata(None, False, "adj-n", "component-n"),
            "s": CompanionMetadata(None, True, "adj-s", "component-s"),
        }
        train_report = ModelEvaluator(
            context=EvaluationContext(raw_scores={"p": 0.9, "n": 0.1, "s": 0.99}),
            config=EvaluationConfig(bootstrap_resamples=10),
        ).evaluate(train_examples, synthetic_train)
        self.assertEqual(train_report.exclusions["synthetic"], 0)
        self.assertEqual(train_report.metrics["average_precision"].n, 3)

    def test_per_assignment_top_k_precision_and_recall_are_macro_averaged(self) -> None:
        data = [
            ("a-p1", 0.9, True, "a"),
            ("a-n1", 0.8, False, "a"),
            ("a-n2", 0.7, False, "a"),
            ("a-p2", 0.6, True, "a"),
            ("b-p1", 0.95, True, "b"),
            ("b-n1", 0.5, False, "b"),
            ("b-n2", 0.4, False, "b"),
            ("b-p2", 0.3, True, "b"),
        ]
        examples = []
        metadata = {}
        scores = {}
        assignments = {}
        for example_id, score, positive, assignment in data:
            examples.append(
                DatasetExample(
                    example_id,
                    f"{example_id}-l",
                    f"{example_id}-r",
                    Label.COPYING_POSITIVE if positive else Label.UNRELATED_NEGATIVE,
                    Split.TEST,
                    f"group-{assignment}",
                )
            )
            metadata[example_id] = CompanionMetadata(None, False, f"adj-{example_id}", f"component-{assignment}")
            scores[example_id] = score
            assignments[example_id] = assignment
        cfg = EvaluationConfig(bootstrap_resamples=0, review_budget_k=2)
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores=scores, assignments=assignments),
            config=cfg,
        ).evaluate(examples, metadata)
        self.assertAlmostEqual(report.metrics["precision_at_k_per_assignment"].value, 0.5)
        self.assertAlmostEqual(report.metrics["recall_at_k_per_assignment"].value, 0.5)

    def test_equal_score_ties_are_grouped_for_pr_metrics(self) -> None:
        data = [
            ("p1", 0.8, True),
            ("n1", 0.8, False),
            ("p2", 0.5, True),
            ("n2", 0.5, False),
        ]
        examples = []
        metadata = {}
        scores = {}
        for example_id, score, positive in data:
            examples.append(
                DatasetExample(
                    example_id,
                    f"{example_id}-l",
                    f"{example_id}-r",
                    Label.COPYING_POSITIVE if positive else Label.UNRELATED_NEGATIVE,
                    Split.TEST,
                    f"group-{example_id}",
                )
            )
            metadata[example_id] = CompanionMetadata(None, False, f"adj-{example_id}", f"component-{example_id}")
            scores[example_id] = score
        report = ModelEvaluator(
            context=EvaluationContext(raw_scores=scores),
            config=EvaluationConfig(bootstrap_resamples=0),
        ).evaluate(examples, metadata)
        self.assertAlmostEqual(report.metrics["average_precision"].value, 0.5)
        self.assertAlmostEqual(report.metrics["pr_auc"].value, 0.625)


if __name__ == "__main__":
    unittest.main()
