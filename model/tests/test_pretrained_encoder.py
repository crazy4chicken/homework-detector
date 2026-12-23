"""Focused tests for the optional offline pretrained neural encoder (REQ-017/REQ-018)."""

from __future__ import annotations

import importlib.util
import json
import math
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from homework_model import (
    PRETRAINED_ENCODER_SCHEMA,
    ArtifactError,
    Chunk,
    Encoder,
    MediaType,
    PretrainedEncoder,
    ValidationError,
    load_pretrained_encoder,
    run_encoder_smoke,
)
from homework_model.debug import default_artifact_dir
from homework_model.pretrained import (
    _REQUIRED_SNAPSHOT_FILES,
    _move_inputs_to_device,
    resolve_device,
)

_HAS_RUNTIME = (
    importlib.util.find_spec("torch") is not None
    and importlib.util.find_spec("transformers") is not None
)
_DEFAULT_SNAPSHOT = Path(__file__).resolve().parents[1] / "data" / "qwen3-embedding-0.6b"
_SNAPSHOT = Path(os.environ.get("HOMEWORK_MODEL_PRETRAINED_SNAPSHOT", str(_DEFAULT_SNAPSHOT)))
_PINNED_REVISION = "97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3"
_PINNED_ARTIFACT_SHA256 = "52ad1fb98908b5665eef47c94d47b0aced99575c60fa7b60dd5ab8308750fe77"


def _write_fake_snapshot(root: Path, *, architecture: str = "Qwen3ForCausalLM") -> None:
    (root / "1_Pooling").mkdir(parents=True)
    (root / "config.json").write_text(
        json.dumps(
            {
                "architectures": [architecture],
                "model_type": "qwen3",
                "hidden_size": 4,
                "max_position_embeddings": 8,
            }
        ),
        encoding="utf-8",
    )
    (root / "1_Pooling" / "config.json").write_text(
        json.dumps({"word_embedding_dimension": 4, "pooling_mode_lasttoken": True}),
        encoding="utf-8",
    )
    for relative in _REQUIRED_SNAPSHOT_FILES:
        if relative not in ("config.json", "1_Pooling/config.json"):
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("{}", encoding="utf-8")


class _FakeAvailability:
    def __init__(self, available: bool | Exception) -> None:
        self._available = available

    def is_available(self) -> bool:
        if isinstance(self._available, Exception):
            raise self._available
        return self._available


class _FakeTorch:
    float32 = "float32"

    def __init__(self, *, cuda: bool | Exception = False, mps: bool | Exception | None = None) -> None:
        self.cuda = _FakeAvailability(cuda)
        self.backends = None if mps is None else SimpleNamespace(mps=_FakeAvailability(mps))


class _RecordingModel:
    def __init__(self, *, placement_error: Exception | None = None) -> None:
        self.to_devices: list[str] = []
        self._placement_error = placement_error

    def eval(self) -> "_RecordingModel":
        return self

    def to(self, device: str) -> "_RecordingModel":
        self.to_devices.append(device)
        if self._placement_error is not None:
            raise self._placement_error
        return self


def _fake_transformers(
    model: _RecordingModel | None = None,
) -> tuple[Any, list[tuple[str, tuple[Any, ...], dict[str, Any]]], _RecordingModel]:
    loaded_model = model if model is not None else _RecordingModel()
    calls: list[tuple[str, tuple[Any, ...], dict[str, Any]]] = []
    tokenizer = object()

    def load_tokenizer(*args: Any, **kwargs: Any) -> Any:
        calls.append(("tokenizer", args, kwargs))
        return tokenizer

    def load_model(*args: Any, **kwargs: Any) -> Any:
        calls.append(("model", args, kwargs))
        return loaded_model

    transformers = SimpleNamespace(
        AutoTokenizer=SimpleNamespace(from_pretrained=load_tokenizer),
        AutoModel=SimpleNamespace(from_pretrained=load_model),
    )
    return transformers, calls, loaded_model


class _RecordingTensor:
    def __init__(self) -> None:
        self.moved_to: list[str] = []

    def to(self, device: str) -> "_RecordingTensor":
        self.moved_to.append(device)
        return self


