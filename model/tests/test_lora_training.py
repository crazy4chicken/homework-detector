"""Focused tests for the optional offline LoRA fine-tuning arm (REQ-044).

The dependency-free cases verify configuration, split and component guarding,
canonical adapter hashing, and that importing the API never imports ML
packages. Runtime cases use a tiny randomly initialized local Qwen3 snapshot
and a real offline tokenizer; they establish structural correctness only and
are never real-data training or effectiveness evidence.
"""

from __future__ import annotations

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
    ArtifactError,
    CompanionMetadata,
    DatasetExample,
    HardNegativeClass,
    Label,
    LORA_ADAPTER_ID_PREFIX,
    LORA_ADAPTER_PROVENANCE_SCHEMA,
    LORA_TRAINING_CONFIG_SCHEMA,
    LoraEncoder,
    LoraTrainingConfig,
    LoraTrainingExample,
    SelectionProtocol,
    Split,
    SplitLeakageError,
    TrainingError,
    ValidationError,
    build_inner_validation_partition,
    load_lora_encoder,
    train_lora_adapter,
)
from homework_model.lora import (
    LORA_PROVENANCE_FILENAME,
    _canonicalize_adapter_config,
    _hash_adapter_files,
    _prepare_pairs,
    _require_lora_runtime,
)

_HAS_RUNTIME = all(
    importlib.util.find_spec(name) is not None for name in ("torch", "transformers", "peft", "safetensors")
)
_MODEL_ROOT = Path(__file__).resolve().parents[1]
_DEFAULT_SNAPSHOT = _MODEL_ROOT / "data" / "qwen3-embedding-0.6b"
_SNAPSHOT = Path(os.environ.get("HOMEWORK_MODEL_PRETRAINED_SNAPSHOT", str(_DEFAULT_SNAPSHOT)))
_CONFIG_PATH = _MODEL_ROOT / "configs" / "lora-training-config.json"
_PINNED_REVISION = "97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3"


def _rows_and_metadata() -> tuple[list[DatasetExample], dict[str, CompanionMetadata], list[LoraTrainingExample]]:
    """Fifteen synthetic train rows over six components (one synthetic, one uncertain).

    The partition hashes components deterministically, so the returned partition
    selection below is computed by the public function, not hard-coded. The raw
    example texts are simple, distinct enough to tokenize, and never real data.
    """
    definitions = [
        ("e00", "comp-a", Label.COPYING_POSITIVE, False, None),
        ("e01", "comp-b", Label.COPYING_POSITIVE, False, None),
        ("e02", "comp-c", Label.COPYING_POSITIVE, False, None),
        ("e03", "comp-d", Label.COPYING_POSITIVE, False, None),
        ("e04", "comp-e", Label.COPYING_POSITIVE, False, None),
        ("e05", "comp-f", Label.COPYING_POSITIVE, False, None),
        ("e06", "comp-a", Label.SHARED_SOURCE_NEGATIVE, False, None),
        ("e07", "comp-b", Label.UNRELATED_NEGATIVE, False, HardNegativeClass.GENERATED_CODE),
        ("e08", "comp-c", Label.PERMITTED_COLLABORATION_NEGATIVE, False, HardNegativeClass.PERMITTED_GROUP_WORK),
        ("e09", "comp-d", Label.UNRELATED_NEGATIVE, False, HardNegativeClass.STARTER_FILE_OR_TEMPLATE),
        ("e10", "comp-e", Label.SHARED_SOURCE_NEGATIVE, False, None),
        ("e11", "comp-f", Label.UNRELATED_NEGATIVE, False, None),
        ("e12", "comp-a", Label.UNRELATED_NEGATIVE, True, None),
        ("e13", "comp-d", Label.UNRELATED_NEGATIVE, True, None),
        ("e14", "comp-b", Label.UNCERTAIN, False, None),
    ]
    examples: list[DatasetExample] = []
    metadata: dict[str, CompanionMetadata] = {}
    training: list[LoraTrainingExample] = []
    for index, (example_id, component_id, label, synthetic, hard_negative) in enumerate(definitions):
        examples.append(
            DatasetExample(
                example_id=example_id,
                left_id="left-" + example_id,
                right_id="right-" + example_id,
                label=label,
                split=Split.TRAIN,
                source_group_id="group-" + component_id,
            )
        )
        metadata[example_id] = CompanionMetadata(
            hard_negative_class=hard_negative,
            synthetic=synthetic,
            adjudication_id="adj-" + example_id,
            component_id=component_id,
        )
        if label == Label.COPYING_POSITIVE:
            left = f"def solve_case_{index}(values):\n    return sorted(values) + [{index}]"
            right = f"def solve_case_{index}(values):\n    return sorted(values) + [{index}]  # same"
        elif label == Label.UNCERTAIN:
            left = "unresolved perhaps"
            right = "unresolved perhaps"
        else:
            left = f"Alpha essay topic {index} discusses planets and rivers."
            right = f"Beta homework answer {index} discusses triangles and gardens."
        if label == Label.UNCERTAIN and synthetic:
            raise AssertionError("test fixture inconsistent")
        training.append(
            LoraTrainingExample(
                example_id=example_id,
                left_text=left,
                right_text=right,
                label=label,
                split=Split.TRAIN,
                component_id=component_id,
                synthetic=synthetic,
            )
        )
    return examples, metadata, training


