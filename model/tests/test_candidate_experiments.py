"""Focused structural checks for the local candidate-experiment orchestrator (REQ-044).

All rows, encoders and environments in the dependency-free cases are synthetic
test doubles. Runtime cases use a tiny randomly initialized local Qwen3 snapshot
with the real offline tokenizer. Neither is a real-data training run, a formal
selection, or real AP/inference-cost evidence.
"""

from __future__ import annotations

import copy
import importlib.util
import json
import math
import os
import subprocess
import sys
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest import mock

from homework_model import (
    CANDIDATE_EXPERIMENT_SCHEMA,
    CANDIDATE_EXPERIMENT_SCOPE,
    FROZEN_BASE_CANDIDATE_ID,
    LORA_CANDIDATE_ID,
    LORA_ADAPTER_ID_PREFIX,
    ArtifactError,
    Chunk,
    CompanionMetadata,
    DatasetExample,
    Embedding,
    EncodingResult,
    FeatureError,
    Label,
    LockedTrainRows,
    MediaType,
    PilotPackageResolver,
    SelectionProtocol,
    Split,
    SplitLeakageError,
    TrainingError,
    ValidationError,
    build_inner_validation_partition,
    load_inference_cost_measurement,
    measure_and_select_candidate,
    measure_candidate_inference_costs,
    plan_candidate_experiment,
    run_candidate_experiment,
    select_candidate_experiment,
)
from homework_model._canonical import canonical_json, sha256_hex
from homework_model import experiments as orchestrator
from homework_model.development_package import load_development_subset
from homework_model.experiments import (
    _FixedBatchEncoder,
    _extract_features,
    train_candidate_encoders,
)
from homework_model.evaluation import _average_precision, _rows_for
from homework_model.features import FEATURE_NAMES
from homework_model.formal_selection import (
    InferenceCostMeasurement,
    measure_inference_cost,
)
from homework_model.lora import LoraEncoder, LoraTrainingConfig, LoraTrainingResult
from homework_model.scoring import V1_FEATURE_SCHEMA_VERSION, V1_MISSINGNESS_RULE
from homework_model.training import TrainingConfig

_MODEL_ROOT = Path(__file__).resolve().parents[1]
_HAS_RUNTIME = all(
    importlib.util.find_spec(name) is not None for name in ("torch", "transformers", "peft", "safetensors")
)
_DEFAULT_SNAPSHOT = _MODEL_ROOT / "data" / "qwen3-embedding-0.6b"
_SNAPSHOT = Path(os.environ.get("HOMEWORK_MODEL_PRETRAINED_SNAPSHOT", str(_DEFAULT_SNAPSHOT)))

_BASE_ID = "unit-synthetic-toy-base@1.0.0"
_BASE_SHA = sha256_hex(b"unit-synthetic-toy-base")
_ADAPTER_SHA = sha256_hex(b"unit-synthetic-toy-adapter")
_ADAPTER_ID = LORA_ADAPTER_ID_PREFIX + _ADAPTER_SHA
_COMPOSED_SHA = sha256_hex(b"unit-synthetic-toy-composed")
_OTHER_SHA = sha256_hex(b"unit-synthetic-other-fixture")


def _synthetic_environment() -> dict[str, object]:
    """Structurally complete fake provenance for the lower level's explicit test seam."""
    return {
        "python_implementation": "CPython",
        "python_version": "3.12.16",
        "os": "synthetic-unit-test-os",
        "cpu_model": "synthetic-unit-test-cpu",
        "cpu_count": 2,
        "memory_bytes": 4096,
        "gpu_model": None,
        "gpu_count": 0,
        "accelerator_device": "cpu",
        "accelerator_driver": None,
        "precision": "float32",
        "thread_settings": {"synthetic_threads": "1"},
        "blas_settings": {"synthetic_blas": "1"},
        "uv_lock_sha256": sha256_hex(b"unit-synthetic-uv-lock"),
        "environment_lock_sha256": sha256_hex(b"unit-synthetic-runtime-lock"),
        "concurrent_workload": False,
    }


