"""Focused evaluator tests (REQ-041–REQ-045, REQ-066)."""

from __future__ import annotations

import hashlib
import json
import unittest

from homework_model import (
    ABLATION_FAMILIES,
    REQUIRED_ABLATION_FAMILIES,
    CompanionMetadata,
    DatasetExample,
    EvaluationConfig,
    EvaluationContext,
    EvaluationError,
    EvidenceSpan,
    FileContentReference,
    FrozenThreshold,
    PairJoin,
    HardNegativeClass,
    Label,
    LinearScorer,
    ModelEvaluator,
    Split,
)
from homework_model.debug import default_artifact_dir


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
        self.assertAlmostEqual(report.metrics["recall_at_fixed_precision"].value, 0.5)
        self.assertAlmostEqual(report.metrics["pr_auc"].value, 0.5 + 0.5 * (0.5 + 2.0 / 3.0) / 2.0)
        self.assertEqual(report.metrics["average_precision"].n, 4)
        self.assertEqual(report.precision_target["status"], "met")
        self.assertEqual(report.precision_target["fallback_to"], [])

    def test_every_primary_metric_has_ci_slice_and_coverage_context(self) -> None:
        report = self.evaluator.evaluate(self.examples, self.metadata)
        for name, estimate in report.metrics.items():
            # Only 2 independent groups are present (<5), so intervals must be unavailable.
            self.assertEqual(estimate.status, "ci_unavailable", name)
            self.assertIsNone(estimate.ci_low, name)
            self.assertIsNone(estimate.ci_high, name)
            self.assertEqual(estimate.bootstrap_draws, 80, name)
            self.assertEqual(estimate.valid_draws, 0, name)
        self.assertEqual(report.slices["modality"]["text"]["average_precision"].value, 1.0)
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

    def test_candidate_recall_uses_exhaustive_reference(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            coverage_ledger={"eligible": 5, "evaluated": 3},
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2", "x"}),
            candidate_evaluated_ids=frozenset({"p1", "n1", "p2"}),
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.coverage["recall"]["value"], 3.0 / 5.0)
        self.assertEqual(report.coverage["recall"]["status"], "ok")

    def test_candidate_copying_positive_recall_keeps_missed_positives_in_denominator(self) -> None:
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            mode="candidate",
            exhaustive_reference_ids=frozenset({"p1", "n1", "p2", "n2"}),
            candidate_evaluated_ids=frozenset({"p1", "n1"}),
            coverage_ledger={"eligible": 4, "candidate": 2},
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(self.examples, self.metadata)
        self.assertAlmostEqual(report.coverage["copying_positive_recall"]["value"], 0.5)
        self.assertEqual(report.coverage["missed_positive_count"], 1)
        self.assertEqual(report.coverage["missed_positive_ids"], ("p2",))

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

    def test_swapped_orientation_remaps_evidence_sides(self) -> None:
        data = b"alpha beta gamma"
        digest = hashlib.sha256(data).hexdigest()
        gold = {"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)}
        predicted = {"p1": (EvidenceSpan("left", 0, 10, digest, "file-left"),)}
        contexts = []
        for side in ("left", "right"):
            pass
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
        threshold = FrozenThreshold(
            raw_score_threshold=0.75,
            target_precision=0.5,
            calibration_artifact_id="calibrator@1",
            calibration_artifact_sha256="a" * 64,
            provenance={"split": "held_out_calibration_check"},
        )
        context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            frozen_threshold=threshold,
        )
        report = ModelEvaluator(context=context, config=config()).evaluate(
            build_examples(), build_metadata()
        )
        self.assertEqual(report.precision_target["status"], "met")
        self.assertEqual(report.precision_target["raw_score_threshold"], 0.75)
        self.assertEqual(report.precision_target["calibration_artifact_id"], "calibrator@1")
        self.assertAlmostEqual(report.metrics["recall_at_target_precision"].value, 0.5)
        self.assertAlmostEqual(report.metrics["precision_at_target_precision"].value, 0.5)

        unmet_context = EvaluationContext(
            raw_scores=SCORES,
            strata=STRATA,
            frozen_threshold=FrozenThreshold(
                raw_score_threshold=0.75,
                target_precision=0.9,
                calibration_artifact_id="calibrator@1",
                calibration_artifact_sha256="a" * 64,
            ),
        )
        unmet = ModelEvaluator(context=unmet_context, config=config()).evaluate(
            build_examples(), build_metadata()
        )
        self.assertEqual(unmet.precision_target["status"], "target_unmet")
        self.assertAlmostEqual(unmet.metrics["precision_at_target_precision"].value, 0.5)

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

    def test_precision_target_unmet_when_calibration_available_but_eval_misses(self) -> None:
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
        self.assertEqual(report.precision_target["status"], "target_unmet")
        self.assertIsNone(report.metrics["recall_at_fixed_precision"].value)
        self.assertEqual(report.precision_target["fallback_to"], [])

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