def _make_tiny_snapshot(root: Path) -> None:
    """Write a tiny randomly initialized local Qwen3 snapshot with the real offline tokenizer."""
    import torch
    import transformers
    from safetensors.torch import save_file

    from homework_model.pretrained import _REQUIRED_SNAPSHOT_FILES

    tokenizer = transformers.AutoTokenizer.from_pretrained(str(_SNAPSHOT), local_files_only=True)
    (root / "1_Pooling").mkdir(parents=True)
    torch.manual_seed(1234)
    config = transformers.Qwen3Config(
        vocab_size=len(tokenizer),
        hidden_size=16,
        intermediate_size=32,
        num_hidden_layers=2,
        num_attention_heads=2,
        num_key_value_heads=1,
        head_dim=8,
        max_position_embeddings=128,
        tie_word_embeddings=False,
    )
    model = transformers.Qwen3ForCausalLM(config).eval()
    (root / "config.json").write_text(
        json.dumps(
            {
                "architectures": ["Qwen3ForCausalLM"],
                "model_type": "qwen3",
                "hidden_size": 16,
                "max_position_embeddings": 128,
                "num_attention_heads": 2,
                "num_key_value_heads": 1,
                "head_dim": 8,
                "num_hidden_layers": 2,
                "intermediate_size": 32,
                "vocab_size": len(tokenizer),
            }
        ),
        encoding="utf-8",
    )
    (root / "1_Pooling" / "config.json").write_text(
        json.dumps({"word_embedding_dimension": 16, "pooling_mode_lasttoken": True}), encoding="utf-8"
    )
    for relative in _REQUIRED_SNAPSHOT_FILES:
        if relative in ("config.json", "1_Pooling/config.json"):
            continue
        destination = root / relative
        if relative == "model.safetensors":
            save_file(model.state_dict(), str(destination))
        else:
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes((_SNAPSHOT / relative).read_bytes())


