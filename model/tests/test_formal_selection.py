"""Focused synthetic protocol tests for preregistered selection records (REQ-044)."""

from __future__ import annotations

import copy
import json
import math
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest import mock

from homework_model import (
    ArtifactError,
    CandidateValidation,
    CompanionMetadata,
    DatasetExample,
    HardNegativeClass,
    InferenceCostMeasurement,
    InnerValidationPartition,
    Label,
    SelectionProtocol,
    Split,
    SplitLeakageError,
    ValidationError,
    build_inner_validation_partition,
    load_inference_cost_measurement,
    measure_inference_cost,
    save_inference_cost_measurement,
    select_deployment_candidate,
)
from homework_model.formal_selection import _parse_cost_measurement

SHA_A = "a" * 64
SHA_B = "b" * 64
SHA_C = "c" * 64
SHA_D = "d" * 64
WORKLOAD = "e" * 64
ENCODER_ID = "Qwen/Qwen3-Embedding-0.6B@theoretical-test"


def environment() -> dict:
    return {
        "python_implementation": "CPython",
        "python_version": "3.12.16",
        "os": "synthetic-test-os",
        "cpu_model": "synthetic-test-cpu",
        "cpu_count": 4,
        "memory_bytes": 8_000_000_000,
        "gpu_model": None,
        "gpu_count": 0,
        "accelerator_device": "cpu",
        "accelerator_driver": None,
        "precision": "float32",
        "thread_settings": {"OMP_NUM_THREADS": "1"},
        "blas_settings": {"openblas_num_threads": "1"},
        "uv_lock_sha256": SHA_C,
        "environment_lock_sha256": SHA_D,
        "concurrent_workload": False,
    }


def example(example_id: str, component: str, label: Label = Label.COPYING_POSITIVE, split: Split = Split.TRAIN) -> DatasetExample:
    return DatasetExample(
        example_id=example_id,
        left_id=f"left-{example_id}",
        right_id=f"right-{example_id}",
        label=label,
        split=split,
        source_group_id=f"source-{example_id}",
    )


def meta(
    component: str | None,
    *,
    synthetic: bool = False,
    hard_negative: HardNegativeClass | None = None,
) -> CompanionMetadata:
    return CompanionMetadata(
        hard_negative_class=hard_negative,
        synthetic=synthetic,
        adjudication_id=f"adj-{component}",
        component_id=component,
    )