class DeviceResolutionTests(unittest.TestCase):
    def test_auto_prefers_cuda_then_mps_then_cpu(self) -> None:
        cases = [
            (True, True, "cuda"),
            (True, False, "cuda"),
            (False, True, "mps"),
            (False, False, "cpu"),
            (False, None, "cpu"),
        ]
        for cuda, mps, expected in cases:
            with self.subTest(cuda=cuda, mps=mps):
                self.assertEqual(resolve_device(_FakeTorch(cuda=cuda, mps=mps), "auto"), expected)

    def test_explicit_selectors_are_validated(self) -> None:
        torch = _FakeTorch(cuda=True, mps=True)
        self.assertEqual(resolve_device(torch, "cpu"), "cpu")
        self.assertEqual(resolve_device(torch, "cuda"), "cuda")
        self.assertEqual(resolve_device(torch, "mps"), "mps")
        self.assertEqual(resolve_device(torch), "cuda")
        for selector in ("gpu", "CUDA", "", None, 123):
            with self.subTest(selector=selector):
                with self.assertRaises(ValueError):
                    resolve_device(torch, selector)  # type: ignore[arg-type]

    def test_unavailable_explicit_devices_and_availability_errors_do_not_fall_back(self) -> None:
        with self.assertRaises(ValueError):
            resolve_device(_FakeTorch(cuda=False, mps=True), "cuda")
        with self.assertRaises(ValueError):
            resolve_device(_FakeTorch(cuda=True, mps=False), "mps")
        with self.assertRaises(ValueError):
            resolve_device(_FakeTorch(cuda=False, mps=None), "mps")
        with self.assertRaises(ValueError):
            resolve_device(_FakeTorch(cuda=RuntimeError("cuda probe failed"), mps=True), "auto")
        with self.assertRaises(ValueError):
            resolve_device(_FakeTorch(cuda=False, mps=RuntimeError("mps probe failed")), "auto")

    def test_every_tokenizer_tensor_moves_to_the_resolved_device(self) -> None:
        tensors = {
            "input_ids": _RecordingTensor(),
            "attention_mask": _RecordingTensor(),
            "token_type_ids": _RecordingTensor(),
        }
        moved = _move_inputs_to_device({**tensors, "metadata": "unchanged"}, "mps")
        for name, tensor in tensors.items():
            self.assertIs(moved[name], tensor)
            self.assertEqual(tensor.moved_to, ["mps"])
        self.assertEqual(moved["metadata"], "unchanged")