class _ScriptedClock:
    """Alternating start/end readings; seven synthetic elapsed durations per arm."""

    def __init__(self, elapsed_ns: list[int]) -> None:
        self.elapsed = list(elapsed_ns)
        self.calls = 0
        self.current = 0

    def __call__(self) -> int:
        self.calls += 1
        if self.calls % 2 == 1:
            return self.current
        self.current += self.elapsed[(self.calls // 2) - 1]
        return self.current


def _toy_documents() -> tuple[list[DatasetExample], dict[str, CompanionMetadata], dict[str, str], dict[str, str]]:
    from test_lora_training import _rows_and_metadata

    examples, metadata, rows = _rows_and_metadata()
    documents: dict[str, str] = {}
    media_types: dict[str, str] = {}
    for index, row in enumerate(rows):
        documents["left-" + row.example_id] = f"l{index:03d}"
        documents["right-" + row.example_id] = f"r{index:03d}"
        media_types["left-" + row.example_id] = "text"
        media_types["right-" + row.example_id] = "text"
    return examples, metadata, documents, media_types


def _locked_data(
    examples: list[DatasetExample],
    metadata: dict[str, CompanionMetadata],
    documents: dict[str, str],
    media_types: dict[str, str],
) -> LockedTrainRows:
    return LockedTrainRows(
        package_id="unit-synthetic-orchestration-fixture",
        package_version="1.0.0",
        manifest_sha256=sha256_hex(b"unit-synthetic-manifest-fixture"),
        split_proof_sha256=sha256_hex(b"unit-synthetic-split-proof-fixture"),
        examples=examples,
        companion_metadata=metadata,
        documents=documents,
        media_types=media_types,
    )


def _toy_data() -> LockedTrainRows:
    examples, metadata, documents, media_types = _toy_documents()
    return _locked_data(examples, metadata, documents, media_types)


def _vector_map() -> dict[str, tuple[float, float, float, float]]:
    mapping: dict[str, tuple[float, float, float, float]] = {}
    for index, row in enumerate(_toy_data().examples):
        if row.label == Label.COPYING_POSITIVE:
            left, right = (1.0, 1.0, 0.0, 0.0), (1.0, 1.0, 0.0, 0.0)
        else:
            left, right = (1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0)
        mapping[f"l{index:03d}"] = left
        mapping[f"r{index:03d}"] = right
    return mapping


def _inverted_validation_map() -> dict[str, tuple[float, float, float, float]]:
    mapping = _vector_map()
    # Synthetic fixture e04 (positive) and e10 (negative) are the two held-out
    # inner-validation rows for the default protocol. Only the adapted test
    # double produces reversed similarities for them; training inputs are untouched.
    mapping["l004"], mapping["r004"] = (1.0, 0.0, 0.0, 0.0), (0.0, 1.0, 0.0, 0.0)
    mapping["l010"], mapping["r010"] = (1.0, 1.0, 0.0, 0.0), (1.0, 1.0, 0.0, 0.0)
    return mapping


class _ToyEncoder:
    """Deterministic vector-lookup structural encoder double, never ML evidence."""

    def __init__(
        self,
        mapping: dict[str, tuple[float, float, float, float]],
        *,
        adapted: bool = False,
        fail_texts: tuple[str, ...] = (),
        device: str | None = None,
    ) -> None:
        self.mapping = mapping
        self.fail_texts = set(fail_texts)
        self.batch_sizes: list[int] = []
        self.device = device
        self.base_artifact_id = _BASE_ID
        self.base_artifact_sha256 = _BASE_SHA
        if adapted:
            self.adapter_artifact_id = _ADAPTER_ID
            self.adapter_sha256 = _ADAPTER_SHA
            self.artifact_id = _BASE_ID + "+" + _ADAPTER_ID
            self.artifact_sha256 = _COMPOSED_SHA
        else:
            self.adapter_artifact_id = None
            self.adapter_sha256 = None
            self.artifact_id = _BASE_ID
            self.artifact_sha256 = _BASE_SHA
        self.provenance_tag = self.artifact_id

    def encode(self, chunks: Chunk | list[Chunk] | tuple[Chunk, ...]) -> EncodingResult:
        ordered = list(chunks)
        self.batch_sizes.append(len(ordered))
        embeddings = []
        for chunk in ordered:
            if chunk.text in self.fail_texts:
                raise FeatureError("synthetic required signal unavailable", code="required_signal_unavailable")
            embeddings.append(Embedding(chunk.chunk_id, self.mapping[chunk.text]))
        return EncodingResult(self.provenance_tag, self.artifact_sha256, tuple(embeddings))


def _toy_encoders(kind: str = "worse") -> tuple[_ToyEncoder, _ToyEncoder]:
    mapping = _vector_map()
    if kind == "worse":
        return _ToyEncoder(mapping), _ToyEncoder(_inverted_validation_map(), adapted=True)
    if kind == "tie":
        return _ToyEncoder(mapping), _ToyEncoder(dict(mapping), adapted=True)
    if kind == "fail_train_text":
        return _ToyEncoder(mapping), _ToyEncoder(mapping, adapted=True, fail_texts=("l006",))
    raise AssertionError("unknown toy encoder fixture")


def _toy_run(kind: str = "worse") -> tuple[CandidateExperimentPlan, CandidateExperimentRun, _ToyEncoder, _ToyEncoder]:
    plan = plan_candidate_experiment(_toy_data())
    base, lora = _toy_encoders(kind)
    run = run_candidate_experiment(
        plan,
        trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora),
    )
    return plan, run, base, lora


def _elapsed_pair(base_ns: int = 8_000_000, lora_ns: int = 4_000_000) -> list[int]:
    step = 100_000
    return [base_ns + index * step for index in range(7)] + [lora_ns + index * step for index in range(7)]


class CandidateOrchestrationPackageTests(unittest.TestCase):
    """The orchestration input boundary reads train-owned content only."""

    def _build_package(self, root: Path) -> Path:
        from test_development_package import build_development_subset_package

        return build_development_subset_package(root)

    def test_locked_train_loader_reads_only_train_submission_files(self) -> None:
        with tempfile.TemporaryDirectory(prefix="homework-experiment-loader-") as temporary:
            package = self._build_package(Path(temporary) / "subset")
            manifest = json.loads((package / "manifest.json").read_text(encoding="utf-8"))
            files = {
                submission["submission_id"]: {entry["file_id"] for entry in submission["files"]}
                for submission in manifest["submissions"]
            }
            train_side_ids = {f"sub-f{number}" for number in (9, 10, 11, 12)}
            train_file_ids = {file_id for side in train_side_ids for file_id in files[side]}
            all_file_ids = {file_id for values in files.values() for file_id in values}
            calibration_file_ids = all_file_ids - train_file_ids
            self.assertTrue(calibration_file_ids)

            original_resolve = PilotPackageResolver.resolve
            read_ids: list[str] = []

            def tracking_resolve(resolver: PilotPackageResolver, file_id: str) -> bytes:
                read_ids.append(file_id)
                return original_resolve(resolver, file_id)

            with mock.patch.object(PilotPackageResolver, "resolve", tracking_resolve):
                locked = orchestrator.load_locked_train_rows(package)
            self.assertEqual(set(read_ids), train_file_ids)
            self.assertEqual(sorted(entry.example_id for entry in locked.examples), ["tneg", "tpos"])
            self.assertEqual(set(locked.documents), train_side_ids)
            self.assertEqual(set(locked.media_types), train_side_ids)
            self.assertTrue(all(entry.split == Split.TRAIN for entry in locked.examples))
            self.assertTrue(all(locked.media_types[side] == "text" for side in locked.media_types))
            self.assertIn("tneg", locked.documents["sub-f9"])
            self.assertIn("tpos", locked.documents["sub-f11"])
            self.assertIn(locked.training_data_sha256, locked.__repr__())

    def test_corrupted_calibration_content_never_blocks_train_only_loading(self) -> None:
        with tempfile.TemporaryDirectory(prefix="homework-experiment-calibration-") as temporary:
            package = self._build_package(Path(temporary) / "subset")
            manifest = json.loads((package / "manifest.json").read_text(encoding="utf-8"))
            calibration_entry = next(
                entry for entry in manifest["submissions"] if entry["submission_id"] == "sub-f1"
            )["files"][0]
            (package / calibration_entry["path"]).write_bytes(b"corrupted calibration-only bytes")
            with self.assertRaises(Exception) as context:
                load_development_subset(package)
            self.assertEqual(getattr(context.exception, "code", None), "content_length_mismatch")
            locked = orchestrator.load_locked_train_rows(package)
            self.assertEqual(sorted(entry.example_id for entry in locked.examples), ["tneg", "tpos"])
            self.assertNotIn("sub-f1", locked.documents)

    def test_typed_lock_rejects_calibration_test_and_duplicate_rows(self) -> None:
        examples, metadata, documents, media_types = _toy_documents()
        for split in (Split.CALIBRATION, Split.TEST):
            with self.subTest(split=split):
                altered = [replace(examples[0], split=split), *examples[1:]]
                with self.assertRaises(SplitLeakageError) as context:
                    _locked_data(altered, metadata, documents, media_types)
                self.assertEqual(context.exception.code, "split_lock_violation")
        with self.assertRaises(ValidationError) as context:
            _locked_data([*examples, examples[0]], metadata, documents, media_types)
        self.assertEqual(context.exception.code, "duplicate_example_id")
        missing_metadata = dict(metadata)
        del missing_metadata[examples[0].example_id]
        with self.assertRaises(ValidationError) as context:
            _locked_data(examples, missing_metadata, documents, media_types)
        self.assertEqual(context.exception.code, "invalid_locked_train_rows")
        extra_documents = dict(documents)
        extra_documents["calibration-only"] = "not returned"
        with self.assertRaises(ValidationError) as context:
            _locked_data(examples, metadata, extra_documents, media_types)
        self.assertEqual(context.exception.code, "invalid_locked_train_rows")

    def test_experiment_import_is_dependency_free(self) -> None:
        code = (
            "import sys, homework_model\n"
            "assert not any(name == 'torch' or name.startswith('torch.') for name in sys.modules)\n"
            "assert 'transformers' not in sys.modules and 'peft' not in sys.modules\n"
            "assert hasattr(homework_model, 'run_candidate_experiment')\n"
            f"assert homework_model.CANDIDATE_EXPERIMENT_SCHEMA == {CANDIDATE_EXPERIMENT_SCHEMA!r}\n"
        )
        environment = dict(os.environ)
        environment["PYTHONPATH"] = str(_MODEL_ROOT / "src")
        result = subprocess.run([sys.executable, "-c", code], env=environment, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)


class CandidateOrchestrationValidationTests(unittest.TestCase):
    """Partition lock, matched control/treatment fitting, and deterministic raw AP."""

    def test_plan_fixes_same_partition_before_fitting(self) -> None:
        data = _toy_data()
        plan = plan_candidate_experiment(data)
        expected = build_inner_validation_partition(data.examples, data.companion_metadata, protocol=SelectionProtocol())
        self.assertEqual(plan.partition, expected)
        self.assertEqual(plan.partition.inner_validation_example_ids, ("e04", "e10"))
        self.assertFalse(set(plan.partition.inner_train_component_ids) & set(plan.partition.inner_validation_component_ids))
        self.assertTrue(set(plan.partition.inner_train_example_ids).isdisjoint(plan.partition.inner_validation_example_ids))
        for example_id in ("e12", "e13"):
            self.assertIn(example_id, plan.partition.inner_train_example_ids)
            self.assertTrue(data.companion_metadata[example_id].synthetic)
        self.assertEqual(plan.partition.exclusions["uncertain_in_train_component"], ("e14",))
        self.assertEqual(plan.to_dict()["data"]["training_data_sha256"], data.training_data_sha256)
        with self.assertRaises(ValidationError) as context:
            plan_candidate_experiment({"not": "typed rows"})
        self.assertEqual(context.exception.code, "invalid_candidate_experiment_data")

    def test_matched_arms_use_same_train_rows_recipe_and_v1_contract(self) -> None:
        plan, run, _, _ = _toy_run("worse")
        report = run.to_dict()
        self.assertEqual(report["schema"], CANDIDATE_EXPERIMENT_SCHEMA)
        self.assertEqual(report["evidence_scope"], CANDIDATE_EXPERIMENT_SCOPE)
        matched = report["matched_comparison"]
        self.assertTrue(matched["same_locked_inner_train_rows"])
        self.assertTrue(matched["same_scorer_recipe"])
        self.assertTrue(matched["scorer_exclusions_identical"])
        self.assertEqual(matched["scorer_training_exclusion_ids"]["uncertain"], ["e14"])
        self.assertEqual(matched["scorer_training_exclusion_ids"]["missing_required_signal"], [])
        self.assertEqual(matched["partition_sha256"], plan.partition.partition_sha256)
        self.assertEqual(report["partition"], plan.partition.to_dict())
        self.assertEqual(report["training_config"]["feature_schema_version"], V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(report["training_config"]["missingness_rule"], V1_MISSINGNESS_RULE)
        self.assertEqual(report["training_config"]["features"], list(FEATURE_NAMES))
        arms = report["arms"]
        self.assertEqual([arm["candidate_id"] for arm in arms], [FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID])
        self.assertEqual([arm["role"] for arm in arms], ["frozen_pretrained_base_control", "lora_adapter_treatment"])
        for arm in arms:
            self.assertEqual(arm["status"], "ok")
            self.assertIn(arm["average_precision"], (0.5, 1.0))
            self.assertEqual(arm["scorer_artifact"]["feature_schema_version"], V1_FEATURE_SCHEMA_VERSION)
            self.assertEqual(arm["scorer_artifact"]["missingness_rule"], V1_MISSINGNESS_RULE)
            self.assertEqual(len(arm["scorer_artifact"]["features"]), len(FEATURE_NAMES))
            self.assertEqual(set(arm["scorer_artifact"]["features"]), set(FEATURE_NAMES))
            self.assertEqual(arm["training_exclusion_ids"]["uncertain"], ["e14"])
            self.assertEqual(set(arm["validation_raw_scores"]), {"e04", "e10"})
            self.assertTrue(all(math.isfinite(value) for value in arm["validation_raw_scores"].values()))
            self.assertNotIn("calibration", json.dumps(arm["validation"]))
        # Same training rows and same scorer recipe give identical learned weights;
        # the toy adapter changes only held-out similarities, never fitting inputs.
        self.assertEqual(arms[0]["scorer_artifact"]["weights"], arms[1]["scorer_artifact"]["weights"])
        self.assertEqual(arms[0]["scorer_artifact"]["bias"], arms[1]["scorer_artifact"]["bias"])
        self.assertEqual(arms[0]["scorer_artifact_sha256"], arms[1]["scorer_artifact_sha256"])
        self.assertEqual(arms[0]["validation_raw_scores"]["e04"], arms[1]["validation_raw_scores"]["e10"])
        self.assertNotEqual(arms[0]["validation_raw_scores"]["e04"], arms[1]["validation_raw_scores"]["e04"])
        # Report the composition identity separately from the matched base identity.
        base, lora = arms
        self.assertEqual(base["encoder"]["composed_artifact_id"], _BASE_ID)
        self.assertEqual(base["selection_identity"]["encoder_artifact_id"], _BASE_ID)
        self.assertIsNone(base["selection_identity"]["adapter_artifact_id"])
        self.assertIsNone(base["selection_identity"]["adapter_sha256"])
        self.assertEqual(lora["encoder"]["composed_artifact_id"], _BASE_ID + "+" + _ADAPTER_ID)
        self.assertEqual(lora["encoder"]["composed_artifact_sha256"], _COMPOSED_SHA)
        self.assertEqual(lora["selection_identity"]["encoder_artifact_id"], _BASE_ID)
        self.assertEqual(lora["selection_identity"]["encoder_sha256"], _BASE_SHA)
        self.assertEqual(lora["selection_identity"]["adapter_artifact_id"], _ADAPTER_ID)
        self.assertEqual(lora["selection_identity"]["adapter_sha256"], _ADAPTER_SHA)
        self.assertTrue(matched["control_uses_frozen_pretrained_weights"])
        self.assertEqual(report["cohort_anomaly_available"], False)
        self.assertFalse(report["input_schedule"]["fused_multi_pair_encoding_implemented"])
        self.assertIn("cohort_anomaly", report["structural_limitations"])
        self.assertIn("pair_batching", report["structural_limitations"])
        self.assertEqual(report["synthetic_rows_in_validation_metrics"], 0)
        self.assertEqual(report["validation_workload"]["ordered_example_ids"], ["e04", "e10"])
        self.assertFalse(report["calibration_rows_used_for_fitting_or_selection"])
        self.assertFalse(report["test_rows_used_for_fitting_or_selection"])

    def test_injected_structural_arms_never_claim_training_or_formal_evidence(self) -> None:
        _, run, _, _ = _toy_run("worse")
        report = run.to_dict()
        self.assertFalse(report["formal_selection_claim"])
        self.assertFalse(report["real_data_effectiveness_claim"])
        self.assertFalse(report["formal_cost_measurement_claim"])
        self.assertEqual(report["evidence_scope"], "synthetic_structural_only")
        self.assertEqual(report["status"], "structural_validation_complete_cost_not_measured")
        self.assertEqual(report["matched_comparison"]["lora_training"]["training_provenance_available"], False)
        self.assertIn("injected structural encoders only", report["matched_comparison"]["lora_training"]["status"])
        self.assertIsNone(report["selection"])
        self.assertEqual(report["cost_measurements"], {})

    def test_raw_ap_is_tie_grouped_and_matches_existing_metric(self) -> None:
        _, run, _, _ = _toy_run("worse")
        base = run.to_dict()["arms"][0]
        self.assertEqual(base["average_precision"], 1.0)
        lora = run.to_dict()["arms"][1]
        self.assertEqual(lora["average_precision"], 0.5)
        # Equal scores for the sole positive and sole negative form one PR point:
        # recall 1, precision 1/2, AP 1/2, exactly as the shared evaluator defines.
        examples = [item.example for item in run.workload.items]
        tied = _rows_for(examples, {"e04": 2.0, "e10": 2.0}, run.plan.data.companion_metadata)
        self.assertEqual(_average_precision(tied), 0.5)
        perfect = _rows_for(examples, {"e04": 2.0, "e10": 1.0}, run.plan.data.companion_metadata)
        self.assertEqual(_average_precision(perfect), 1.0)

    def test_simple_baselines_use_fixed_definitions_and_are_not_candidates(self) -> None:
        _, run, _, _ = _toy_run("worse")
        report = run.to_dict()
        self.assertEqual(
            [baseline["baseline_id"] for baseline in report["simple_baselines"]],
            ["exact_hash_baseline", "lexical_fuzzy_baseline"],
        )
        self.assertEqual(
            [arm["candidate_id"] for arm in report["deployment_candidates"]],
            list(report["candidate_ids_in_stable_order"]),
        )
        for baseline in report["simple_baselines"]:
            self.assertFalse(baseline["deployment_eligible"])
            self.assertFalse(baseline["uses_encoder"])
            self.assertFalse(baseline["uses_trained_scorer"])
            self.assertEqual(set(baseline["raw_scores"]), {"e04", "e10"})
            # Both synthetic pairs have different raw strings; token overlap is
            # symmetric but not an identical raw SHA-256.
            self.assertEqual(baseline["status"], "ok")
            self.assertEqual(baseline["average_precision"], 0.5)
            self.assertNotIn(baseline["baseline_id"], report["candidate_ids_in_stable_order"])
            self.assertNotIn("artifact_id", baseline)
        self.assertEqual(report["simple_baselines"][0]["raw_scores"], {"e04": 0.0, "e10": 0.0})

    def test_repeated_structural_report_is_deterministic(self) -> None:
        first = _toy_run("worse")[1].to_dict()
        second = _toy_run("worse")[1].to_dict()
        self.assertEqual(canonical_json(first), canonical_json(second))

    def test_missing_train_text_is_excluded_identically_from_both_control_fits(self) -> None:
        examples, metadata, documents, media_types = _toy_documents()
        examples.append(
            DatasetExample(
                example_id="zblank01",
                left_id="left-blank",
                right_id="right-blank",
                label=Label.UNRELATED_NEGATIVE,
                split=Split.TRAIN,
                source_group_id="group-comp-a",
            )
        )
        metadata["zblank01"] = CompanionMetadata(
            hard_negative_class=None,
            synthetic=False,
            adjudication_id="adj-zblank01",
            component_id="comp-a",
        )
        documents["left-blank"] = " \t\n "
        documents["right-blank"] = "r000"
        media_types["left-blank"] = "text"
        media_types["right-blank"] = "text"
        data = _locked_data(examples, metadata, documents, media_types)
        plan = plan_candidate_experiment(data)
        self.assertEqual(plan.partition.inner_validation_example_ids, ("e04", "e10"))
        self.assertIn("comp-a", plan.partition.inner_train_component_ids)
        base, lora = _toy_encoders("tie")
        run = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora),
        )
        report = run.to_dict()
        exclusions = report["matched_comparison"]["scorer_training_exclusion_ids"]
        self.assertEqual(exclusions["missing_required_signal"], ["zblank01"])
        self.assertEqual(exclusions["uncertain"], ["e14"])
        self.assertEqual(exclusions["not_evaluated"], [])
        self.assertEqual(report["matched_comparison"]["scorer_exclusions_identical"], True)
        for arm in report["arms"]:
            self.assertEqual(arm["training_exclusion_ids"], exclusions)
            self.assertNotIn("zblank01", arm["validation_raw_scores"])
        # The excluded blank pair was never sent to either encoder.
        self.assertNotIn("", [key for key in base.mapping])
        self.assertNotIn("left-blank", base.mapping)
        self.assertNotIn("left-blank", lora.mapping)

    def test_missing_validation_text_produces_no_score_and_leaves_denominator(self) -> None:
        examples, metadata, documents, media_types = _toy_documents()
        examples.append(
            DatasetExample(
                example_id="zblankval",
                left_id="left-blank-val",
                right_id="right-blank-val",
                label=Label.COPYING_POSITIVE,
                split=Split.TRAIN,
                source_group_id="group-comp-e",
            )
        )
        metadata["zblankval"] = CompanionMetadata(
            hard_negative_class=None,
            synthetic=False,
            adjudication_id="adj-zblankval",
            component_id="comp-e",
        )
        documents["left-blank-val"] = "\n"
        documents["right-blank-val"] = "l004"
        media_types["left-blank-val"] = "text"
        media_types["right-blank-val"] = "text"
        data = _locked_data(examples, metadata, documents, media_types)
        plan = plan_candidate_experiment(data)
        self.assertEqual(plan.partition.inner_validation_example_ids, ("e04", "e10", "zblankval"))
        base, lora = _toy_encoders("tie")
        run = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora),
        )
        report = run.to_dict()
        workload = report["validation_workload"]
        self.assertEqual(workload["eligible_pair_count"], 2)
        self.assertEqual(workload["ordered_example_ids"], ["e04", "e10"])
        self.assertEqual(workload["not_evaluated_missing_required_signal"], ["zblankval"])
        for arm in report["arms"]:
            self.assertEqual(set(arm["validation_raw_scores"]), {"e04", "e10"})
            self.assertNotIn("zblankval", arm["validation_raw_scores"])
            self.assertEqual(arm["average_precision"], 1.0)
        # Its label is not counted as a positive in the metric denominator: the
        # scored ordered records and scores equal those of the unextended fixture.
        unextended = _toy_run("tie")[1]
        self.assertEqual(
            [item.example.example_id for item in run.workload.items],
            [item.example.example_id for item in unextended.workload.items],
        )
        for extended_arm, unextended_arm in zip(report["arms"], unextended.to_dict()["arms"], strict=True):
            self.assertEqual(extended_arm["validation_raw_scores"], unextended_arm["validation_raw_scores"])
            self.assertEqual(extended_arm["average_precision"], unextended_arm["average_precision"])
        # The digest still binds the locked partition, which records the missing
        # row as ineligible, rather than silently pretending the partition matched.
        self.assertNotEqual(run.workload.digest, unextended.workload.digest)

    def test_arm_base_identity_and_identity_composition_are_checked(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        base = _ToyEncoder(_vector_map())
        lora = _ToyEncoder(_vector_map(), adapted=True)
        lora.base_artifact_sha256 = _OTHER_SHA
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan, trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora)
            )
        self.assertEqual(context.exception.code, "experiment_base_encoder_mismatch")
        lora = _ToyEncoder(_vector_map(), adapted=True)
        lora.artifact_id = _BASE_ID + "+wrong-adapter"
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan, trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora)
            )
        self.assertEqual(context.exception.code, "invalid_experiment_lora_identity")
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan,
                trained_encoders=orchestrator.TrainedCandidateEncoders(
                    base_encoder=base, lora_encoder=object()
                ),
            )
        self.assertEqual(context.exception.code, "invalid_experiment_encoder")

    def test_fitting_exclusions_must_match_between_arms(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        base, lora = _toy_encoders("fail_train_text")
        with self.assertRaises(TrainingError) as context:
            run_candidate_experiment(
                plan, trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora)
            )
        self.assertEqual(context.exception.code, "matched_training_exclusions_mismatch")

    def test_recipe_must_explicitly_declare_v1_contract(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        base, lora = _toy_encoders("tie")
        trained = orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora)
        undeclared = TrainingConfig()
        self.assertIsNone(undeclared.feature_schema_version)
        self.assertIsNone(undeclared.missingness_rule)
        with self.assertRaises(TrainingError) as context:
            run_candidate_experiment(plan, trained_encoders=trained, training_config=undeclared)
        self.assertEqual(context.exception.code, "invalid_candidate_training_config")
        with self.assertRaises(TrainingError) as context:
            replace(undeclared, feature_schema_version=V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(context.exception.code, "invalid_feature_contract")
        declared = replace(
            undeclared,
            feature_schema_version=V1_FEATURE_SCHEMA_VERSION,
            missingness_rule=V1_MISSINGNESS_RULE,
        )
        run = run_candidate_experiment(plan, trained_encoders=trained, training_config=declared)
        report = run.to_dict()
        self.assertEqual(report["training_config"]["iterations"], declared.iterations)
        self.assertEqual(report["training_config"]["learning_rate"], float(declared.learning_rate))
        self.assertEqual(report["training_config"]["l2"], float(declared.l2))
        self.assertEqual(report["training_config"]["status"], "structural recipe; formal recipe confirmation remains gated")
        self.assertFalse(report["formal_selection_claim"])

    def test_one_class_validation_does_not_report_discrimination_ap(self) -> None:
        examples, metadata, documents, media_types = _toy_documents()
        index = next(i for i, example in enumerate(examples) if example.example_id == "e10")
        examples[index] = replace(examples[index], label=Label.COPYING_POSITIVE)
        metadata["e10"] = replace(metadata["e10"])
        data = _locked_data(examples, metadata, documents, media_types)
        plan = plan_candidate_experiment(data)
        self.assertEqual(plan.partition.inner_validation_example_ids, ("e04", "e10"))
        base, lora = _toy_encoders("tie")
        run = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora),
        )
        report = run.to_dict()
        for arm in report["arms"]:
            self.assertEqual(arm["average_precision"], None)
            self.assertEqual(arm["status"], "average_precision_unavailable")
            self.assertIn("lack a class", arm["average_precision_unavailable_reason"])
            self.assertEqual(set(arm["validation_raw_scores"]), {"e04", "e10"})
            self.assertEqual(arm["validation"]["status"], "average_precision_unavailable")
        for baseline in report["simple_baselines"]:
            self.assertIsNone(baseline["average_precision"])
            self.assertEqual(baseline["status"], "average_precision_unavailable")
        decision = select_candidate_experiment(run, expected_environment=_synthetic_environment())
        self.assertEqual(decision["selection_status"], "average_precision_unavailable")
        self.assertIsNone(decision["selected_candidate"])
        self.assertIsNone(decision["highest_average_precision"])
        self.assertEqual(decision["cost_evidence"], {})
        self.assertFalse(decision["cost_proxy_used"])
        # Cost cannot be gathered for a workload without eligible pairs, and the
        # selection path does not call a clock.
        with tempfile.TemporaryDirectory(prefix="homework-experiment-single-class-") as temporary:
            with self.assertRaises(ValidationError):
                measure_candidate_inference_costs(
                    run,
                    output_dir=Path(temporary) / "costs",
                    environment=_synthetic_environment(),
                    clock_ns=_ScriptedClock([]),
                )