class _Clock:
    """Deterministic clock: one warm-up gap plus exact per-repeat elapsed values."""

    def __init__(self, elapsed_ns: list[int]) -> None:
        self.elapsed = list(elapsed_ns)
        self.current = 0
        self.calls = 0

    def __call__(self) -> int:
        self.calls += 1
        if self.calls % 2 == 1:
            return self.current
        self.current += self.elapsed[(self.calls // 2) - 1]
        return self.current


_SYNTHETIC_ELAPSED_NS = (8_000_000, 12_000_000, 9_000_000, 11_000_000, 10_000_000, 100_000_000, 7_000_000)


def make_measurement(
    candidate_id: str = "candidate-beta",
    *,
    elapsed_ns: list[int] | None = None,
    protocol: SelectionProtocol | None = None,
    pair_count: int = 4,
) -> InferenceCostMeasurement:
    callback_count = 0

    def score_workload() -> list[float]:
        nonlocal callback_count
        callback_count += 1
        return [0.1, 0.2, 0.3, 0.4][:pair_count] if pair_count <= 4 else [0.1] * pair_count

    measurement = measure_inference_cost(
        candidate_id=candidate_id,
        encoder_artifact_id=ENCODER_ID,
        encoder_sha256=SHA_A,
        scorer_sha256=SHA_B,
        workload_digest=WORKLOAD,
        eligible_pair_count=pair_count,
        environment=environment(),
        score_workload=score_workload,
        protocol=protocol,
        clock_ns=_Clock(list(_SYNTHETIC_ELAPSED_NS) if elapsed_ns is None else elapsed_ns),
    )
    assert callback_count == 10
    return measurement


def candidate(
    candidate_id: str,
    average_precision: float | None,
    *,
    status: str = "ok",
    adapter: bool = False,
    encoder_sha256: str = SHA_A,
) -> CandidateValidation:
    return CandidateValidation(
        candidate_id=candidate_id,
        encoder_artifact_id=ENCODER_ID,
        encoder_sha256=encoder_sha256,
        scorer_sha256=SHA_B,
        status=status,
        average_precision=average_precision,
        adapter_artifact_id="adapter-lora@theoretical-test" if adapter else None,
        adapter_sha256=SHA_D if adapter else None,
    )


def select(candidates: list[CandidateValidation], measurements: list, *, protocol: SelectionProtocol | None = None) -> dict:
    return select_deployment_candidate(
        candidates,
        expected_workload_digest=WORKLOAD,
        eligible_pair_count=4,
        expected_environment=environment(),
        cost_measurements=measurements,
        protocol=protocol,
    )


class SelectionProtocolTests(unittest.TestCase):
    def test_protocol_is_deterministic_canonical_and_preregisters_fixed_cost_settings(self) -> None:
        protocol = SelectionProtocol()
        payload = protocol.artifact()
        self.assertEqual(payload["schema"], "homework-model.selection-protocol/1")
        self.assertEqual(payload["inner_validation"]["rule"], "component-sha256-rank-v1")
        self.assertEqual(payload["inner_validation"]["fraction"], 0.2)
        self.assertEqual(payload["inner_validation"]["seed"], 42)
        cost = payload["inference_cost"]
        self.assertEqual(cost["metric"], "median_end_to_end_inference_latency_per_eligible_inner_validation_pair")
        self.assertEqual(cost["unit"], "ms/pair")
        self.assertEqual(cost["timer"], "perf_counter_ns")
        self.assertEqual(cost["pair_batch_size"], 16)
        self.assertEqual(cost["encoder_chunk_batch_size"], 16)
        self.assertEqual(cost["warmup_iterations"], 3)
        self.assertEqual(cost["timed_repeats"], 7)
        self.assertEqual(cost["aggregation"], "median")
        self.assertEqual(cost["median_precision_decimals"], 6)
        self.assertEqual(len(protocol.protocol_sha256), 64)
        self.assertEqual(protocol.artifact(), SelectionProtocol().artifact())
        changed = SelectionProtocol(inner_validation_seed=43)
        self.assertNotEqual(protocol.protocol_sha256, changed.protocol_sha256)

    def test_invalid_protocol_settings_raise_typed_error(self) -> None:
        for kwargs in (
            {"inner_validation_fraction": 0.0},
            {"inner_validation_fraction": 1.0},
            {"inner_validation_fraction": float("nan")},
            {"inner_validation_fraction": True},
            {"inner_validation_seed": True},
            {"inner_validation_seed": 1.5},
            {"inner_validation_fraction": 0.2, "inner_validation_seed": "42"},
            {"cost_precision_decimals": -1},
            {"cost_precision_decimals": 13},
            {"cost_precision_decimals": True},
            {"protocol_id": ""},
            {"schema": "homework-model.selection-protocol/0"},
        ):
            with self.subTest(kwargs=kwargs):
                with self.assertRaises(ValidationError) as context:
                    SelectionProtocol(**kwargs)
                self.assertEqual(context.exception.code, "invalid_selection_protocol")

    def test_prepared_config_records_the_matching_preregistered_protocol_digest(self) -> None:
        config = json.loads(
            (Path(__file__).resolve().parents[1] / "configs" / "m1-training-and-measurement-config.json").read_text(
                encoding="utf-8"
            )
        )
        protocol = SelectionProtocol()
        body = protocol.to_dict()
        self.assertTrue(config["status"].startswith("prepared;"))
        self.assertEqual(config["selection"]["inner_validation_rule"], body["inner_validation"] | {
            "protocol_id": protocol.protocol_id,
            "protocol_schema": protocol.schema,
        })
        self.assertEqual(config["selection"]["protocol_artifact_sha256"], protocol.protocol_sha256)
        cost = config["inference_cost"]
        self.assertEqual(cost["timed_path"], "shared encoding, required feature extraction, and scoring per pair")
        self.assertEqual(cost["median_precision_decimals"], body["inference_cost"]["median_precision_decimals"])
        self.assertEqual(cost["median_rounding"], body["inference_cost"]["median_rounding"])
        self.assertEqual(cost["dispersion"], body["inference_cost"]["dispersion"])
        self.assertEqual(cost["frozen_artifact_schema"], "homework-model.inference-cost-measurement/1")


class InnerValidationPartitionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.examples: list[DatasetExample] = []
        self.metadata: dict[str, CompanionMetadata] = {}
        for c in range(6):
            component = f"component-{c}"
            for r in range(3):
                eid = f"example-{c}-{r}"
                self.examples.append(example(eid, component))
                self.metadata[eid] = meta(component)

    def test_partition_is_deterministic_component_disjoint_and_train_only(self) -> None:
        first = build_inner_validation_partition(self.examples, self.metadata)
        second = build_inner_validation_partition(list(reversed(self.examples)), dict(reversed(self.metadata.items())))
        self.assertIsInstance(first, InnerValidationPartition)
        self.assertEqual(first.to_dict(), second.to_dict())
        self.assertEqual(first.partition_sha256, second.partition_sha256)
        self.assertEqual(first.protocol_sha256, SelectionProtocol().protocol_sha256)
        self.assertEqual(len(first.inner_train_component_ids) + len(first.inner_validation_component_ids), 6)
        self.assertEqual(len(first.inner_validation_component_ids), 1)
        self.assertEqual(len(first.inner_train_component_ids), 5)
        self.assertTrue(set(first.inner_train_component_ids).isdisjoint(first.inner_validation_component_ids))
        self.assertEqual(len(first.inner_validation_example_ids), 3)
        self.assertEqual(len(first.inner_train_example_ids), 15)
        self.assertTrue(set(first.inner_validation_example_ids).isdisjoint(first.inner_train_example_ids))
        for component in first.inner_validation_component_ids:
            expected = sorted(example.example_id for example in self.examples if example.source_group_id.startswith(f"source-{component}-"))
            self.assertTrue(set(expected).issubset(first.inner_validation_example_ids))
        self.assertEqual(first.to_dict()["exclusions"], {
            "synthetic_in_validation_component": [],
            "uncertain_in_train_component": [],
            "uncertain_in_validation_component": [],
        })

    def test_uncertain_and_synthetic_rows_never_enter_validation(self) -> None:
        baseline = build_inner_validation_partition(self.examples, self.metadata)
        validation_component = baseline.inner_validation_component_ids[0]
        train_component = baseline.inner_train_component_ids[0]
        examples = list(self.examples)
        metadata = dict(self.metadata)
        examples.append(example("uncertain-train", train_component, Label.UNCERTAIN))
        metadata["uncertain-train"] = meta(train_component)
        examples.append(example("uncertain-validation", validation_component, Label.UNCERTAIN))
        metadata["uncertain-validation"] = meta(validation_component)
        examples.append(example("synthetic-train", train_component, Label.UNRELATED_NEGATIVE))
        metadata["synthetic-train"] = meta(train_component, synthetic=True)
        examples.append(example("synthetic-validation", validation_component, Label.UNRELATED_NEGATIVE))
        metadata["synthetic-validation"] = meta(validation_component, synthetic=True)
        partition = build_inner_validation_partition(examples, metadata)
        self.assertNotIn("uncertain-train", partition.inner_train_example_ids + partition.inner_validation_example_ids)
        self.assertNotIn("uncertain-validation", partition.inner_train_example_ids + partition.inner_validation_example_ids)
        self.assertNotIn("synthetic-validation", partition.inner_train_example_ids + partition.inner_validation_example_ids)
        self.assertNotIn("synthetic-validation", partition.inner_train_example_ids)
        self.assertIn("synthetic-train", partition.inner_train_example_ids)
        self.assertEqual(partition.exclusions["synthetic_in_validation_component"], ("synthetic-validation",))
        self.assertEqual(partition.exclusions["uncertain_in_train_component"], ("uncertain-train",))
        self.assertEqual(partition.exclusions["uncertain_in_validation_component"], ("uncertain-validation",))

    def test_non_train_rows_raise_split_leakage_before_metadata_is_needed(self) -> None:
        for split in (Split.CALIBRATION, Split.TEST):
            with self.subTest(split=split):
                rows = list(self.examples)
                rows.append(example("held-out", "held-component", split=split))
                with self.assertRaises(SplitLeakageError) as context:
                    build_inner_validation_partition(rows, self.metadata)
                self.assertEqual(context.exception.code, "split_lock_violation")
                self.assertEqual(context.exception.category, "split_leakage")

    def test_invalid_train_rows_raise_typed_errors(self) -> None:
        rows = list(self.examples)
        with self.assertRaises(ValidationError) as duplicate:
            build_inner_validation_partition(rows + [rows[0]], self.metadata)
        self.assertEqual(duplicate.exception.code, "duplicate_example_id")
        rows.append(example("no-meta", "extra"))
        with self.assertRaises(ValidationError) as missing:
            build_inner_validation_partition(rows, self.metadata)
        self.assertEqual(missing.exception.code, "missing_companion_metadata")
        rows.pop()
        bad_meta = dict(self.metadata)
        bad_meta[rows[0].example_id] = meta(None)
        with self.assertRaises(ValidationError) as component:
            build_inner_validation_partition(rows, bad_meta)
        self.assertEqual(component.exception.code, "missing_component_id")
        bad_meta[rows[0].example_id] = replace(self.metadata[rows[0].example_id], synthetic="yes")  # type: ignore[arg-type]
        with self.assertRaises(ValidationError) as synthetic:
            build_inner_validation_partition(rows, bad_meta)
        self.assertEqual(synthetic.exception.code, "invalid_companion_metadata")
        bad_meta[rows[0].example_id] = replace(
            self.metadata[rows[0].example_id],
            hard_negative_class=HardNegativeClass.COMMON_LIBRARY_OR_BOILERPLATE,
        )
        with self.assertRaises(ValidationError) as conflict:
            build_inner_validation_partition(rows, bad_meta)
        self.assertEqual(conflict.exception.code, "conflicting_companion_metadata")
        same_component = [rows[0], replace(rows[0], example_id="second-example")]
        with self.assertRaises(ValidationError) as insufficient:
            build_inner_validation_partition(same_component, {**self.metadata, "second-example": self.metadata[rows[0].example_id]})
        self.assertEqual(insufficient.exception.code, "insufficient_components")

    def test_partition_with_no_eligible_validation_rows_fails_typed(self) -> None:
        # Exactly two components: the hash-ranked validation component is made entirely uncertain.
        base = [example("a", "comp-a"), example("b", "comp-b")]
        metadata = {"a": meta("comp-a"), "b": meta("comp-b")}
        validation = build_inner_validation_partition(base, metadata).inner_validation_component_ids[0]
        validation_id = "a" if validation == "comp-a" else "b"
        rows = [replace(row, label=Label.UNCERTAIN) if row.example_id == validation_id else row for row in base]
        with self.assertRaises(ValidationError) as context:
            build_inner_validation_partition(rows, metadata)
        self.assertEqual(context.exception.code, "empty_inner_validation")


class InferenceCostMeasurementTests(unittest.TestCase):
    def test_measurement_runs_three_warmups_then_records_seven_raw_repeats_and_median(self) -> None:
        protocol = SelectionProtocol()
        measurement = make_measurement()
        self.assertEqual(measurement.raw_repeat_elapsed_ns, _SYNTHETIC_ELAPSED_NS)
        expected_ms = [value / 4 / 1_000_000 for value in _SYNTHETIC_ELAPSED_NS]
        self.assertEqual(list(measurement.raw_repeat_ms_per_pair), expected_ms)
        self.assertEqual(measurement.median_ms_per_pair, 2.5)
        self.assertEqual(measurement.dispersion["minimum_ms_per_pair"], 1.75)
        self.assertEqual(measurement.dispersion["maximum_ms_per_pair"], 25.0)
        self.assertEqual(
            measurement.dispersion["population_stdev_ms_per_pair"],
            __import__("statistics").pstdev(expected_ms),
        )
        self.assertTrue(measurement.frozen)
        self.assertEqual(measurement.warmup_iterations, 3)
        self.assertEqual(measurement.timed_repeats, 7)
        self.assertEqual(measurement.pair_batch_size, 16)
        self.assertEqual(measurement.encoder_chunk_batch_size, 16)
        self.assertEqual(measurement.timer, "perf_counter_ns")
        self.assertEqual(measurement.aggregation, "median")
        self.assertEqual(measurement.protocol_sha256, protocol.protocol_sha256)
        self.assertEqual(measurement.environment_sha256, measurement.to_dict()["environment_sha256"])
        self.assertEqual(measurement.artifact_sha256, _parse_cost_measurement(measurement.to_dict()).artifact_sha256)

    def test_measurement_rejects_incomplete_environment_and_bad_workload_before_recording(self) -> None:
        def good_workload() -> list[float]:
            return [0.1, 0.2, 0.3, 0.4]

        kwargs = dict(
            candidate_id="candidate-alpha",
            encoder_artifact_id=ENCODER_ID,
            encoder_sha256=SHA_A,
            scorer_sha256=SHA_B,
            workload_digest=WORKLOAD,
            eligible_pair_count=4,
            score_workload=good_workload,
            clock_ns=_Clock(list(_SYNTHETIC_ELAPSED_NS)),
        )
        missing_environment = environment()
        del missing_environment["blas_settings"]
        for override in (
            {"environment": missing_environment},
            {"environment": {**environment(), "python_version": "3.11.9"}},
            {"environment": {**environment(), "concurrent_workload": True}},
            {"environment": {**environment(), "gpu_count": 1}},
            {"environment": {**environment(), "uv_lock_sha256": "A" * 64}},
            {"eligible_pair_count": 0},
            {"eligible_pair_count": True},
            {"workload_digest": "f" * 63},
            {"encoder_sha256": "A" * 64},
            {"candidate_id": ""},
        ):
            with self.subTest(override=override):
                with self.assertRaises(ValidationError) as context:
                    measure_inference_cost(**{"environment": environment(), **kwargs, **override})
                self.assertIn(context.exception.code, {"invalid_inference_cost_request", "invalid_inference_cost_environment"})
        bad_workloads = (
            lambda: [0.1, 0.2, 0.3],
            lambda: [0.1, 0.2, 0.3, float("nan")],
            lambda: [0.1, 0.2, 0.3, True],
            lambda: "scores",
        )
        for workload in bad_workloads:
            with self.subTest(workload=workload):
                with self.assertRaises(ValidationError) as context:
                    measure_inference_cost(**{"environment": environment(), **kwargs, "score_workload": workload})
                self.assertEqual(context.exception.code, "invalid_inference_cost_workload")

    def test_failed_or_nonpositive_timed_repeat_is_rejected(self) -> None:
        def workload() -> list[float]:
            return [0.1, 0.2, 0.3, 0.4]

        kwargs = dict(
            candidate_id="candidate-alpha",
            encoder_artifact_id=ENCODER_ID,
            encoder_sha256=SHA_A,
            scorer_sha256=SHA_B,
            workload_digest=WORKLOAD,
            eligible_pair_count=4,
            environment=environment(),
            score_workload=workload,
        )
        with self.assertRaises(ValidationError) as failed:
            measure_inference_cost(
                **{"environment": environment(), **kwargs}, clock_ns=_Clock([10_000_000] * 6 + [0])
            )
        self.assertEqual(failed.exception.code, "invalid_inference_cost_measurement")
        zero = _Clock([0] + [10_000_000] * 6)
        with self.assertRaises(ValidationError) as nonpositive:
            measure_inference_cost(**{"environment": environment(), **kwargs}, clock_ns=zero)
        self.assertEqual(nonpositive.exception.code, "invalid_inference_cost_measurement")

    def test_save_and_load_roundtrip_canonical_bytes_digest_and_write_once(self) -> None:
        measurement = make_measurement()
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "cost.json"
            digest = save_inference_cost_measurement(measurement, target)
            raw = target.read_bytes()
            self.assertEqual(raw, json.dumps(measurement.to_dict(), ensure_ascii=True, sort_keys=True, separators=(",", ":")).encode("utf-8"))
            self.assertEqual(digest, measurement.artifact_sha256)
            # The artifact digest addresses the canonical body excluding the embedded digest field,
            # and the written bytes embed that digest in canonical JSON order.
            self.assertNotEqual(digest, __import__("hashlib").sha256(raw).hexdigest())
            loaded = load_inference_cost_measurement(target, expected_sha256=digest)
            self.assertEqual(loaded.to_dict(), measurement.to_dict())
            with self.assertRaises(ArtifactError) as exists:
                save_inference_cost_measurement(measurement, target)
            self.assertEqual(exists.exception.code, "inference_cost_artifact_exists")
            with self.assertRaises(ArtifactError) as mismatch:
                load_inference_cost_measurement(target, expected_sha256="0" * 64)
            self.assertEqual(mismatch.exception.code, "artifact_hash_mismatch")
            with self.assertRaises(ArtifactError) as missing:
                load_inference_cost_measurement(Path(directory) / "absent.json")
            self.assertEqual(missing.exception.code, "missing_artifact")
            # Pretty printing is noncanonical bytes and is rejected even against a matching expected digest.
            target.write_text(json.dumps(measurement.to_dict(), indent=2), encoding="utf-8")
            with self.assertRaises(ArtifactError) as pretty_mismatch:
                load_inference_cost_measurement(target, expected_sha256=digest)
            self.assertEqual(pretty_mismatch.exception.code, "invalid_inference_cost_measurement")

    def test_tampered_measurements_are_rejected_with_typed_codes(self) -> None:
        measurement = make_measurement()
        for forged, code in (
            (replace(measurement, median_ms_per_pair=2.5001), "invalid_inference_cost_measurement"),
            (replace(measurement, raw_repeat_ms_per_pair=(1.0,) * 7), "invalid_inference_cost_measurement"),
            (replace(measurement, dispersion={**measurement.dispersion, "minimum_ms_per_pair": 0.0}), "invalid_inference_cost_measurement"),
            (replace(measurement, environment={**environment(), "cpu_model": "other"}), "artifact_hash_mismatch"),
            (replace(measurement, frozen=False), "unfrozen_inference_cost_measurement"),
            (replace(measurement, warmup_iterations=2), "inference_cost_protocol_mismatch"),
            (replace(measurement, timed_repeats=5), "inference_cost_protocol_mismatch"),
            (replace(measurement, pair_batch_size=8), "inference_cost_protocol_mismatch"),
            (replace(measurement, encoder_chunk_batch_size=8), "inference_cost_protocol_mismatch"),
            (replace(measurement, timer="time.time"), "inference_cost_protocol_mismatch"),
            (replace(measurement, aggregation="mean"), "inference_cost_protocol_mismatch"),
            (replace(measurement, protocol_sha256="0" * 64), "inference_cost_protocol_mismatch"),
        ):
            with self.subTest(code=code, forged=forged.median_ms_per_pair):
                if code in {"invalid_inference_cost_measurement", "unfrozen_inference_cost_measurement", "inference_cost_protocol_mismatch"}:
                    with self.assertRaises(ArtifactError) as context:
                        _parse_cost_measurement(forged.to_dict())
                    self.assertEqual(context.exception.code, code)
                else:
                    # Self-consistent serialization validates; binding to the original digest catches substitution.
                    with self.assertRaises(ArtifactError) as context:
                        _parse_cost_measurement(forged.to_dict(), expected_artifact_sha256=measurement.artifact_sha256)
                    self.assertEqual(context.exception.code, "artifact_hash_mismatch")
        body = measurement.to_dict()
        body["median_ms_per_pair"] = 2.5001
        with self.assertRaises(ArtifactError) as digest:
            _parse_cost_measurement(body)
        self.assertEqual(digest.exception.code, "artifact_hash_mismatch")
        for field in ("median_ms_per_pair", "raw_repeat_ms_per_pair", "dispersion", "scorer_sha256", "environment_sha256"):
            incomplete = copy.deepcopy(measurement.to_dict())
            del incomplete[field]
            with self.assertRaises(ArtifactError) as context:
                _parse_cost_measurement(incomplete)
            self.assertEqual(context.exception.code, "invalid_inference_cost_measurement")


class FormalSelectionDecisionTests(unittest.TestCase):
    def test_unique_highest_validation_ap_wins_without_consulting_cost(self) -> None:
        decision = select(
            [candidate("alpha", 0.6), candidate("beta", 0.8), candidate("gamma", 0.7)],
            [],
        )
        self.assertEqual(decision["schema"], "homework-model.selection-decision/1")
        self.assertEqual(decision["selected_candidate"], "beta")
        self.assertEqual(decision["selection_status"], "unique_highest_average_precision")
        self.assertEqual(decision["highest_average_precision"], 0.8)
        self.assertEqual(decision["tied_candidate_ids"], [])
        self.assertEqual(decision["cost_evidence"], {})
        self.assertFalse(decision["live_timing_at_selection"])
        self.assertFalse(decision["cost_proxy_used"])
        self.assertFalse(decision["calibration_rows_used"])
        self.assertFalse(decision["test_rows_used"])

    def test_ap_tie_uses_lower_valid_frozen_cost_not_candidate_id(self) -> None:
        alpha = make_measurement("alpha")
        beta_elapsed = [20_000_000, 20_000_000, 20_000_000, 20_000_000, 20_000_000, 20_000_000, 20_000_000]
        beta = make_measurement("beta", elapsed_ns=beta_elapsed)
        tied = [candidate("alpha", 0.75), candidate("beta", 0.75)]
        decision = select(tied, [alpha, beta])
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_lower_frozen_inference_cost")
        self.assertEqual(decision["selected_candidate"], "alpha")
        self.assertEqual(decision["minimum_recorded_median_ms_per_pair"], 2.5)
        self.assertEqual(decision["cost_evidence"]["beta"]["median_ms_per_pair"], 5.0)
        # Swapping which stable ID has the faster record selects beta, proving ID is not the cost proxy.
        faster_beta = make_measurement("beta")
        slower_alpha = make_measurement("alpha", elapsed_ns=beta_elapsed)
        decision = select(tied, [slower_alpha, faster_beta])
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_lower_frozen_inference_cost")
        self.assertEqual(decision["selected_candidate"], "beta")
        self.assertEqual(decision["minimum_recorded_median_ms_per_pair"], 2.5)

    def test_ascending_stable_candidate_id_only_after_valid_equal_measured_cost(self) -> None:
        alpha = make_measurement("alpha")
        gamma = make_measurement("gamma")
        tied = [candidate("gamma", 0.75), candidate("alpha", 0.75)]
        decision = select(tied, [gamma, alpha])
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_stable_candidate_id")
        self.assertEqual(decision["selected_candidate"], "alpha")
        self.assertEqual(decision["minimum_recorded_median_ms_per_pair"], 2.5)
        self.assertEqual([item["candidate_id"] for item in decision["candidates"]], ["alpha", "gamma"])

    def test_measured_cost_equality_is_at_recorded_protocol_precision(self) -> None:
        protocol = SelectionProtocol(cost_precision_decimals=1)
        alpha_elapsed = [8_000_000, 10_160_000, 10_000_000, 10_000_000, 10_000_000, 10_000_000, 10_000_000]
        beta_elapsed = [8_000_000, 10_120_000, 10_000_000, 10_000_000, 10_000_000, 10_000_000, 10_000_000]
        alpha = make_measurement("alpha", elapsed_ns=alpha_elapsed, protocol=protocol)
        beta = make_measurement("beta", elapsed_ns=beta_elapsed, protocol=protocol)
        self.assertEqual(alpha.median_ms_per_pair, 2.5)
        self.assertEqual(beta.median_ms_per_pair, 2.5)
        self.assertNotEqual(alpha.raw_repeat_ms_per_pair, beta.raw_repeat_ms_per_pair)
        decision = select([candidate("beta", 0.75), candidate("alpha", 0.75)], [beta, alpha], protocol=protocol)
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_stable_candidate_id")
        self.assertEqual(decision["selected_candidate"], "alpha")
        self.assertEqual(decision["minimum_recorded_median_ms_per_pair"], 2.5)

    def test_missing_incomplete_unfrozen_or_nonmatching_cost_leaves_tie_unresolved_without_proxy(self) -> None:
        alpha = make_measurement("alpha")
        beta = make_measurement("beta")
        tied = [candidate("alpha", 0.75), candidate("beta", 0.75)]
        # Missing evidence entirely.
        decision = select(tied, [])
        self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
        self.assertIsNone(decision["selected_candidate"])
        self.assertEqual(decision["cost_evidence_issues"], {
            "alpha": ["missing_frozen_measurement"], "beta": ["missing_frozen_measurement"],
        })
        # One valid record does not resolve a tie when the other tied arm lacks evidence.
        decision = select(tied, [alpha])
        self.assertIsNone(decision["selected_candidate"])
        self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
        self.assertEqual(decision["cost_evidence_issues"], {"beta": ["missing_frozen_measurement"]})
        self.assertIn("alpha", decision["cost_evidence"])
        # Incomplete record mapping.
        incomplete = alpha.to_dict()
        del incomplete["raw_repeat_ms_per_pair"]
        self._assert_unresolved(tied, [incomplete, beta], "alpha", "invalid_inference_cost_measurement")
        # A forged/edited frozen record with recomputed self-digest is still invalid.
        self._assert_unresolved(tied, [replace(alpha, median_ms_per_pair=999.0), beta], "alpha", "invalid_inference_cost_measurement")
        self._assert_unresolved(tied, [replace(alpha, frozen=False), beta], "alpha", "unfrozen_inference_cost_measurement")
        self._assert_unresolved(tied, [replace(alpha, warmup_iterations=2), beta], "alpha", "inference_cost_protocol_mismatch")
        self._assert_unresolved(tied, [replace(alpha, environment={**environment(), "cpu_model": "other-cpu"}), beta], "alpha", "environment_mismatch")
        self._assert_unresolved(tied, [replace(alpha, workload_digest="f" * 64), beta], "alpha", "workload_digest_mismatch")
        self._assert_unresolved(tied, [replace(alpha, eligible_pair_count=5), beta], "alpha", "invalid_inference_cost_measurement")
        self._assert_unresolved(tied, [replace(alpha, encoder_sha256=SHA_C), beta], "alpha", "candidate_identity_mismatch")
        self._assert_unresolved(tied, [replace(alpha, scorer_sha256=SHA_C), beta], "alpha", "candidate_identity_mismatch")
        # Adapter mismatch: measurement must carry matching adapter identity and hash when the arm deploys LoRA.
        lora_tied = [candidate("alpha", 0.75, adapter=True), candidate("beta", 0.75)]
        self._assert_unresolved(lora_tied, [alpha, beta], "alpha", "candidate_identity_mismatch")
        # Duplicate records for one tied arm are ambiguous.
        self._assert_unresolved(tied, [alpha, copy.deepcopy(alpha), beta], "alpha", "ambiguous_frozen_measurement")

    def _assert_unresolved(self, candidates: list[CandidateValidation], records: list, candidate_id: str, issue: str) -> None:
        with self.subTest(candidate_id=candidate_id, issue=issue):
            decision = select(candidates, records)
            self.assertEqual(decision["selection_status"], "average_precision_tie_unresolved")
            self.assertIsNone(decision["selected_candidate"])
            self.assertEqual(decision["cost_evidence_issues"][candidate_id], [issue])
            self.assertFalse(decision["cost_proxy_used"])

    def test_matched_lora_adapter_provenance_is_accepted_and_compared(self) -> None:
        protocol = SelectionProtocol()
        lora = replace(
            make_measurement("qwen-lora"),
            encoder_artifact_id=ENCODER_ID,
            adapter_artifact_id="adapter-lora@theoretical-test",
            adapter_sha256=SHA_D,
        )
        # Frozen base measurement with identical encoder/scorer/environment/workload but cheaper recorded cost.
        base = make_measurement(
            "qwen-frozen-base",
            elapsed_ns=[6_000_000] * 7,
        )
        tied = [
            candidate("qwen-frozen-base", 0.8),
            candidate("qwen-lora", 0.8, adapter=True),
        ]
        decision = select(tied, [lora, base], protocol=protocol)
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_lower_frozen_inference_cost")
        self.assertEqual(decision["selected_candidate"], "qwen-frozen-base")
        self.assertEqual(decision["cost_evidence"]["qwen-lora"]["median_ms_per_pair"], 2.5)
        self.assertEqual(decision["cost_evidence"]["qwen-frozen-base"]["median_ms_per_pair"], 1.5)
        self.assertEqual(lora.environment, base.environment)

    def test_selection_consults_no_clock(self) -> None:
        alpha = make_measurement("alpha")
        beta = make_measurement("beta")
        tied = [candidate("alpha", 0.75), candidate("beta", 0.75)]
        with mock.patch("homework_model.formal_selection.time.perf_counter_ns", side_effect=AssertionError("selection must not time candidates")):
            decision = select(tied, [alpha, beta])
        self.assertEqual(decision["selection_status"], "average_precision_tie_broken_by_stable_candidate_id")
        self.assertEqual(decision["selected_candidate"], "alpha")
        self.assertFalse(decision["live_timing_at_selection"])

    def test_ineligible_or_unavailable_ap_is_reported_without_selection(self) -> None:
        for candidates, expected in (
            ([candidate("alpha", None), candidate("beta", None)], "average_precision_unavailable"),
            ([candidate("alpha", 0.9, status="failed"), candidate("beta", 0.8, status="not_evaluated")], "average_precision_unavailable"),
        ):
            with self.subTest(expected=expected):
                decision = select(candidates, [make_measurement("alpha"), make_measurement("beta")])
                self.assertEqual(decision["selection_status"], expected)
                self.assertIsNone(decision["selected_candidate"])
        failed = select([candidate("alpha", 0.9, status="failed"), candidate("beta", 0.8)], [])
        self.assertEqual(failed["selected_candidate"], "beta")
        self.assertEqual(failed["selection_status"], "unique_highest_average_precision")

    def test_invalid_selection_requests_raise_typed_errors(self) -> None:
        base = dict(
            candidate_id="alpha",
            encoder_artifact_id=ENCODER_ID,
            encoder_sha256=SHA_A,
            scorer_sha256=SHA_B,
            status="ok",
            average_precision=0.8,
            adapter_artifact_id=None,
            adapter_sha256=None,
        )
        for override in (
            {"average_precision": True},
            {"average_precision": "0.7"},
            {"average_precision": -0.1},
            {"average_precision": 1.1},
            {"average_precision": float("nan")},
            {"average_precision": math.inf},
            {"candidate_id": ""},
            {"encoder_sha256": "A" * 64},
            {"scorer_sha256": "short"},
            {"adapter_artifact_id": "lora"},
            {"adapter_sha256": SHA_D},
        ):
            with self.subTest(override=override):
                with self.assertRaises(ValidationError) as context:
                    CandidateValidation(**{**base, **override})
                self.assertEqual(context.exception.code, "invalid_candidate_validation")
        with self.assertRaises(ValidationError) as duplicate:
            select([candidate("alpha", 0.8), candidate("alpha", 0.7)], [])
        self.assertEqual(duplicate.exception.code, "duplicate_candidate_id")
        with self.assertRaises(ValidationError) as empty:
            select([], [])
        self.assertEqual(empty.exception.code, "invalid_selection_request")


if __name__ == "__main__":
    unittest.main()