class LoraConfigAndRegistrationTests(unittest.TestCase):
    def test_default_config_and_published_proposal_are_in_sync(self) -> None:
        config = json.loads(_CONFIG_PATH.read_text(encoding="utf-8"))
        expected = LoraTrainingConfig().to_dict()
        registered = config["training"]
        for key, value in expected.items():
            if key in ("schema", "task_type", "init_lora_weights"):
                continue
            published_key = "batch_size_pairs" if key == "batch_size" else key
            self.assertEqual(registered[published_key], value, key)
        self.assertEqual(config["training"]["peft_task_type"], expected["task_type"])
        self.assertTrue(registered["init_lora_weights"])
        self.assertEqual(registered["schema"], LORA_TRAINING_CONFIG_SCHEMA)
        self.assertEqual(config["base"]["snapshot_revision"], _PINNED_REVISION)
        control = config["comparison_control"]["matched_frozen_base"]
        self.assertIn("same pinned base model/tokenizer/preprocessing/pooling", control)
        self.assertIn("same inner-train rows/labels/exclusions", control)
        self.assertIn("same fixed symmetric scorer recipe", control)
        self.assertIn("structural synthetic tests only", config["status"])
        self.assertEqual(config["status"].split(";")[0], "proposed")
        self.assertEqual(config["base"]["pooling"], "l2-normalized-last-token-left-padding-v1")
        self.assertEqual(config["base"]["preprocessing"], "frozen-nfkc-casefold-whitespace-v1-no-instruction")

    def test_config_roundtrip_and_validation_are_strict(self) -> None:
        config = LoraTrainingConfig()
        body = config.to_dict()
        self.assertEqual(LoraTrainingConfig.from_dict(json.loads(json.dumps(body))), config)
        self.assertEqual(LoraTrainingConfig().to_dict(), body)
        for field, invalid in (
            ("rank", 0),
            ("rank", True),
            ("rank", 2049),
            ("alpha", 0),
            ("alpha", math.nan),
            ("dropout", 1.0),
            ("dropout", -0.1),
            ("target_modules", ()),
            ("target_modules", ("q_proj", "q_proj")),
            ("target_modules", "q_proj"),
            ("target_modules", ("q_proj", "bad-name")),
            ("learning_rate", 0),
            ("weight_decay", -1),
            ("epochs", 0),
            ("batch_size", False),
            ("gradient_accumulation_steps", 0),
            ("max_grad_norm", 0),
            ("similarity_scale", float("inf")),
            ("seed", -1),
            ("schema", "old/1"),
        ):
            with self.subTest(field=field, invalid=invalid):
                with self.assertRaises(ValidationError) as context:
                    replace(config, **{field: invalid})
                self.assertEqual(context.exception.code, "invalid_lora_config")
        tampered = {**body, "optimizer": "SGD"}
        with self.assertRaises(ValidationError) as context:
            LoraTrainingConfig.from_dict(tampered)
        self.assertEqual(context.exception.code, "invalid_lora_config")
        with self.assertRaises(ValidationError) as context:
            LoraTrainingConfig.from_dict({**body, "extra": 1})
        self.assertEqual(context.exception.code, "invalid_lora_config")
        with self.assertRaises(ValidationError) as context:
            LoraTrainingConfig.from_dict({k: v for k, v in body.items() if k != "seed"})
        self.assertEqual(context.exception.code, "invalid_lora_config")

    def test_public_import_does_not_load_optional_ml_runtime(self) -> None:
        code = (
            "import sys, homework_model\n"
            "assert 'peft' not in sys.modules and not any(n == 'torch' or n.startswith('torch.') for n in sys.modules)\n"
            "assert hasattr(homework_model, 'LoraTrainingConfig')\n"
        )
        env = dict(os.environ)
        env["PYTHONPATH"] = str(_MODEL_ROOT / "src")
        result = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_absent_runtime_maps_to_typed_artifact_error(self) -> None:
        with mock.patch.dict(sys.modules, {"torch": None, "transformers": None}):
            with self.assertRaises(ArtifactError) as context:
                _require_lora_runtime()
        self.assertEqual(context.exception.code, "pretrained_runtime_unavailable")

    def test_peft_absence_maps_to_typed_artifact_error(self) -> None:
        fake_torch = mock.Mock()
        fake_transformers = mock.Mock()
        with mock.patch("homework_model.lora._require_runtime", return_value=(fake_torch, fake_transformers)):
            with mock.patch.dict(sys.modules, {"peft": None}):
                with self.assertRaises(ArtifactError) as context:
                    _require_lora_runtime()
        self.assertEqual(context.exception.code, "lora_runtime_unavailable")

    def test_canonical_adapter_config_sorts_target_modules_and_is_valid_json(self) -> None:
        raw = json.dumps({"r": 4, "target_modules": ["v_proj", "q_proj"], "peft_type": "LORA"}).encode()
        canonical, parsed = _canonicalize_adapter_config(raw)
        self.assertEqual(parsed["target_modules"], ["q_proj", "v_proj"])
        self.assertEqual(canonical, b'{"peft_type":"LORA","r":4,"target_modules":["q_proj","v_proj"]}')
        for bad in (b"not json", b"[]"):
            with self.assertRaises(ArtifactError) as context:
                _canonicalize_adapter_config(bad)
            self.assertEqual(context.exception.code, "invalid_lora_adapter")

    def test_adapter_file_identity_is_deterministic_and_content_addressed(self) -> None:
        files = {"adapter_config.json": b"{}", "adapter_model.safetensors": b"weights"}
        first = _hash_adapter_files(files)
        second = _hash_adapter_files({"adapter_model.safetensors": b"weights", "adapter_config.json": b"{}"})
        self.assertEqual(first, second)
        self.assertEqual(first[0], LORA_ADAPTER_ID_PREFIX + first[1])
        self.assertEqual(len(first[1]), 64)
        self.assertNotEqual(first[0], _hash_adapter_files({**files, "adapter_model.safetensors": b"other"})[0])