class CandidateOrchestrationCostAndSelectionTests(unittest.TestCase):
    """Synthetic clock and explicit fake environment only; never real latency."""

    def test_cost_callback_scores_frozen_workload_fresh_without_caching(self) -> None:
        _, run, base, lora = _toy_run("worse")
        base_before, lora_before = len(base.batch_sizes), len(lora.batch_sizes)
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-cost-") as temporary:
            records = measure_candidate_inference_costs(
                run,
                output_dir=Path(temporary) / "costs",
                environment=environment,
                clock_ns=_ScriptedClock(_elapsed_pair()),
            )
            self.assertEqual(len(records), 2)
            for encoder, before in ((base, base_before), (lora, lora_before)):
                # 10 passes x 2 pairs x 2 sides = 40 one-chunk encoder calls; no
                # response is cached across warm-ups or the seven timed repeats.
                self.assertEqual(len(encoder.batch_sizes) - before, 40)
                self.assertTrue(all(size == 1 for size in encoder.batch_sizes[before:]))
        self.assertTrue(all(isinstance(record, InferenceCostMeasurement) for record in records))
        for arm, record in zip(run.arms, records, strict=True):
            self.assertTrue(record.frozen)
            self.assertEqual(record.candidate_id, arm.candidate_id)
            self.assertEqual(record.encoder_artifact_id, _BASE_ID)
            self.assertEqual(record.encoder_sha256, _BASE_SHA)
            self.assertEqual(record.adapter_artifact_id, arm.adapter_artifact_id)
            self.assertEqual(record.adapter_sha256, arm.adapter_sha256)
            self.assertEqual(record.scorer_sha256, arm.scorer.artifact_sha256)
            self.assertEqual(record.workload_digest, run.workload.digest)
            self.assertEqual(record.eligible_pair_count, 2)
            self.assertEqual(record.protocol_sha256, run.plan.protocol.protocol_sha256)
            start = 0 if arm.candidate_id == FROZEN_BASE_CANDIDATE_ID else 7
            self.assertEqual(record.raw_repeat_elapsed_ns, tuple(_elapsed_pair()[start : start + 7]))
            self.assertNotEqual(record.median_ms_per_pair, 0.0)
        self.assertEqual(records[0].median_ms_per_pair, 4.15)
        self.assertEqual(records[1].median_ms_per_pair, 2.15)
        self.assertIsNone(records[0].adapter_artifact_id)
        self.assertIsNone(records[0].adapter_sha256)

    def test_frozen_cost_artifacts_are_write_once_canonical_and_hash_loadable(self) -> None:
        _, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-freeze-") as temporary:
            directory = Path(temporary) / "costs"
            records = measure_candidate_inference_costs(
                run, output_dir=directory, environment=environment, clock_ns=_ScriptedClock(_elapsed_pair())
            )
            self.assertEqual(sorted(path.name for path in directory.iterdir()), sorted(
                ["inference-cost-frozen-base-logistic-v1.json", "inference-cost-lora-logistic-v1.json"]
            ))
            for record in records:
                path = directory / f"inference-cost-{record.candidate_id}.json"
                raw = path.read_bytes()
                self.assertEqual(raw, canonical_json(record.to_dict()))
                loaded = load_inference_cost_measurement(
                    path, expected_sha256=record.artifact_sha256, protocol=run.plan.protocol
                )
                self.assertEqual(loaded, record)
                self.assertEqual(raw, path.read_bytes())
                self.assertNotIn(b"\n", raw)
            before = {path.name: path.read_bytes() for path in directory.iterdir()}
            clock = _ScriptedClock(_elapsed_pair())
            with self.assertRaises(ArtifactError) as context:
                measure_candidate_inference_costs(run, output_dir=directory, environment=environment, clock_ns=clock)
            self.assertEqual(context.exception.code, "inference_cost_artifact_exists")
            self.assertEqual(clock.calls, 0)
            self.assertEqual({path.name: path.read_bytes() for path in directory.iterdir()}, before)
            # A partial existing freeze is also refused before any new measurement.
            directory.joinpath("inference-cost-lora-logistic-v1.json").unlink()
            partial = _ScriptedClock(_elapsed_pair())
            with self.assertRaises(ArtifactError) as context:
                measure_candidate_inference_costs(run, output_dir=directory, environment=environment, clock_ns=partial)
            self.assertEqual(context.exception.code, "inference_cost_artifact_exists")
            self.assertEqual(partial.calls, 0)
            self.assertFalse(directory.joinpath("inference-cost-lora-logistic-v1.json").exists())

    def test_invalid_environment_is_rejected_before_writing(self) -> None:
        _, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        environment["concurrent_workload"] = True
        with tempfile.TemporaryDirectory(prefix="homework-experiment-env-") as temporary:
            directory = Path(temporary) / "costs"
            clock = _ScriptedClock(_elapsed_pair())
            with self.assertRaises(ValidationError) as context:
                measure_candidate_inference_costs(run, output_dir=directory, environment=environment, clock_ns=clock)
            self.assertEqual(context.exception.code, "invalid_inference_cost_environment")
            self.assertEqual(clock.calls, 0)
            self.assertEqual(list(directory.iterdir()) if directory.exists() else [], [])

    def test_unique_highest_ap_wins_without_consulting_cost(self) -> None:
        _, run, _, _ = _toy_run("worse")
        environment = _synthetic_environment()
        decision = select_candidate_experiment(run, expected_environment=environment)
        self.assertEqual(decision["highest_average_precision"], 1.0)
        self.assertEqual(decision["selected_candidate"], FROZEN_BASE_CANDIDATE_ID)
        self.assertEqual(decision["selection_status"], "unique_highest_average_precision")
        self.assertEqual(decision["cost_evidence"], {})
        self.assertEqual(decision["cost_evidence_issues"], {})
        self.assertEqual(decision["tied_candidate_ids"], [])
        self.assertFalse(decision["live_timing_at_selection"])
        self.assertFalse(decision["cost_proxy_used"])
        with tempfile.TemporaryDirectory(prefix="homework-experiment-unique-") as temporary:
            report = measure_and_select_candidate(
                run,
                output_dir=Path(temporary) / "costs",
                environment=environment,
                clock_ns=_ScriptedClock(_elapsed_pair(base_ns=8_000_000, lora_ns=1_000_000)),
            )
            self.assertEqual(report["selection"]["selected_candidate"], FROZEN_BASE_CANDIDATE_ID)
            self.assertEqual(report["selection"]["selection_status"], "unique_highest_average_precision")
            # Even though the LoRA arm's synthetic recorded latency is lower,
            # cost was not consulted for a unique AP leader.
            self.assertEqual(report["selection"]["cost_evidence"], {})
            self.assertLess(
                report["cost_measurements"][LORA_CANDIDATE_ID]["median_ms_per_pair"],
                report["cost_measurements"][FROZEN_BASE_CANDIDATE_ID]["median_ms_per_pair"],
            )
            self.assertEqual(report["status"], "structural_orchestration_complete_not_formal_selection")
            self.assertEqual(report["evidence_scope"], CANDIDATE_EXPERIMENT_SCOPE)
            self.assertFalse(report["formal_selection_claim"])
            self.assertFalse(report["real_data_effectiveness_claim"])
            self.assertFalse(report["formal_cost_measurement_claim"])
            self.assertIn("never an M3 freeze or deployment decision", report["selection_authority"])
            self.assertFalse(report["selection"]["calibration_rows_used"])
            self.assertFalse(report["selection"]["test_rows_used"])
            # The deterministic report carries frozen evidence summaries, not raw wall observations.
            self.assertNotIn("raw_repeat_elapsed_ns", json.dumps(report))
            self.assertEqual(sorted(report["cost_measurements"]), sorted([FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID]))

    def test_ap_tie_uses_lower_reloaded_frozen_cost_without_live_clock(self) -> None:
        _, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-tie-") as temporary:
            directory = Path(temporary) / "costs"
            clock = _ScriptedClock(_elapsed_pair())
            records = measure_candidate_inference_costs(
                run, output_dir=directory, environment=environment, clock_ns=clock
            )
            self.assertEqual(clock.calls, 28)
            with (
                mock.patch(
                    "homework_model.formal_selection.time.perf_counter_ns",
                    side_effect=AssertionError("clock read during selection"),
                ),
                mock.patch.object(orchestrator, "_score_workload", side_effect=AssertionError("live scoring during selection")),
                mock.patch.object(
                    orchestrator, "measure_inference_cost", side_effect=AssertionError("re-measurement during selection")
                ),
            ):
                decision = select_candidate_experiment(run, cost_measurements=records, expected_environment=environment)
            self.assertEqual(clock.calls, 28)
            self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_lower_frozen_inference_cost")
            self.assertEqual(decision["tied_candidate_ids"], sorted([FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID]))
            self.assertEqual(decision["selected_candidate"], LORA_CANDIDATE_ID)
            self.assertEqual(decision["highest_average_precision"], 1.0)
            self.assertEqual(decision["minimum_recorded_median_ms_per_pair"], 2.15)
            for candidate_id, record in zip([FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID], records, strict=True):
                evidence = decision["cost_evidence"][candidate_id]
                self.assertEqual(evidence["measurement_artifact_sha256"], record.artifact_sha256)
                self.assertEqual(evidence["workload_digest"], run.workload.digest)
                self.assertEqual(evidence["eligible_pair_count"], 2)
                self.assertEqual(evidence["protocol_sha256"], run.plan.protocol.protocol_sha256)
            self.assertEqual(decision["cost_evidence_issues"], {})
            self.assertFalse(decision["live_timing_at_selection"])
            self.assertFalse(decision["cost_proxy_used"])
        # Partial evidence: only one tied arm frozen -> unresolved, never use vector
        # dimension, parameter count, candidate ID, or raw order as a proxy.
        partial = select_candidate_experiment(run, cost_measurements=(records[1],), expected_environment=environment)
        self.assertEqual(partial["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(partial["selected_candidate"])
        self.assertIsNone(partial["minimum_recorded_median_ms_per_pair"])
        self.assertEqual(partial["cost_evidence_issues"], {FROZEN_BASE_CANDIDATE_ID: ["missing_frozen_measurement"]})
        self.assertIn(LORA_CANDIDATE_ID, partial["cost_evidence"])
        neither = select_candidate_experiment(run, expected_environment=environment)
        self.assertEqual(neither["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(neither["selected_candidate"])
        self.assertEqual(set(neither["cost_evidence_issues"]), {FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID})

    def test_equal_recorded_median_uses_ascending_stable_candidate_id(self) -> None:
        _, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-equal-cost-") as temporary:
            report = measure_and_select_candidate(
                run,
                output_dir=Path(temporary) / "costs",
                environment=environment,
                clock_ns=_ScriptedClock(_elapsed_pair(base_ns=6_000_000, lora_ns=6_000_000)),
            )
        self.assertLess(FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID)
        selection = report["selection"]
        self.assertEqual(selection["selection_status"], "average_precision_tie_broken_by_stable_candidate_id")
        self.assertEqual(selection["selected_candidate"], FROZEN_BASE_CANDIDATE_ID)
        self.assertEqual(
            report["cost_measurements"][FROZEN_BASE_CANDIDATE_ID]["median_ms_per_pair"],
            report["cost_measurements"][LORA_CANDIDATE_ID]["median_ms_per_pair"],
        )
        self.assertEqual(selection["minimum_recorded_median_ms_per_pair"], 3.15)
        self.assertEqual(sorted(selection["tied_candidate_ids"]), sorted([FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID]))

    def test_wrong_or_unfrozen_cost_evidence_cannot_resolve_ap_tie(self) -> None:
        plan, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-invalid-cost-") as temporary:
            valid = list(measure_candidate_inference_costs(
                run, output_dir=Path(temporary) / "valid", environment=environment, clock_ns=_ScriptedClock(_elapsed_pair())
            ))
        # A completely valid frozen record for the LoRA candidate ID but with a
        # different adapter digest is not matching evidence for this candidate.
        wrong_identity = measure_inference_cost(
            candidate_id=LORA_CANDIDATE_ID,
            encoder_artifact_id=_BASE_ID,
            encoder_sha256=_BASE_SHA,
            scorer_sha256=run.arms[1].scorer.artifact_sha256,
            adapter_artifact_id=_ADAPTER_ID,
            adapter_sha256=_OTHER_SHA,
            workload_digest=run.workload.digest,
            eligible_pair_count=2,
            environment=environment,
            score_workload=lambda: [0.25, -0.25],
            protocol=plan.protocol,
            clock_ns=_ScriptedClock(_elapsed_pair()),
        )
        decision = select_candidate_experiment(
            run, cost_measurements=(valid[0], wrong_identity), expected_environment=environment
        )
        self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(decision["selected_candidate"])
        self.assertEqual(decision["cost_evidence_issues"], {LORA_CANDIDATE_ID: ["candidate_identity_mismatch"]})
        self.assertEqual(set(decision["cost_evidence"]), {FROZEN_BASE_CANDIDATE_ID})
        self.assertIsNone(decision["minimum_recorded_median_ms_per_pair"])
        self.assertFalse(decision["cost_proxy_used"])
        self.assertFalse(decision["live_timing_at_selection"])
        # Different expected environment cannot use otherwise valid frozen data.
        changed = dict(environment)
        changed["thread_settings"] = {"synthetic_threads": "2"}
        mismatch = select_candidate_experiment(run, cost_measurements=valid, expected_environment=changed)
        self.assertEqual(mismatch["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(mismatch["selected_candidate"])
        for candidate_id in (FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID):
            self.assertEqual(mismatch["cost_evidence_issues"][candidate_id], ["environment_mismatch"])
        # Wrong workload or pair count also blocks the tie-break.
        for field, value, issue in (
            ("workload_digest", _OTHER_SHA, "workload_digest_mismatch"),
            ("eligible_pair_count", 3, "invalid_inference_cost_measurement"),
        ):
            with self.subTest(field=field):
                wrong = [replace(record, **{field: value}) for record in valid]
                result = select_candidate_experiment(run, cost_measurements=wrong, expected_environment=environment)
                self.assertEqual(result["selection_status"], "average_precision_tie_unresolved")
                self.assertIsNone(result["selected_candidate"])
                for candidate_id in (FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID):
                    self.assertEqual(result["cost_evidence_issues"][candidate_id], [issue])

    def test_unfrozen_or_tampered_mapping_is_rejected_as_evidence(self) -> None:
        _, run, _, _ = _toy_run("tie")
        environment = _synthetic_environment()
        with tempfile.TemporaryDirectory(prefix="homework-experiment-tamper-") as temporary:
            records = measure_candidate_inference_costs(
                run, output_dir=Path(temporary) / "costs", environment=environment, clock_ns=_ScriptedClock(_elapsed_pair())
            )
        tampered = [copy.deepcopy(record.to_dict()) for record in records]
        tampered[0]["frozen"] = False
        decision = select_candidate_experiment(run, cost_measurements=tampered, expected_environment=environment)
        self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(decision["selected_candidate"])
        self.assertTrue(decision["cost_evidence_issues"])
        self.assertIn(FROZEN_BASE_CANDIDATE_ID, decision["cost_evidence_issues"])
        # Mutating one recorded median while keeping the original envelope digest fails closed.
        tampered = [copy.deepcopy(record.to_dict()) for record in records]
        tampered[1]["median_ms_per_pair"] = 0.000001
        decision = select_candidate_experiment(run, cost_measurements=tampered, expected_environment=environment)
        self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(decision["selected_candidate"])
        self.assertIn(LORA_CANDIDATE_ID, decision["cost_evidence_issues"])

    def test_selection_requires_explicit_environment_and_does_not_write(self) -> None:
        _, run, _, _ = _toy_run("tie")
        with self.assertRaises(TypeError):
            select_candidate_experiment(run)  # type: ignore[call-arg]
        with self.assertRaises(ValidationError):
            select_candidate_experiment(run, expected_environment={"python_implementation": "CPython"})  # type: ignore[arg-type]
        self.assertIsNone(select_candidate_experiment(run, expected_environment=_synthetic_environment())["selected_candidate"])

    def test_encoder_wrapper_caps_each_call_and_checks_provenance(self) -> None:
        base = _ToyEncoder({f"text-{index}": (1.0, 0.0, 0.0, 0.0) for index in range(37)})
        wrapped = _FixedBatchEncoder(base)
        chunks = [Chunk(f"chunk-{index}", f"text-{index}", MediaType.TEXT) for index in range(37)]
        result = wrapped.encode(chunks)
        self.assertEqual(base.batch_sizes, [16, 16, 5])
        self.assertEqual([embedding.chunk_id for embedding in result.embeddings], [chunk.chunk_id for chunk in chunks])
        self.assertTrue(all(len(embedding.vector) == 4 for embedding in result.embeddings))
        self.assertEqual((result.artifact_id, result.artifact_sha256), (base.artifact_id, base.artifact_sha256))
        self.assertEqual(wrapped.encode([]).embeddings, ())

        wrong_provenance = _ToyEncoder({})
        wrong_provenance.provenance_tag = "different-encoder"

        with self.assertRaises(ArtifactError) as context:
            _FixedBatchEncoder(wrong_provenance).encode([])
        self.assertEqual(context.exception.code, "invalid_experiment_encoder_provenance")

        class WrongOrder(_ToyEncoder):
            def encode(self, chunks: Chunk | list[Chunk] | tuple[Chunk, ...]) -> EncodingResult:
                return EncodingResult(self.artifact_id, self.artifact_sha256, (Embedding("wrong-chunk", (1.0, 0.0, 0.0, 0.0)),))

        with self.assertRaises(ArtifactError) as context:
            _FixedBatchEncoder(WrongOrder({})).encode([Chunk("expected-chunk", "x", MediaType.TEXT)])
        self.assertEqual(context.exception.code, "invalid_experiment_encoder_result")

    def test_extracted_features_declare_missing_anomaly_contract(self) -> None:
        _, run, _, _ = _toy_run("worse")
        features = _extract_features(_FixedBatchEncoder(_ToyEncoder(_vector_map())), run.plan.data, run.plan.data.examples[4])
        self.assertEqual(tuple(features), FEATURE_NAMES)
        self.assertEqual(features["robust_cohort_anomaly"], 0.0)
        self.assertEqual(features["missingness_flag"], 1.0)
        self.assertEqual(run.report["cohort_anomaly_available"], False)
        for value in features.values():
            self.assertTrue(math.isfinite(value))

    def test_resolved_runtime_device_is_evidence_not_an_artifact_identity(self) -> None:
        mapping = _vector_map()
        base = _ToyEncoder(mapping, device="cpu")
        same_device = _ToyEncoder(_inverted_validation_map(), adapted=True, device="cpu")
        base_on_mps = _ToyEncoder(mapping, device="mps")
        other_device = _ToyEncoder(_inverted_validation_map(), adapted=True, device="mps")

        def adapted_identity(encoder: _ToyEncoder) -> tuple[object, ...]:
            return (
                encoder.artifact_id,
                encoder.artifact_sha256,
                encoder.base_artifact_id,
                encoder.base_artifact_sha256,
                encoder.adapter_artifact_id,
                encoder.adapter_sha256,
            )

        self.assertEqual(adapted_identity(same_device), adapted_identity(other_device))
        plan = plan_candidate_experiment(_toy_data())
        on_cpu = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=same_device),
        ).to_dict()
        mps_run = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(
                base_encoder=base_on_mps,
                lora_encoder=other_device,
            ),
        ).to_dict()
        # Runtime device is separate evidence: all artifact, metric and
        # selection identities stay identical on CPU and MPS synthetic runs.
        comparable_on_cpu = copy.deepcopy(on_cpu)
        comparable_on_mps = copy.deepcopy(mps_run)
        self.assertNotEqual(
            comparable_on_cpu["matched_comparison"]["runtime_device_evidence"],
            comparable_on_mps["matched_comparison"]["runtime_device_evidence"],
        )
        del comparable_on_cpu["matched_comparison"]["runtime_device_evidence"]
        del comparable_on_mps["matched_comparison"]["runtime_device_evidence"]
        self.assertEqual(canonical_json(comparable_on_cpu), canonical_json(comparable_on_mps))
        mps_evidence = mps_run["matched_comparison"]["runtime_device_evidence"]
        self.assertEqual((mps_evidence["base_encoder_device"], mps_evidence["lora_encoder_device"]), ("mps", "mps"))
        evidence = on_cpu["matched_comparison"]["runtime_device_evidence"]
        self.assertEqual(evidence["base_encoder_device"], "cpu")
        self.assertEqual(evidence["lora_encoder_device"], "cpu")
        self.assertFalse(evidence["included_in_artifact_identities_or_content_hashes"])
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan,
                trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=other_device),
            )
        self.assertEqual(context.exception.code, "experiment_device_mismatch")
        without_device = _ToyEncoder(mapping, adapted=True)
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan,
                trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=without_device),
            )
        self.assertEqual(context.exception.code, "experiment_device_mismatch")

    def test_encoder_loader_device_failure_is_not_retried_on_another_device(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        unavailable = ArtifactError("unavailable synthetic device", code="pretrained_device_unavailable")
        with (
            mock.patch.object(orchestrator, "load_pretrained_encoder", side_effect=unavailable) as loader,
            mock.patch.object(
                orchestrator, "train_lora_adapter", side_effect=AssertionError("must not train after unavailable device")
            ),
        ):
            with self.assertRaises(ArtifactError) as context:
                train_candidate_encoders(plan, "unused-synthetic-snapshot", device="cuda")
        self.assertEqual(context.exception.code, "pretrained_device_unavailable")
        self.assertEqual(loader.call_count, 1)
        self.assertEqual(loader.call_args.kwargs["device"], "cuda")
        with self.assertRaises(ValidationError) as invalid:
            train_candidate_encoders(plan, "unused-synthetic-snapshot", device="unsupported")
        self.assertEqual(invalid.exception.code, "invalid_device")

    def test_base_load_resolves_once_then_lora_trains_on_the_same_device(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        events: list[tuple[str, str]] = []
        mapping = _vector_map()
        base = _ToyEncoder(mapping, device="mps")

        class _ResultEncoder(_ToyEncoder):
            @property
            def provenance(self) -> dict[str, str]:
                return {"model_id": "unit-toy", "model_revision": "synthetic"}

        lora = _ResultEncoder(mapping, adapted=True, device="mps")
        result = LoraTrainingResult(
            encoder=lora,
            adapter_id=lora.adapter_artifact_id,
            adapter_sha256=lora.adapter_sha256,
            encoder_artifact_id=lora.artifact_id,
            encoder_artifact_sha256=lora.artifact_sha256,
            training_data_sha256=plan.data.training_data_sha256,
            included_example_ids=(),
            exclusions={},
            counts={},
            compute_cost={"device": "mps"},
            epoch_mean_losses=(),
            adapter_dir=None,
        )

        def load(snapshot: object, **kwargs: object) -> _ToyEncoder:
            events.append(("load", str(kwargs["device"])))
            return base

        def train(snapshot: object, rows: object, partition: object, **kwargs: object) -> object:
            events.append(("train", str(kwargs["device"])))
            return result

        with (
            mock.patch.object(orchestrator, "load_pretrained_encoder", side_effect=load),
            mock.patch.object(orchestrator, "train_lora_adapter", side_effect=train),
        ):
            trained = train_candidate_encoders(plan, "unused-synthetic-snapshot")
        # Default selector is auto; the shared loader resolves it once and the
        # adapter training receives only the concrete resolved device.
        self.assertEqual(events, [("load", "auto"), ("train", "mps")])
        self.assertIs(trained.base_encoder, base)
        self.assertIs(trained.lora_encoder, lora)

    def test_trained_device_must_match_loaded_base_and_training_evidence(self) -> None:
        plan = plan_candidate_experiment(_toy_data())
        mapping = _vector_map()
        base = _ToyEncoder(mapping, device="cpu")

        class _ResultEncoder(_ToyEncoder):
            @property
            def provenance(self) -> dict[str, object]:
                return {
                    "training_partition_sha256": plan.partition.partition_sha256,
                    "training_protocol_sha256": plan.protocol.protocol_sha256,
                    "training_config": {"rank": 4},
                }

        def train_result(
            lora: _ResultEncoder,
            device: object,
            *,
            exclusions: dict[str, tuple[str, ...]] | None = None,
            included: tuple[str, ...] = (),
        ) -> LoraTrainingResult:
            return LoraTrainingResult(
                encoder=lora,
                encoder_artifact_id=lora.artifact_id,
                encoder_artifact_sha256=lora.artifact_sha256,
                adapter_id=lora.adapter_artifact_id,
                adapter_sha256=lora.adapter_sha256,
                training_data_sha256=plan.data.training_data_sha256,
                included_example_ids=included,
                exclusions=exclusions or {},
                counts={},
                compute_cost={"device": device},
                epoch_mean_losses=(0.25,),
                adapter_dir=None,
            )

        wrong_device = _ResultEncoder(mapping, adapted=True, device="mps")
        with (
            mock.patch.object(orchestrator, "load_pretrained_encoder", return_value=base),
            mock.patch.object(orchestrator, "train_lora_adapter", return_value=train_result(wrong_device, "cpu")),
            self.assertRaises(ArtifactError) as train_context,
        ):
            train_candidate_encoders(plan, "unused-synthetic-snapshot")
        self.assertEqual(train_context.exception.code, "experiment_device_mismatch")
        lora = _ResultEncoder(_inverted_validation_map(), adapted=True, device="cpu")
        forged_result = train_result(lora, "cuda")
        with self.assertRaises(ValidationError) as context:
            run_candidate_experiment(
                plan,
                trained_encoders=orchestrator.TrainedCandidateEncoders(
                    base_encoder=base,
                    lora_encoder=lora,
                    lora_training=forged_result,
                ),
            )
        self.assertEqual(context.exception.code, "experiment_device_mismatch")
        matched = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(base_encoder=base, lora_encoder=lora),
        )
        fitted = matched.report["arms"][1]["training_exclusion_ids"]
        missing = tuple(sorted([*fitted.get("missing_required_signal", []), *fitted.get("not_evaluated", [])]))
        component_ids = set(plan.partition.inner_train_component_ids)
        included = tuple(
            sorted(
                example.example_id
                for example in plan.data.examples
                if plan.data.companion_metadata[example.example_id].component_id in component_ids
                and example.label != Label.UNCERTAIN
                and example.example_id not in missing
            )
        )
        matched_training = train_result(
            lora,
            "cpu",
            exclusions={
                "uncertain": tuple(fitted.get("uncertain", [])),
                "invalid_missing_text": missing,
            },
            included=included,
        )
        honest = run_candidate_experiment(
            plan,
            trained_encoders=orchestrator.TrainedCandidateEncoders(
                base_encoder=base,
                lora_encoder=lora,
                lora_training=matched_training,
            ),
        ).to_dict()
        evidence = honest["matched_comparison"]["runtime_device_evidence"]
        self.assertEqual(
            (evidence["base_encoder_device"], evidence["lora_encoder_device"], evidence["training_compute_cost_device"]),
            ("cpu", "cpu", "cpu"),
        )


_HAS_TINY_RUNTIME = _HAS_RUNTIME and _SNAPSHOT.is_dir()


@unittest.skipUnless(_HAS_TINY_RUNTIME, "optional torch/transformers/peft/safetensors runtime or local tokenizer is not installed")
class TinyLocalCandidateOrchestrationRuntimeTests(unittest.TestCase):
    """One tiny randomly initialized local Qwen3 snapshot + real tokenizer, structural only."""

    @classmethod
    def setUpClass(cls) -> None:
        from test_lora_training import _make_tiny_snapshot, _rows_and_metadata

        cls._temporary = tempfile.TemporaryDirectory(prefix="homework-orchestrator-runtime-")
        cls.root = Path(cls._temporary.name)
        cls.snapshot = cls.root / "tiny-snapshot"
        _make_tiny_snapshot(cls.snapshot)
        examples, metadata, rows = _rows_and_metadata()
        documents: dict[str, str] = {}
        media_types: dict[str, str] = {}
        for row in rows:
            documents["left-" + row.example_id] = row.left_text
            documents["right-" + row.example_id] = row.right_text
            media_types["left-" + row.example_id] = "text"
            media_types["right-" + row.example_id] = "text"
        # A blank inner-train row must be excluded from both fitted scorers and
        # from adapter fitting under their existing typed exclusion records.
        examples.append(
            DatasetExample(
                example_id="zblank01",
                left_id="left-zblank01",
                right_id="right-zblank01",
                label=Label.UNRELATED_NEGATIVE,
                split=Split.TRAIN,
                source_group_id="group-comp-a",
            )
        )
        metadata["zblank01"] = CompanionMetadata(
            hard_negative_class=None,
            synthetic=False,
            adjudication_id="adj-zblank01",
            component_id="comp-a",
        )
        documents["left-zblank01"] = " \t\n "
        documents["right-zblank01"] = "different synthetic text without a usable pair side"
        media_types["left-zblank01"] = "text"
        media_types["right-zblank01"] = "text"
        cls.data = LockedTrainRows(
            package_id="tiny-structural-unit",
            package_version="1.0.0",
            manifest_sha256=sha256_hex(b"unit-tiny-manifest"),
            split_proof_sha256=sha256_hex(b"unit-tiny-split-proof"),
            examples=examples,
            companion_metadata=metadata,
            documents=documents,
            media_types=media_types,
        )
        cls.plan = plan_candidate_experiment(cls.data)
        cls.config = LoraTrainingConfig(
            rank=4,
            alpha=8.0,
            epochs=2,
            batch_size=2,
            gradient_accumulation_steps=1,
            learning_rate=1e-3,
            weight_decay=0.0,
            dropout=0.0,
            seed=11,
        )
        cls.trained = train_candidate_encoders(
            cls.plan,
            cls.snapshot,
            lora_config=cls.config,
            adapter_dir=cls.root / "adapter",
            model_id="tiny-local-qwen3",
            revision="tiny-synthetic-test",
        )
        cls.orchestration = run_candidate_experiment(cls.plan, trained_encoders=cls.trained)

    @classmethod
    def tearDownClass(cls) -> None:
        for name in ("orchestration", "trained"):
            if hasattr(cls, name):
                delattr(cls, name)
        cls._temporary.cleanup()

    def test_tiny_adapter_and_control_share_included_ids_and_exclusions(self) -> None:
        self.assertEqual(self.plan.partition.inner_validation_example_ids, ("e04", "e10"))
        self.assertIn("zblank01", self.data.companion_metadata)
        self.assertIsInstance(self.trained.base_encoder.artifact_id, str)
        self.assertIsInstance(self.trained.lora_encoder, LoraEncoder)
        result = self.trained.lora_training
        self.assertIsNotNone(result)
        self.assertEqual(result.counts["excluded_uncertain"], 1)
        self.assertEqual(result.exclusions["uncertain"], ("e14",))
        self.assertEqual(result.exclusions["invalid_missing_text"], ("zblank01",))
        expected_included = tuple(sorted(
            example.example_id
            for example in self.data.examples
            if self.data.companion_metadata[example.example_id].component_id in set(self.plan.partition.inner_train_component_ids)
            and example.label != Label.UNCERTAIN
            and example.example_id != "zblank01"
        ))
        self.assertEqual(result.included_example_ids, expected_included)
        self.assertEqual(len(expected_included), 12)
        self.assertGreater(result.compute_cost["training_wall_seconds"], 0.0)
        report = self.orchestration.to_dict()
        self.assertEqual(report["evidence_scope"], "synthetic_structural_only")
        self.assertFalse(report["formal_selection_claim"])
        self.assertEqual(report["matched_comparison"]["scorer_training_exclusion_ids"], {
            "missing_required_signal": ["zblank01"],
            "not_evaluated": [],
            "uncertain": ["e14"],
        })
        lora_report = report["matched_comparison"]["lora_training"]
        self.assertEqual(lora_report["included_example_ids"], list(expected_included))
        self.assertEqual(lora_report["exclusions"], {"invalid_missing_text": ["zblank01"], "uncertain": ["e14"]})
        self.assertEqual(lora_report["training_partition_sha256"], self.plan.partition.partition_sha256)
        self.assertEqual(lora_report["training_protocol_sha256"], self.plan.protocol.protocol_sha256)
        self.assertEqual(lora_report["adapter_artifact_id"], result.adapter_id)
        self.assertEqual(lora_report["adapter_sha256"], result.adapter_sha256)
        self.assertEqual(lora_report["encoder_artifact_sha256"], result.encoder_artifact_sha256)
        self.assertEqual(lora_report["training_config"]["rank"], 4)
        self.assertEqual(lora_report["training_config"]["seed"], 11)
        self.assertTrue(lora_report["training_config"]["task_type"] == "FEATURE_EXTRACTION")
        self.assertFalse(report["matched_comparison"]["lora_training"]["wall_clock_seconds_included"])
        runtime_evidence = report["matched_comparison"]["runtime_device_evidence"]
        self.assertIn(runtime_evidence["base_encoder_device"], ("cpu", "cuda", "mps"))
        self.assertEqual(runtime_evidence["base_encoder_device"], runtime_evidence["lora_encoder_device"])
        self.assertEqual(runtime_evidence["training_compute_cost_device"], result.compute_cost["device"])
        self.assertEqual(runtime_evidence["base_encoder_device"], self.trained.base_encoder.device)
        self.assertEqual(runtime_evidence["lora_encoder_device"], self.trained.lora_encoder.device)
        self.assertEqual(
            lora_report["training_summary"]["device"], runtime_evidence["training_compute_cost_device"]
        )
        self.assertEqual(runtime_evidence["status"], "resolved encoders on the same device")
        self.assertFalse(runtime_evidence["included_in_artifact_identities_or_content_hashes"])
        serialized = canonical_json(report).decode("utf-8")
        self.assertNotIn("training_wall_seconds", serialized)
        self.assertNotIn("raw_repeat_elapsed_ns", serialized)
        for arm in report["arms"]:
            self.assertEqual(arm["status"], "ok")
            self.assertIsNotNone(arm["average_precision"])
            self.assertTrue(0.0 <= arm["average_precision"] <= 1.0)
            self.assertEqual(arm["training_exclusion_ids"], {
                "missing_required_signal": ["zblank01"],
                "not_evaluated": [],
                "uncertain": ["e14"],
            })
            self.assertEqual(set(arm["validation_raw_scores"]), {"e04", "e10"})
        base, lora = report["arms"]
        self.assertEqual(base["selection_identity"]["encoder_artifact_id"], self.trained.base_encoder.artifact_id)
        self.assertEqual(base["selection_identity"]["encoder_sha256"], self.trained.base_encoder.artifact_sha256)
        self.assertIsNone(base["selection_identity"]["adapter_artifact_id"])
        self.assertEqual(lora["selection_identity"]["encoder_artifact_id"], self.trained.base_encoder.artifact_id)
        self.assertEqual(lora["selection_identity"]["encoder_sha256"], self.trained.base_encoder.artifact_sha256)
        self.assertEqual(lora["selection_identity"]["adapter_artifact_id"], result.adapter_id)
        self.assertEqual(lora["selection_identity"]["adapter_sha256"], result.adapter_sha256)
        self.assertEqual(lora["encoder"]["composed_artifact_id"], result.encoder_artifact_id)
        self.assertEqual(lora["encoder"]["composed_artifact_sha256"], result.encoder_artifact_sha256)
        self.assertTrue(lora["encoder"]["composed_artifact_id"].endswith("+" + result.adapter_id))
        self.assertEqual(lora["scorer_artifact"]["feature_schema_version"], V1_FEATURE_SCHEMA_VERSION)
        self.assertEqual(lora["scorer_artifact"]["missingness_rule"], V1_MISSINGNESS_RULE)
        self.assertEqual(len(lora["scorer_artifact"]["features"]), len(FEATURE_NAMES))
        self.assertEqual(set(lora["scorer_artifact"]["features"]), set(FEATURE_NAMES))
        self.assertEqual(report["cohort_anomaly_available"], False)
        # Re-running scoring/fitting on the same frozen trained encoders omits all
        # volatile wall observations and yields the identical structural report.
        again = run_candidate_experiment(self.plan, trained_encoders=self.trained).to_dict()
        self.assertEqual(canonical_json(report), canonical_json(again))

    def test_tiny_runtime_local_cost_and_decision_stay_structural(self) -> None:
        environment = _synthetic_environment()
        output = self.root / "structural-cost-unit"
        decision_report = measure_and_select_candidate(
            self.orchestration,
            output_dir=output,
            environment=environment,
            clock_ns=_ScriptedClock(_elapsed_pair()),
        )
        self.assertEqual(decision_report["evidence_scope"], "synthetic_structural_only")
        self.assertEqual(decision_report["status"], "structural_orchestration_complete_not_formal_selection")
        self.assertFalse(decision_report["formal_selection_claim"])
        self.assertFalse(decision_report["formal_cost_measurement_claim"])
        self.assertFalse(decision_report["real_data_effectiveness_claim"])
        self.assertIn("structural_limitations", decision_report)
        summaries = decision_report["cost_measurements"]
        self.assertEqual(sorted(summaries), sorted([FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID]))
        for candidate_id, summary in summaries.items():
            path = output / summary["file"]
            loaded = load_inference_cost_measurement(
                path, expected_sha256=summary["artifact_sha256"], protocol=self.plan.protocol
            )
            self.assertEqual(loaded.candidate_id, candidate_id)
            self.assertEqual(loaded.workload_digest, self.orchestration.workload.digest)
            self.assertEqual(loaded.eligible_pair_count, 2)
            start = 0 if candidate_id == FROZEN_BASE_CANDIDATE_ID else 7
            self.assertEqual(loaded.raw_repeat_elapsed_ns, tuple(_elapsed_pair()[start : start + 7]))
            self.assertEqual(loaded.environment_sha256, summary["environment_sha256"])
            self.assertTrue(loaded.frozen)
            self.assertEqual(summary["protocol_sha256"], self.plan.protocol.protocol_sha256)
        self.assertEqual(summaries[FROZEN_BASE_CANDIDATE_ID]["median_ms_per_pair"], 4.15)
        self.assertEqual(summaries[LORA_CANDIDATE_ID]["median_ms_per_pair"], 2.15)
        selection = decision_report["selection"]
        self.assertIn(selection["selected_candidate"], {FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID})
        self.assertIn(selection["selection_status"], {
            "unique_highest_average_precision",
            "average_precision_tie_broken_by_lower_frozen_inference_cost",
        })
        if selection["selection_status"] == "unique_highest_average_precision":
            values = {arm["candidate_id"]: arm["average_precision"] for arm in decision_report["arms"]}
            highest = max(values.values())
            self.assertEqual(values[selection["selected_candidate"]], highest)
            self.assertEqual(sum(value == highest for value in values.values()), 1)
            self.assertEqual(selection["cost_evidence"], {})
        else:
            self.assertEqual(selection["selected_candidate"], LORA_CANDIDATE_ID)
        self.assertFalse(selection["calibration_rows_used"])
        self.assertFalse(selection["test_rows_used"])
        self.assertFalse(selection["live_timing_at_selection"])
        self.assertFalse(selection["cost_proxy_used"])
        # Frozen bytes are identical to canonical reload; no write happens on selecting again.
        before = {path.name: path.read_bytes() for path in output.iterdir()}
        again = select_candidate_experiment(
            self.orchestration,
            cost_measurements=[
                load_inference_cost_measurement(
                    output / summaries[candidate_id]["file"],
                    expected_sha256=summaries[candidate_id]["artifact_sha256"],
                    protocol=self.plan.protocol,
                )
                for candidate_id in (FROZEN_BASE_CANDIDATE_ID, LORA_CANDIDATE_ID)
            ],
            expected_environment=environment,
        )
        self.assertEqual(again, selection)
        self.assertEqual({path.name: path.read_bytes() for path in output.iterdir()}, before)


if __name__ == "__main__":
    unittest.main()