class PretrainedEncoderBoundaryTests(unittest.TestCase):
    def _stub(self, *, device: str = "cpu") -> PretrainedEncoder:
        return PretrainedEncoder(
            tokenizer=None,
            model=None,
            artifact_id="pretrained-test@1",
            artifact_sha256="a" * 64,
            dimension=4,
            pooling="test",
            max_tokens=8,
            device=device,
        )

    def test_direct_encoder_defaults_to_cpu_and_rejects_unresolved_selector(self) -> None:
        self.assertEqual(self._stub().device, "cpu")
        for selector in ("auto", "gpu", ""):
            with self.subTest(selector=selector):
                with self.assertRaises(ValidationError) as context:
                    self._stub(device=selector)
                self.assertEqual(context.exception.code, "invalid_device")

    def test_schema_is_versioned(self) -> None:
        self.assertEqual(PRETRAINED_ENCODER_SCHEMA, "homework-model.pretrained-encoder-artifact/1")

    def test_empty_batch_returns_provenance_without_loading_a_model(self) -> None:
        encoder = self._stub()
        self.assertIsInstance(encoder, Encoder)
        result = encoder.encode([])
        self.assertEqual(result.embeddings, ())
        self.assertEqual(result.artifact_id, "pretrained-test@1")
        self.assertEqual(result.artifact_sha256, "a" * 64)

    def test_invalid_batches_fail_with_typed_validation_codes(self) -> None:
        encoder = self._stub()
        cases = [
            ("not-a-list", "invalid_chunks"),
            (["not-a-chunk"], "invalid_chunk"),
            ([Chunk("", "text", MediaType.TEXT)], "invalid_chunk_id"),
            (
                [Chunk("same", "text", MediaType.TEXT), Chunk("same", "other", MediaType.CODE)],
                "duplicate_chunk_id",
            ),
            ([Chunk("c", 42, MediaType.TEXT)], "invalid_text"),  # type: ignore[arg-type]
            ([Chunk("c", "text", "binary")], "invalid_media_type"),  # type: ignore[arg-type]
        ]
        for chunks, code in cases:
            with self.subTest(code=code):
                with self.assertRaises(ValidationError) as context:
                    encoder.encode(chunks)  # type: ignore[arg-type]
                self.assertEqual(context.exception.code, code)

    def test_snapshot_metadata_and_digest_are_validated_before_loading_weights(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "snapshot"
            _write_fake_snapshot(root)
            with self.assertRaises(ArtifactError) as mismatch:
                load_pretrained_encoder(root, expected_artifact_sha256="0" * 64)
            self.assertEqual(mismatch.exception.code, "artifact_hash_mismatch")
            (root / "model.safetensors").unlink()
            with self.assertRaises(ArtifactError) as missing:
                load_pretrained_encoder(root)
            self.assertEqual(missing.exception.code, "missing_pretrained_file")
            with self.assertRaises(ArtifactError) as missing_dir:
                load_pretrained_encoder(Path(directory) / "absent")
            self.assertEqual(missing_dir.exception.code, "missing_pretrained_file")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "bad-architecture"
            _write_fake_snapshot(root)
            config = json.loads((root / "config.json").read_text(encoding="utf-8"))
            config["architectures"] = "not-a-list"
            (root / "config.json").write_text(json.dumps(config), encoding="utf-8")
            with self.assertRaises(ArtifactError) as architecture:
                load_pretrained_encoder(root)
            self.assertEqual(architecture.exception.code, "unsupported_pretrained_model")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "missing-model-type"
            _write_fake_snapshot(root)
            config = json.loads((root / "config.json").read_text(encoding="utf-8"))
            config.pop("model_type")
            (root / "config.json").write_text(json.dumps(config), encoding="utf-8")
            with self.assertRaises(ArtifactError) as model_type:
                load_pretrained_encoder(root)
            self.assertEqual(model_type.exception.code, "invalid_pretrained_metadata")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "invalid-expected-digest"
            _write_fake_snapshot(root)
            with self.assertRaises(ArtifactError) as digest:
                load_pretrained_encoder(root, expected_artifact_sha256="not-a-digest")
            self.assertEqual(digest.exception.code, "invalid_expected_sha256")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "wrong-pooling"
            _write_fake_snapshot(root)
            (root / "1_Pooling" / "config.json").write_text(
                json.dumps({"word_embedding_dimension": 4, "pooling_mode_lasttoken": False}),
                encoding="utf-8",
            )
            with self.assertRaises(ArtifactError) as pooling:
                load_pretrained_encoder(root)
            self.assertEqual(pooling.exception.code, "unsupported_pretrained_pooling")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "unsupported-dtype"
            _write_fake_snapshot(root)
            with self.assertRaises(ArtifactError) as dtype:
                load_pretrained_encoder(root, torch_dtype="float16")
            self.assertEqual(dtype.exception.code, "unsupported_pretrained_dtype")

    def test_load_device_validation_and_unavailable_are_typed_before_weight_loading(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "snapshot"
            _write_fake_snapshot(root)
            for selector in ("gpu", "CUDA", "", None):
                with self.subTest(selector=selector):
                    with patch("homework_model.pretrained._require_runtime") as runtime:
                        with self.assertRaises(ValidationError) as context:
                            load_pretrained_encoder(root, device=selector)  # type: ignore[arg-type]
                        self.assertEqual(context.exception.code, "invalid_device")
                        runtime.assert_not_called()
            unavailable = [
                (_FakeTorch(cuda=False, mps=True), "cuda"),
                (_FakeTorch(cuda=True, mps=False), "mps"),
                (_FakeTorch(cuda=RuntimeError("cuda probe failed"), mps=True), "auto"),
            ]
            for torch, selector in unavailable:
                with self.subTest(selector=selector):
                    transformers, calls, _ = _fake_transformers()
                    with patch(
                        "homework_model.pretrained._require_runtime",
                        return_value=(torch, transformers),
                    ):
                        with self.assertRaises(ArtifactError) as context:
                            load_pretrained_encoder(root, device=selector)
                    self.assertEqual(context.exception.code, "pretrained_device_unavailable")
                    self.assertEqual(calls, [])

    def test_load_resolves_device_once_and_keeps_identity_independent_of_device(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "snapshot"
            _write_fake_snapshot(root)
            cases = [
                (True, True, "auto", "cuda"),
                (False, True, "auto", "mps"),
                (False, False, "auto", "cpu"),
                (True, True, "cpu", "cpu"),
                (True, True, "mps", "mps"),
            ]
            baseline: tuple[str, str, dict[str, Any]] | None = None
            for cuda, mps, selector, expected in cases:
                with self.subTest(selector=selector, cuda=cuda, mps=mps):
                    torch = _FakeTorch(cuda=cuda, mps=mps)
                    transformers, calls, model = _fake_transformers()
                    with patch(
                        "homework_model.pretrained._require_runtime",
                        return_value=(torch, transformers),
                    ):
                        encoder = load_pretrained_encoder(root, device=selector)
                    self.assertEqual(encoder.device, expected)
                    self.assertEqual(model.to_devices, [expected])
                    self.assertEqual([name for name, _, _ in calls], ["tokenizer", "model"])
                    self.assertNotIn("device", encoder.provenance)
                    identity = (encoder.artifact_id, encoder.artifact_sha256, encoder.provenance)
                    if baseline is None:
                        baseline = identity
                    else:
                        self.assertEqual(identity, baseline)

    def test_model_placement_failure_is_typed_without_retry(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "snapshot"
            _write_fake_snapshot(root)
            model = _RecordingModel(placement_error=RuntimeError("placement failed"))
            transformers, _, _ = _fake_transformers(model)
            torch = _FakeTorch(cuda=True, mps=True)
            with patch(
                "homework_model.pretrained._require_runtime",
                return_value=(torch, transformers),
            ):
                with self.assertRaises(ArtifactError) as context:
                    load_pretrained_encoder(root, device="cuda")
            self.assertEqual(context.exception.code, "pretrained_load_failed")
            self.assertEqual(model.to_devices, ["cuda"])

    def test_smoke_explicit_pretrained_snapshot_does_not_fall_back_to_synthetic(self) -> None:
        from homework_model import PilotPackageResolver
        from test_development_package import build_development_subset_package

        with tempfile.TemporaryDirectory() as directory:
            root = build_development_subset_package(
                Path(directory),
                rows=[("e1", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-1")],
                file_contents={"sub-f1": b"first content\n", "sub-f2": b"second content\n"},
            )
            with self.assertRaises(ArtifactError) as missing:
                run_encoder_smoke(
                    PilotPackageResolver(root),
                    pretrained_encoder=Path(directory) / "absent-snapshot",
                )
            self.assertEqual(missing.exception.code, "missing_pretrained_file")
            with self.assertRaises(ValidationError) as conflict:
                run_encoder_smoke(
                    PilotPackageResolver(root),
                    artifact_dir=default_artifact_dir(),
                    pretrained_encoder=Path(directory) / "absent-snapshot",
                )
            self.assertEqual(conflict.exception.code, "conflicting_encoder_selection")


def _expected_auto_device(torch: Any) -> str:
    if torch.cuda.is_available():
        return "cuda"
    mps = getattr(getattr(torch, "backends", None), "mps", None)
    if mps is not None and mps.is_available():
        return "mps"
    return "cpu"


@unittest.skipUnless(_HAS_RUNTIME, "optional torch/transformers runtime is not installed")
class RealRuntimeDeviceTests(unittest.TestCase):
    def _fake_encoder(self, torch: Any, device: str) -> tuple[PretrainedEncoder, Any]:
        class FakeTokenizer:
            def __call__(self, texts: list[str], **kwargs: Any) -> dict[str, Any]:
                if kwargs.get("return_tensors") != "pt":
                    return {"input_ids": [[1, 2, 3] for _ in texts]}
                count = len(texts)
                return {
                    "input_ids": torch.tensor([[1, 2, 3]] * count, dtype=torch.long),
                    "attention_mask": torch.tensor([[1, 1, 1]] * count, dtype=torch.long),
                    "token_type_ids": torch.tensor([[0, 0, 0]] * count, dtype=torch.long),
                }

        class FakeModel:
            def __init__(self) -> None:
                self.seen: list[dict[str, str]] = []

            def __call__(self, **inputs: Any) -> Any:
                self.seen.append(
                    {
                        name: value.device.type
                        for name, value in inputs.items()
                        if hasattr(value, "device")
                    }
                )
                ids = inputs["input_ids"]
                hidden = torch.ones(
                    (ids.shape[0], ids.shape[1], 4),
                    dtype=torch.float32,
                    device=ids.device,
                )
                return SimpleNamespace(last_hidden_state=hidden)

        model = FakeModel()
        encoder = PretrainedEncoder(
            tokenizer=FakeTokenizer(),
            model=model,
            artifact_id="device-test@1",
            artifact_sha256="b" * 64,
            dimension=4,
            pooling="test",
            max_tokens=None,
            device=device,
        )
        return encoder, model

    def test_auto_resolution_matches_actual_runtime_and_uses_available_accelerator(self) -> None:
        import torch

        expected = _expected_auto_device(torch)
        self.assertEqual(resolve_device(torch, "auto"), expected)
        self.assertEqual(resolve_device(torch, "cpu"), "cpu")
        if expected == "cuda":
            self.assertEqual(resolve_device(torch, "cuda"), "cuda")
        elif expected == "mps":
            self.assertEqual(resolve_device(torch, "mps"), "mps")
        if not torch.cuda.is_available():
            with self.assertRaises(ValueError):
                resolve_device(torch, "cuda")
        mps = getattr(getattr(torch, "backends", None), "mps", None)
        if mps is None or not mps.is_available():
            with self.assertRaises(ValueError):
                resolve_device(torch, "mps")

    def test_encode_moves_all_tokenizer_tensors_and_returns_cpu_vectors(self) -> None:
        import torch

        import homework_model.pretrained as pretrained_module

        device = _expected_auto_device(torch)
        encoder, model = self._fake_encoder(torch, device)
        chunks = [
            Chunk("a", "alpha", MediaType.TEXT),
            Chunk("b", "beta", MediaType.CODE),
        ]
        with patch.object(pretrained_module, "_require_runtime", return_value=(torch, None)):
            result = encoder.encode(chunks)
        self.assertEqual(encoder.device, device)
        self.assertEqual(
            model.seen,
            [
                {
                    "input_ids": device,
                    "attention_mask": device,
                    "token_type_ids": device,
                }
            ],
        )
        self.assertEqual([item.chunk_id for item in result.embeddings], ["a", "b"])
        for item in result.embeddings:
            self.assertEqual(item.vector, (0.5, 0.5, 0.5, 0.5))

    def test_explicit_cpu_parity_is_only_asserted_on_the_same_resolved_device(self) -> None:
        import torch

        import homework_model.pretrained as pretrained_module

        auto_device = _expected_auto_device(torch)
        auto_encoder, _ = self._fake_encoder(torch, auto_device)
        cpu_encoder, _ = self._fake_encoder(torch, "cpu")
        chunks = [Chunk("same", "alpha beta", MediaType.TEXT)]
        with patch.object(pretrained_module, "_require_runtime", return_value=(torch, None)):
            auto_result = auto_encoder.encode(chunks)
            cpu_result = cpu_encoder.encode(chunks)
        self.assertEqual(cpu_encoder.device, "cpu")
        self.assertEqual(cpu_result.artifact_id, auto_result.artifact_id)
        self.assertEqual(cpu_result.artifact_sha256, auto_result.artifact_sha256)
        for item in cpu_result.embeddings:
            self.assertEqual(item.vector, (0.5, 0.5, 0.5, 0.5))
        if auto_device == "cpu":
            self.assertEqual(cpu_result, auto_result)
        else:
            self.assertNotEqual(auto_encoder.device, "cpu")


@unittest.skipUnless(_HAS_RUNTIME, "optional torch/transformers runtime is not installed")
class RealPretrainedEncoderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        if not _SNAPSHOT.is_dir():
            raise unittest.SkipTest(
                "local pinned Qwen3-Embedding-0.6B snapshot is not present; set "
                "HOMEWORK_MODEL_PRETRAINED_SNAPSHOT"
            )
        cls.encoder = load_pretrained_encoder(
            _SNAPSHOT,
            model_id="Qwen/Qwen3-Embedding-0.6B",
            revision=_PINNED_REVISION,
        )

    def _assert_real_vector(self, vector: tuple[float, ...]) -> None:
        self.assertEqual(len(vector), 1024)
        self.assertTrue(all(math.isfinite(value) for value in vector))
        self.assertTrue(
            all(value == struct.unpack("<f", struct.pack("<f", value))[0] for value in vector)
        )
        norm = math.sqrt(math.fsum(value * value for value in vector))
        self.assertAlmostEqual(norm, 1.0, places=5)

    def test_real_snapshot_loads_with_pinned_provenance(self) -> None:
        self.assertIsInstance(self.encoder, Encoder)
        self.assertEqual(self.encoder.dimension, 1024)
        self.assertEqual(self.encoder.max_tokens, 32768)
        self.assertNotIn("device", self.encoder.provenance)
        self.assertEqual(
            self.encoder.artifact_id,
            "Qwen/Qwen3-Embedding-0.6B@" + _PINNED_REVISION,
        )
        self.assertEqual(self.encoder.artifact_sha256, _PINNED_ARTIFACT_SHA256)
        self.assertIn("last-token", self.encoder._pooling)
        provenance = self.encoder.provenance
        self.assertEqual(
            provenance["file_sha256"]["model.safetensors"],
            "0437e45c94563b09e13cb7a64478fc406947a93cb34a7e05870fc8dcd48e23fd",
        )
        self.assertEqual(
            provenance["file_sha256"]["tokenizer.json"],
            "def76fb086971c7867b829c23a26261e38d9d74e02139253b38aeb9df8b4b50a",
        )
        self.assertEqual(provenance["dimension"], 1024)
        self.assertEqual(provenance["model_revision"], _PINNED_REVISION)
        self.assertIn("nfkc", provenance["preprocessing"])
        self.assertIn("l2-normalized-last-token", provenance["pooling"])

    def test_real_auto_uses_the_resolved_runtime_device(self) -> None:
        import torch

        self.assertEqual(self.encoder.device, _expected_auto_device(torch))

    def test_real_explicit_cpu_matches_auto_only_when_cpu_is_resolved(self) -> None:
        import torch

        if _expected_auto_device(torch) != "cpu":
            self.skipTest("auto resolved an accelerator; no cross-device bitwise parity is promised")
        cpu_encoder = load_pretrained_encoder(
            _SNAPSHOT,
            model_id="Qwen/Qwen3-Embedding-0.6B",
            revision=_PINNED_REVISION,
            device="cpu",
        )
        self.assertEqual(cpu_encoder.device, "cpu")
        self.assertEqual(cpu_encoder.artifact_id, self.encoder.artifact_id)
        self.assertEqual(cpu_encoder.artifact_sha256, self.encoder.artifact_sha256)
        chunks = [Chunk("parity", "alpha beta", MediaType.TEXT)]
        self.assertEqual(
            cpu_encoder.encode(chunks).embeddings[0].vector,
            self.encoder.encode(chunks).embeddings[0].vector,
        )

    def test_real_encoder_applies_approved_normalization_equivalently(self) -> None:
        first = self.encoder.encode([Chunk("a", "ＡＬＰＨＡ\t beta\n", MediaType.TEXT)]).embeddings[0].vector
        second = self.encoder.encode([Chunk("b", "alpha beta", MediaType.CODE)]).embeddings[0].vector
        self.assertEqual(first, second)

    def test_real_text_code_and_mixed_chunks_use_one_deterministic_encoder_path(self) -> None:
        chunks = [
            Chunk("text", "alpha beta gamma", MediaType.TEXT),
            Chunk("code", "def f(x):\n    return x + 1", MediaType.CODE),
            Chunk("mixed", "alpha beta gamma", MediaType.MIXED),
            Chunk("code-same", "alpha beta gamma", MediaType.CODE),
            Chunk("zh", "中文代码 测试", MediaType.TEXT),
        ]
        first = self.encoder.encode(chunks)
        second = self.encoder.encode(chunks)
        self.assertEqual(first, second)
        self.assertEqual(first.artifact_id, self.encoder.artifact_id)
        self.assertEqual(first.artifact_sha256, self.encoder.artifact_sha256)
        self.assertEqual([item.chunk_id for item in first.embeddings], [c.chunk_id for c in chunks])
        for embedding in first.embeddings:
            self._assert_real_vector(embedding.vector)
        by_id = {item.chunk_id: item.vector for item in first.embeddings}
        self.assertEqual(by_id["text"], by_id["mixed"])
        self.assertEqual(by_id["text"], by_id["code-same"])
        self.assertNotEqual(by_id["text"], by_id["code"])
        self.assertNotEqual(by_id["text"], by_id["zh"])

    def test_real_single_chunk_matches_batch_tolerance_and_order_is_stable(self) -> None:
        chunks = [
            Chunk("first", "alpha beta gamma", MediaType.TEXT),
            Chunk("second", "def f(x): return x + 1", MediaType.CODE),
        ]
        batch = self.encoder.encode(chunks)
        singles = [self.encoder.encode([chunk]).embeddings[0].vector for chunk in chunks]
        for embedded, single in zip(batch.embeddings, singles, strict=True):
            for left, right in zip(embedded.vector, single, strict=True):
                self.assertLessEqual(abs(left - right), 1e-5)
        reversed_result = self.encoder.encode(list(reversed(chunks)))
        by_id = {item.chunk_id: item.vector for item in reversed_result.embeddings}
        for embedded in batch.embeddings:
            for left, right in zip(embedded.vector, by_id[embedded.chunk_id], strict=True):
                self.assertLessEqual(abs(left - right), 1e-5)

    def test_real_encoder_rejects_oversize_before_inference_without_truncation(self) -> None:
        oversized = "x " * 40000
        with self.assertRaises(ArtifactError) as context:
            self.encoder.encode([Chunk("long", oversized, MediaType.TEXT)])
        self.assertEqual(context.exception.code, "pretrained_sequence_exceeds_limit")

    def test_real_encoder_runs_existing_structural_smoke_on_synthetic_package(self) -> None:
        from homework_model import PilotPackageResolver, run_encoder_smoke
        from test_development_package import build_development_subset_package

        with tempfile.TemporaryDirectory() as directory:
            root = build_development_subset_package(
                Path(directory),
                rows=[("e1", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-1")],
                file_contents={
                    "sub-f1": b"def rotate_right(values):\n    return values[-1:] + values[:-1]\n",
                    "sub-f2": "旋转数组示例：把最后一个元素移到最前。\n".encode("utf-8"),
                },
            )
            result = run_encoder_smoke(PilotPackageResolver(root), encoder=self.encoder)
        self.assertTrue(result["ok"])
        self.assertEqual(result["files_read"], 2)
        self.assertEqual(result["encoder_artifact_id"], self.encoder.artifact_id)
        self.assertEqual(result["encoder_artifact_sha256"], self.encoder.artifact_sha256)
        self.assertEqual(result["dimension"], 1024)
        self.assertEqual(result["chunks_encoded"], 2)
        self.assertEqual(result["batches"], 1)
        self.assertTrue(all(result["structural_checks"].values()))
        self.assertNotIn("metrics", result)


class PretrainedImportBoundaryTests(unittest.TestCase):
    def test_importing_pretrained_does_not_import_optional_runtime(self) -> None:
        source_dir = Path(__file__).resolve().parents[1] / "src"
        env = os.environ.copy()
        existing = env.get("PYTHONPATH")
        env["PYTHONPATH"] = str(source_dir) + (os.pathsep + existing if existing else "")
        script = (
            "import sys\n"
            "import homework_model\n"
            "import homework_model.pretrained as pretrained\n"
            "assert 'torch' not in sys.modules, 'torch imported at module scope'\n"
            "assert 'transformers' not in sys.modules, 'transformers imported at module scope'\n"
            "assert pretrained.resolve_device.__name__ == 'resolve_device'\n"
        )
        result = subprocess.run(
            [sys.executable, "-c", script],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