class LoraTrainingBoundaryTests(unittest.TestCase):
    def setUp(self) -> None:
        self.rows, self.metadata, self.examples = _rows_and_metadata()
        self.partition = build_inner_validation_partition(self.rows, self.metadata, protocol=SelectionProtocol())
        self.protocol = SelectionProtocol()

    def _train_only(self) -> list[LoraTrainingExample]:
        return [e for e in self.examples if e.component_id in self.partition.inner_train_component_ids]

    def test_partition_is_component_disjoint_and_exclusions_recorded(self) -> None:
        self.assertEqual(len(self.partition.inner_train_component_ids) + len(self.partition.inner_validation_component_ids), 6)
        self.assertFalse(set(self.partition.inner_train_component_ids) & set(self.partition.inner_validation_component_ids))
        prepared, exclusions, counts, summary = _prepare_pairs(self._train_only(), self.partition, self.protocol)
        self.assertTrue(prepared)
        self.assertEqual(counts["included"], len(prepared))
        self.assertEqual(summary["partition_sha256"], self.partition.partition_sha256)
        self.assertEqual(summary["protocol_sha256"], self.protocol.protocol_sha256)
        self.assertEqual(len(summary["digest"]), 64)
        # Synthetic rows are included only when their component is inner-train.
        synthetic_ids = [e.example_id for e in self._train_only() if e.synthetic]
        self.assertEqual(counts["synthetic_included"], len(synthetic_ids))
        for synthetic_id in synthetic_ids:
            self.assertIn(synthetic_id, summary["included_example_ids"])
        for row in self.examples:
            if row.synthetic:
                if row.component_id in self.partition.inner_validation_component_ids:
                    self.assertNotIn(row.example_id, summary["included_example_ids"])
                    self.assertIn(row.example_id, self.partition.exclusions["synthetic_in_validation_component"])
        # Uncertain rows are always excluded from fitting, even in inner-train.
        if "comp-b" in self.partition.inner_train_component_ids:
            self.assertEqual(counts["excluded_uncertain"], 1)
            self.assertEqual(exclusions["uncertain"], ("e14",))
        else:
            self.assertEqual(counts["excluded_uncertain"], 0)

    def test_calibration_or_test_rows_raise_typed_split_leakage(self) -> None:
        valid = self._train_only()
        for split in (Split.CALIBRATION, Split.TEST):
            with self.subTest(split=split):
                leaked = [replace(valid[0], split=split)]
                with self.assertRaises(SplitLeakageError) as context:
                    _prepare_pairs(leaked, self.partition, self.protocol)
                self.assertEqual(context.exception.code, "split_lock_violation")

    def test_inner_validation_rows_are_rejected_not_silently_dropped(self) -> None:
        validation = [e for e in self.examples if e.example_id in self.partition.inner_validation_example_ids]
        self.assertTrue(validation)
        with self.assertRaises(SplitLeakageError) as context:
            _prepare_pairs(self._train_only() + validation[:1], self.partition, self.protocol)
        self.assertEqual(context.exception.code, "inner_validation_leakage")

    def test_rows_outside_locked_inner_train_fail_typed(self) -> None:
        unknown = [replace(self._train_only()[0], example_id="not-in-partition", component_id="ghost")]
        with self.assertRaises(ValidationError) as context:
            _prepare_pairs(unknown, self.partition, self.protocol)
        self.assertEqual(context.exception.code, "row_not_in_locked_inner_train")
        duplicate = [self._train_only()[0], self._train_only()[0]]
        with self.assertRaises(ValidationError) as context:
            _prepare_pairs(duplicate, self.partition, self.protocol)
        self.assertEqual(context.exception.code, "duplicate_example_id")
        with self.assertRaises(ValidationError) as context:
            _prepare_pairs(["not-an-example"], self.partition, self.protocol)  # type: ignore[list-item]
        self.assertEqual(context.exception.code, "invalid_training_input")

    def test_protocol_and_partition_shape_are_validated_before_fitting(self) -> None:
        prepared = self._train_only()
        for partition_obj, protocol_obj, code in (
            (object(), self.protocol, "invalid_training_partition"),
            (self.partition, object(), "invalid_selection_protocol"),
            (replace(self.partition, protocol_sha256="0" * 64), self.protocol, "invalid_training_partition"),
            (replace(self.partition, inner_validation_component_ids=self.partition.inner_train_component_ids[:1]), self.protocol, "invalid_training_partition"),
            (replace(self.partition, protocol_sha256=SelectionProtocol(inner_validation_seed=43).protocol_sha256), self.protocol, "invalid_training_partition"),
        ):
            with self.subTest(code=code):
                with self.assertRaises(ValidationError) as context:
                    _prepare_pairs(prepared, partition_obj, protocol_obj)  # type: ignore[arg-type]
                self.assertEqual(context.exception.code, code)

    def test_uncertain_rows_excluded_and_missing_text_recorded(self) -> None:
        train = self._train_only()
        first = train[0]
        uncertain_id = "uncertain-in-inner-train"
        # Missing text may only appear on a real partitioned inner-train example id.
        missing = next(e for e in self._train_only() if e.example_id != first.example_id)
        train = [
            replace(first, example_id=uncertain_id, label=Label.UNCERTAIN),
            replace(missing, left_text="  \t\n "),
            *[
                e
                for e in self._train_only()
                if e.example_id not in (first.example_id, missing.example_id)
            ],
        ]
        prepared, exclusions, counts, summary = _prepare_pairs(train, self.partition, self.protocol)
        self.assertEqual(counts["excluded_missing_text"], 1)
        self.assertIn(missing.example_id, exclusions["invalid_missing_text"])
        self.assertNotIn(missing.example_id, summary["included_example_ids"])
        uncertain_ids = tuple(sorted(e.example_id for e in train if e.label == Label.UNCERTAIN))
        self.assertEqual(counts["excluded_uncertain"], len(uncertain_ids))
        self.assertEqual(exclusions["uncertain"], uncertain_ids)
        self.assertIn(uncertain_id, uncertain_ids)
        self.assertNotIn(uncertain_id, summary["included_example_ids"])
        self.assertEqual(counts["included"], len(prepared))

    def test_invalid_training_examples_and_empty_label_sets_raise(self) -> None:
        valid = self._train_only()[0]
        for field, invalid in (
            ("example_id", ""),
            ("left_text", 42),
            ("label", "copying_positive"),
            ("split", "train"),
            ("component_id", " "),
            ("synthetic", 1),
        ):
            with self.subTest(field=field):
                with self.assertRaises(ValidationError) as context:
                    replace(valid, **{field: invalid})
                self.assertEqual(context.exception.code, "invalid_training_example")
        positives = [e for e in self._train_only() if e.label == Label.COPYING_POSITIVE]
        train_inner = set(self.partition.inner_train_example_ids)
        if positives and all(e.example_id in train_inner for e in positives):
            with self.assertRaises(TrainingError) as context:
                _prepare_pairs(positives, self.partition, self.protocol)
            self.assertEqual(context.exception.code, "empty_lora_training_set")


@unittest.skipUnless(_HAS_RUNTIME, "optional torch/transformers/peft/safetensors runtime is not installed")
class TinyLocalLoraRuntimeTests(unittest.TestCase):
    """Structural runtime tests on a tiny local Qwen3 snapshot; never real-data evidence."""

    @classmethod
    def setUpClass(cls) -> None:
        if not _SNAPSHOT.is_dir():
            raise unittest.SkipTest("local snapshot/tokenizer is not present for the tiny synthetic runtime snapshot")
        cls._temporary = tempfile.TemporaryDirectory(prefix="homework-lora-test-")
        cls.root = Path(cls._temporary.name)
        cls.snapshot = cls.root / "tiny-snapshot"
        _make_tiny_snapshot(cls.snapshot)
        cls.rows, cls.metadata, cls.examples = _rows_and_metadata()
        cls.protocol = SelectionProtocol()
        cls.partition = build_inner_validation_partition(cls.rows, cls.metadata, protocol=cls.protocol)
        cls.train_examples = [e for e in cls.examples if e.component_id in cls.partition.inner_train_component_ids]
        cls.config = LoraTrainingConfig(
            rank=4, alpha=8.0, epochs=2, batch_size=2, gradient_accumulation_steps=1,
            learning_rate=1e-3, weight_decay=0.0, dropout=0.0, seed=11,
        )

    @classmethod
    def tearDownClass(cls) -> None:
        if hasattr(cls, "encoder"):
            del cls.encoder
        cls._temporary.cleanup()

    def _expected_auto_device(self) -> str:
        import torch

        if torch.cuda.is_available():
            return "cuda"
        backends = getattr(torch, "backends", None)
        mps = getattr(backends, "mps", None)
        if mps is not None and mps.is_available():
            return "mps"
        return "cpu"

    def _unavailable_device(self) -> str | None:
        import torch

        if not torch.cuda.is_available():
            return "cuda"
        backends = getattr(torch, "backends", None)
        mps = getattr(backends, "mps", None)
        if mps is None or not mps.is_available():
            return "mps"
        return None

    def _trained(self, name: str, config: LoraTrainingConfig | None = None):
        if not hasattr(self, "encoder"):
            cls = type(self)
            cls.encoder = train_lora_adapter(
                cls.snapshot,
                cls.train_examples,
                cls.partition,
                config=cls.config,
                protocol=cls.protocol,
                adapter_dir=cls.root / "adapter-base",
                model_id="tiny-local-qwen3",
                revision="tiny-synthetic-test",
                expected_base_sha256=None,
            )
        return self.encoder

    def test_lora_trains_frozen_base_and_roundtrips_offline(self) -> None:
        import torch

        from homework_model import Chunk, MediaType

        result = self._trained("base")
        self.assertIsInstance(result.encoder, LoraEncoder)
        self.assertEqual(result.counts["positive"], sum(1 for e in self.train_examples if e.label == Label.COPYING_POSITIVE))
        self.assertEqual(result.counts["included"], len(result.included_example_ids))
        self.assertEqual(result.counts["excluded_uncertain"], sum(1 for e in self.train_examples if e.label == Label.UNCERTAIN))
        self.assertEqual(result.counts["excluded_uncertain"], len(result.exclusions["uncertain"]))
        self.assertEqual(len(result.epoch_mean_losses), self.config.epochs)
        self.assertTrue(all(math.isfinite(loss) for loss in result.epoch_mean_losses))
        self.assertEqual(
            result.compute_cost["optimizer_steps"],
            result.compute_cost["epochs"] * math.ceil(result.counts["included"] / self.config.batch_size),
        )
        self.assertEqual(result.compute_cost["epochs"], self.config.epochs)
        self.assertGreater(result.compute_cost["training_wall_seconds"], 0)
        expected_device = self._expected_auto_device()
        self.assertEqual(result.compute_cost["device"], expected_device)
        self.assertEqual(result.compute_cost["precision"], "float32")
        self.assertEqual(result.encoder.device, expected_device)
        self.assertEqual(next(result.encoder._model.parameters()).device.type, expected_device)
        self.assertEqual(result.encoder_artifact_id, result.encoder.artifact_id)
        self.assertEqual(result.adapter_dir, self.root / "adapter-base")
        adapter_dir = result.adapter_dir
        self.assertIsNotNone(adapter_dir)
        assert adapter_dir is not None
        self.assertEqual(sorted(p.name for p in adapter_dir.iterdir()), sorted(["adapter_config.json", "adapter_model.safetensors", LORA_PROVENANCE_FILENAME]))
        provenance = result.encoder.provenance
        self.assertEqual(provenance["training_summary"]["device"], expected_device)
        self.assertEqual(provenance["training_summary"]["precision"], "float32")
        self.assertEqual(provenance["schema"], LORA_ADAPTER_PROVENANCE_SCHEMA)
        self.assertEqual(provenance["base_encoder_artifact_id"], "tiny-local-qwen3@tiny-synthetic-test")
        self.assertEqual(result.encoder.base_artifact_id, "tiny-local-qwen3@tiny-synthetic-test")
        self.assertEqual(result.encoder.adapter_artifact_id, result.adapter_id)
        self.assertEqual(result.encoder.adapter_sha256, result.adapter_sha256)
        self.assertEqual(result.encoder.artifact_id, result.encoder.base_artifact_id + "+" + result.adapter_id)
        self.assertEqual(provenance["training_data_sha256"], result.training_data_sha256)
        self.assertEqual(provenance["training_partition_sha256"], self.partition.partition_sha256)
        self.assertEqual(provenance["training_protocol_sha256"], self.protocol.protocol_sha256)
        self.assertNotIn("training_wall_seconds", provenance["training_summary"])
        self.assertGreater(provenance["trainable_parameters"], 0)
        self.assertGreater(provenance["total_parameters"], provenance["trainable_parameters"])
        chunks = [
            Chunk("txt", "alpha beta gamma", MediaType.TEXT),
            Chunk("code", "def f(x):\n    return x + 1", MediaType.CODE),
            Chunk("mixed", "alpha beta gamma", MediaType.MIXED),
            Chunk("same-code", "alpha beta gamma", MediaType.CODE),
        ]
        in_memory = result.encoder.encode(chunks)
        reloaded = load_lora_encoder(
            self.snapshot, adapter_dir,
            expected_adapter_sha256=result.adapter_sha256,
            expected_encoder_sha256=result.encoder_artifact_sha256,
            model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
            device="auto",
        )
        self.assertEqual(reloaded.device, expected_device)
        self.assertEqual(next(reloaded._model.parameters()).device.type, expected_device)
        from_disk = reloaded.encode(chunks)
        self.assertEqual(in_memory.artifact_id, from_disk.artifact_id)
        self.assertEqual(in_memory.artifact_sha256, from_disk.artifact_sha256)
        self.assertEqual(len(from_disk.artifact_sha256), 64)
        self.assertEqual([e.chunk_id for e in in_memory.embeddings], [c.chunk_id for c in chunks])
        for a, b in zip(in_memory.embeddings, from_disk.embeddings, strict=True):
            self.assertEqual(len(a.vector), 16)
            self.assertTrue(all(math.isfinite(v) for v in a.vector))
            self.assertLessEqual(max(abs(x - y) for x, y in zip(a.vector, b.vector)), 1e-5)
            self.assertAlmostEqual(math.sqrt(math.fsum(v * v for v in a.vector)), 1.0, places=5)
        by_id = {e.chunk_id: e.vector for e in from_disk.embeddings}
        self.assertEqual(by_id["txt"], by_id["mixed"])
        self.assertEqual(by_id["txt"], by_id["same-code"])
        # The frozen base encoder without adapter must produce different vectors from the adapted encoder,
        # while remaining a conformant versioned pretrained encoder.
        from homework_model.pretrained import PretrainedEncoder as BaseEncoder, load_pretrained_encoder

        self.assertEqual(reloaded.provenance["adapter_artifact_id"], result.adapter_id)
        fresh = load_pretrained_encoder(self.snapshot, model_id="tiny-local-qwen3", revision="tiny-synthetic-test")
        self.assertIsInstance(fresh, BaseEncoder)
        base_out = fresh.encode(chunks)
        self.assertNotEqual(base_out.artifact_id, from_disk.artifact_id)
        self.assertNotEqual(base_out.artifact_sha256, from_disk.artifact_sha256)
        base_by_id = {e.chunk_id: e.vector for e in base_out.embeddings}
        # The adapted encoder differs from its frozen base for the same inputs.
        self.assertTrue(any(abs(x - y) > 1e-4 for x, y in zip(base_by_id["txt"], by_id["txt"], strict=True)))
        # Reloading the same artifact is deterministic.
        second = load_lora_encoder(
            self.snapshot, adapter_dir, model_id="tiny-local-qwen3", revision="tiny-synthetic-test"
        )
        self.assertEqual(reloaded.encode(chunks), second.encode(chunks))
        # Corrupt/missing/tampered frozen files and mismatched identity fail typed.
        with self.assertRaises(ArtifactError) as context:
            load_lora_encoder(self.snapshot, adapter_dir, expected_adapter_sha256="0" * 64)
        self.assertEqual(context.exception.code, "artifact_hash_mismatch")
        with self.assertRaises(ArtifactError) as context:
            load_lora_encoder(
                self.snapshot, adapter_dir, expected_encoder_sha256="0" * 64,
                model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
            )
        self.assertEqual(context.exception.code, "artifact_hash_mismatch")
        with self.assertRaises(ArtifactError) as context:
            load_lora_encoder(self.snapshot, adapter_dir, revision="other-revision")
        self.assertEqual(context.exception.code, "lora_base_mismatch")
        with tempfile.TemporaryDirectory() as temp:
            tampered = Path(temp) / "adapter"
            tampered.mkdir()
            for source in adapter_dir.iterdir():
                (tampered / source.name).write_bytes(source.read_bytes())
            raw = json.loads((tampered / LORA_PROVENANCE_FILENAME).read_text(encoding="utf-8"))
            raw["base_snapshot_revision"] = "forged"
            (tampered / LORA_PROVENANCE_FILENAME).write_text(json.dumps(raw), encoding="utf-8")
            with self.assertRaises(ArtifactError) as context:
                load_lora_encoder(self.snapshot, tampered, model_id="tiny-local-qwen3", revision="tiny-synthetic-test")
            self.assertEqual(context.exception.code, "lora_base_mismatch")
            # A still-valid but non-canonical provenance file is rejected.
            original = json.loads((adapter_dir / LORA_PROVENANCE_FILENAME).read_text(encoding="utf-8"))
            (tampered / LORA_PROVENANCE_FILENAME).write_text(json.dumps(original, indent=2), encoding="utf-8")
            with self.assertRaises(ArtifactError) as context:
                load_lora_encoder(self.snapshot, tampered, model_id="tiny-local-qwen3", revision="tiny-synthetic-test")
            self.assertEqual(context.exception.code, "invalid_lora_provenance")
            (tampered / LORA_PROVENANCE_FILENAME).unlink()
            with self.assertRaises(ArtifactError) as context:
                load_lora_encoder(self.snapshot, tampered)
            self.assertEqual(context.exception.code, "invalid_lora_adapter")
        with self.assertRaises(ArtifactError) as context:
            train_lora_adapter(
                self.snapshot, self.train_examples, self.partition, config=self.config,
                protocol=self.protocol, adapter_dir=adapter_dir,
                model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
            )
        self.assertEqual(context.exception.code, "adapter_destination_exists")

    def test_explicit_cpu_train_reload_and_encode_preserves_identity(self) -> None:
        from homework_model import Chunk, MediaType

        adapter_dir = self.root / "adapter-cpu"
        result = train_lora_adapter(
            self.snapshot, self.train_examples, self.partition, config=self.config,
            protocol=self.protocol, adapter_dir=adapter_dir,
            model_id="tiny-local-qwen3", revision="tiny-synthetic-test", device="cpu",
        )
        self.assertEqual(result.compute_cost["device"], "cpu")
        self.assertEqual(result.compute_cost["precision"], "float32")
        self.assertEqual(result.encoder.device, "cpu")
        self.assertEqual(result.encoder.provenance["training_summary"]["device"], "cpu")
        self.assertEqual(next(result.encoder._model.parameters()).device.type, "cpu")
        chunks = [
            Chunk("txt", "alpha beta gamma", MediaType.TEXT),
            Chunk("code", "def f(x):\n    return x + 1", MediaType.CODE),
        ]
        in_memory = result.encoder.encode(chunks)
        self.assertEqual(in_memory.artifact_id, result.encoder_artifact_id)
        reloaded = load_lora_encoder(
            self.snapshot, adapter_dir,
            expected_adapter_sha256=result.adapter_sha256,
            expected_encoder_sha256=result.encoder_artifact_sha256,
            model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
            device="cpu",
        )
        self.assertEqual(reloaded.device, "cpu")
        self.assertEqual(next(reloaded._model.parameters()).device.type, "cpu")
        from_disk = reloaded.encode(chunks)
        self.assertEqual(from_disk.artifact_id, in_memory.artifact_id)
        self.assertEqual(from_disk.artifact_sha256, in_memory.artifact_sha256)
        self.assertEqual([e.chunk_id for e in from_disk.embeddings], [c.chunk_id for c in chunks])
        for embedding in from_disk.embeddings:
            self.assertEqual(len(embedding.vector), 16)
            self.assertTrue(all(math.isfinite(value) for value in embedding.vector))
        # Reloading the same frozen artifact under auto keeps the pinned identity.
        auto_reloaded = load_lora_encoder(
            self.snapshot, adapter_dir,
            model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
            device="auto",
        )
        self.assertEqual(auto_reloaded.device, self._expected_auto_device())
        self.assertEqual(next(auto_reloaded._model.parameters()).device.type, auto_reloaded.device)
        self.assertEqual(auto_reloaded.artifact_id, reloaded.artifact_id)
        self.assertEqual(auto_reloaded.artifact_sha256, reloaded.artifact_sha256)
        self.assertEqual(auto_reloaded.adapter_artifact_id, reloaded.adapter_artifact_id)

    def test_device_selection_failures_are_typed_without_cpu_fallback(self) -> None:
        base_result = self._trained("base")
        adapter_dir = base_result.adapter_dir
        assert adapter_dir is not None
        for invalid in ("tpu", "cuda:0", "", None, 1):
            with self.subTest(selector=invalid):
                with self.assertRaises(ValidationError) as context:
                    train_lora_adapter(
                        self.snapshot, self.train_examples, self.partition, config=self.config,
                        protocol=self.protocol, model_id="tiny-local-qwen3",
                        revision="tiny-synthetic-test", device=invalid,  # type: ignore[arg-type]
                    )
                self.assertEqual(context.exception.code, "invalid_lora_device")
                with self.assertRaises(ValidationError) as context:
                    load_lora_encoder(
                        self.snapshot, adapter_dir, model_id="tiny-local-qwen3",
                        revision="tiny-synthetic-test", device=invalid,  # type: ignore[arg-type]
                    )
                self.assertEqual(context.exception.code, "invalid_lora_device")
        with mock.patch("homework_model.lora.resolve_device", side_effect=ValueError("unavailable")):
            with self.assertRaises(TrainingError) as context:
                train_lora_adapter(
                    self.snapshot, self.train_examples, self.partition, config=self.config,
                    protocol=self.protocol, model_id="tiny-local-qwen3",
                    revision="tiny-synthetic-test", adapter_dir=self.root / "adapter-unavailable",
                    device="cuda",
                )
            self.assertEqual(context.exception.code, "lora_device_unavailable")
            with self.assertRaises(ArtifactError) as context:
                load_lora_encoder(
                    self.snapshot, adapter_dir, model_id="tiny-local-qwen3",
                    revision="tiny-synthetic-test", device="cuda",
                )
            self.assertEqual(context.exception.code, "lora_device_unavailable")
        unavailable = self._unavailable_device()
        if unavailable is not None:
            with self.assertRaises(TrainingError) as context:
                train_lora_adapter(
                    self.snapshot, self.train_examples, self.partition, config=self.config,
                    protocol=self.protocol, model_id="tiny-local-qwen3",
                    revision="tiny-synthetic-test",
                    adapter_dir=self.root / "adapter-unavailable-actual", device=unavailable,
                )
            self.assertEqual(context.exception.code, "lora_device_unavailable")
            with self.assertRaises(ArtifactError) as context:
                load_lora_encoder(
                    self.snapshot, adapter_dir, model_id="tiny-local-qwen3",
                    revision="tiny-synthetic-test", device=unavailable,
                )
            self.assertEqual(context.exception.code, "lora_device_unavailable")

    def test_same_seed_and_data_reproduce_bytes_and_different_seed_changes_adapter(self) -> None:
        result = self._trained("base")
        again = train_lora_adapter(
            self.snapshot, list(reversed(self.train_examples)), self.partition, config=self.config,
            protocol=self.protocol, model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
        )
        self.assertEqual(again.adapter_sha256, result.adapter_sha256)
        self.assertEqual(again.encoder_artifact_sha256, result.encoder_artifact_sha256)
        self.assertEqual(again.epoch_mean_losses, result.epoch_mean_losses)
        self.assertEqual(again.compute_cost["device"], result.compute_cost["device"])
        self.assertEqual(again.compute_cost["device"], self._expected_auto_device())
        other_config = replace(self.config, seed=self.config.seed + 1)
        other = train_lora_adapter(
            self.snapshot, self.train_examples, self.partition, config=other_config,
            protocol=self.protocol, model_id="tiny-local-qwen3", revision="tiny-synthetic-test",
        )
        self.assertNotEqual(other.adapter_sha256, result.adapter_sha256)
        self.assertNotEqual(other.encoder_artifact_sha256, result.encoder_artifact_sha256)

    def test_training_rejects_leaked_rows_before_runtime_work(self) -> None:
        validation = [e for e in self.examples if e.example_id in self.partition.inner_validation_example_ids]
        for rows, expected_type, code in (
            (self.train_examples + validation[:1], SplitLeakageError, "inner_validation_leakage"),
            ([replace(self.train_examples[0], split=Split.CALIBRATION)], SplitLeakageError, "split_lock_violation"),
            ([replace(self.train_examples[0], split=Split.TEST)], SplitLeakageError, "split_lock_violation"),
        ):
            with self.subTest(code=code):
                with mock.patch("homework_model.lora._require_lora_runtime", side_effect=AssertionError("must not load ML runtime for leaked rows")):
                    with self.assertRaises(expected_type) as context:
                        train_lora_adapter(self.snapshot, rows, self.partition, config=self.config, protocol=self.protocol)
                self.assertEqual(context.exception.code, code)

    def test_missing_snapshot_or_bad_target_is_typed(self) -> None:
        with self.assertRaises(ArtifactError) as context:
            train_lora_adapter(self.root / "absent", self.train_examples, self.partition, config=self.config, protocol=self.protocol)
        self.assertEqual(context.exception.code, "missing_pretrained_file")
        bad_config = replace(self.config, target_modules=("nonexistent_q_proj",))
        with self.assertRaises(TrainingError) as context:
            train_lora_adapter(self.snapshot, self.train_examples, self.partition, config=bad_config, protocol=self.protocol)
        self.assertEqual(context.exception.code, "lora_attach_failed")
if __name__ == "__main__":
    unittest.main()
