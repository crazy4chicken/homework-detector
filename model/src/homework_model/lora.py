"""Optional offline LoRA fine-tuning arm for the shared pretrained encoder (REQ-044).

The module is deliberately training-only until a real locked-train handoff
exists: it accepts explicit in-memory typed pairs that must belong to the
inner-train partition of a verified train-only ``InnerValidationPartition``.
Calibration, test and inner-validation rows are rejected or excluded before
any fitting. The optional torch/transformers/peft runtime is imported lazily
only when training or adapter loading is invoked; importing ``homework_model``
and all default synthetic paths stays dependency-free.

The trainable arm uses PEFT LoRA over the pinned offline base snapshot. Base
weights remain frozen; only LoRA parameters are optimized with a symmetric
pair-level cosine binary cross-entropy objective on fixed 256-scalar chunks
(overlap 64, chunks batched 16 at a time). A saved adapter is a versioned
encoder artifact with deterministic provenance and is applied identically to
text, code, and mixed content through ``PretrainedEncoder.encode``.
"""

from __future__ import annotations

import hashlib
import json
import math
import random
import re
import tempfile
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, round_f32, sha256_hex
from .dataset import Label, Split
from .errors import ArtifactError, ModelError, SplitLeakageError, TrainingError, ValidationError
from .features import normalize_for_features
from .formal_selection import InnerValidationPartition, SelectionProtocol
from .pretrained import PretrainedEncoder
from .pretrained import (
    _PREPROCESSING,
    _POOLING_NORMALIZATION,
    _require_runtime,
    _snapshot_identity,
    resolve_device,
)
from .smoke import chunk_scalars

__all__ = [
    "LORA_ADAPTER_PROVENANCE_SCHEMA",
    "LORA_ADAPTER_ID_PREFIX",
    "LORA_TRAINING_CONFIG_SCHEMA",
    "LoraEncoder",
    "LoraTrainingConfig",
    "LoraTrainingExample",
    "LoraTrainingResult",
    "load_lora_encoder",
    "train_lora_adapter",
]

LORA_TRAINING_CONFIG_SCHEMA = "homework-model.lora-training-config/1"
LORA_ADAPTER_PROVENANCE_SCHEMA = "homework-model.lora-adapter-provenance/1"
LORA_SHARED_ENCODER_SCHEMA = "homework-model.lora-shared-encoder-artifact/1"
LORA_PROVENANCE_FILENAME = "homework_model_lora_provenance.json"
LORA_ADAPTER_ID_PREFIX = "homework-model-lora-adapter@"
LORA_TRAINING_OBJECTIVE = "symmetric-cosine-bce-v1"
_REQUIRED_PEFT_FILES = ("adapter_config.json", "adapter_model.safetensors")
_CHUNK_SCALARS = 256
_CHUNK_OVERLAP = 64
_CHUNK_BATCH_SIZE = 16
_TARGET_MODULE_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_DEVICE_SELECTORS = ("auto", "cpu", "cuda", "mps")


@dataclass(frozen=True, slots=True)
class LoraTrainingConfig:
    """Preregisterable LoRA training hyperparameters and deterministic settings.

    The defaults are the proposed local configuration recorded in
    ``configs/lora-training-config.json``. They are not evidence of a real
    formal run; a formal M3 run requires maintainer/owner confirmation of the
    preregistered configuration before fitting.
    """

    rank: int = 8
    alpha: float = 16.0
    dropout: float = 0.0
    target_modules: tuple[str, ...] = ("q_proj", "k_proj", "v_proj", "o_proj")
    learning_rate: float = 1e-4
    weight_decay: float = 0.01
    epochs: int = 3
    batch_size: int = 4
    gradient_accumulation_steps: int = 1
    max_grad_norm: float = 1.0
    similarity_scale: float = 10.0
    seed: int = 42
    schema: str = LORA_TRAINING_CONFIG_SCHEMA

    def __post_init__(self) -> None:
        if self.schema != LORA_TRAINING_CONFIG_SCHEMA:
            raise ValidationError("unsupported LoRA training config schema", code="invalid_lora_config")
        if not isinstance(self.rank, int) or isinstance(self.rank, bool) or not 1 <= self.rank <= 1024:
            raise ValidationError("rank must be an integer in [1, 1024]", code="invalid_lora_config")
        if not _finite_number(self.alpha) or float(self.alpha) <= 0:
            raise ValidationError("alpha must be a finite positive number", code="invalid_lora_config")
        if not _finite_number(self.dropout) or not 0.0 <= float(self.dropout) < 1.0:
            raise ValidationError("dropout must be a finite number in [0, 1)", code="invalid_lora_config")
        if (
            isinstance(self.target_modules, (str, bytes, bytearray))
            or not isinstance(self.target_modules, Sequence)
            or not self.target_modules
            or any(
                not isinstance(name, str) or not name or not _TARGET_MODULE_RE.fullmatch(name)
                for name in self.target_modules
            )
            or len(set(self.target_modules)) != len(self.target_modules)
        ):
            raise ValidationError(
                "target_modules must be unique non-empty PEFT module names", code="invalid_lora_config"
            )
        if not _finite_number(self.learning_rate) or float(self.learning_rate) <= 0:
            raise ValidationError("learning_rate must be a finite positive number", code="invalid_lora_config")
        if not _finite_number(self.weight_decay) or float(self.weight_decay) < 0:
            raise ValidationError("weight_decay must be a finite non-negative number", code="invalid_lora_config")
        for name in ("epochs", "batch_size", "gradient_accumulation_steps"):
            value = getattr(self, name)
            if not isinstance(value, int) or isinstance(value, bool) or value < 1:
                raise ValidationError(f"{name} must be a positive integer", code="invalid_lora_config")
        if not _finite_number(self.max_grad_norm) or float(self.max_grad_norm) <= 0:
            raise ValidationError("max_grad_norm must be a finite positive number", code="invalid_lora_config")
        if not _finite_number(self.similarity_scale) or float(self.similarity_scale) <= 0:
            raise ValidationError("similarity_scale must be a finite positive number", code="invalid_lora_config")
        if not isinstance(self.seed, int) or isinstance(self.seed, bool) or self.seed < 0:
            raise ValidationError("seed must be a non-negative integer", code="invalid_lora_config")

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "rank": self.rank,
            "alpha": float(self.alpha),
            "dropout": float(self.dropout),
            "target_modules": list(self.target_modules),
            "learning_rate": float(self.learning_rate),
            "weight_decay": float(self.weight_decay),
            "epochs": self.epochs,
            "batch_size": self.batch_size,
            "gradient_accumulation_steps": self.gradient_accumulation_steps,
            "max_grad_norm": float(self.max_grad_norm),
            "similarity_scale": float(self.similarity_scale),
            "seed": self.seed,
            "optimizer": "AdamW",
            "optimizer_scheduler": "constant",
            "bias": "none",
            "task_type": "FEATURE_EXTRACTION",
            "init_lora_weights": True,
            "torch_dtype": "float32",
            "objective": LORA_TRAINING_OBJECTIVE,
            "chunk_scalars": _CHUNK_SCALARS,
            "chunk_overlap": _CHUNK_OVERLAP,
            "chunk_batch_size": _CHUNK_BATCH_SIZE,
        }

    @classmethod
    def from_dict(cls, data: object) -> LoraTrainingConfig:
        if not isinstance(data, Mapping):
            raise ValidationError("LoRA training config must be an object", code="invalid_lora_config")
        keys = {
            "schema",
            "rank",
            "alpha",
            "dropout",
            "target_modules",
            "learning_rate",
            "weight_decay",
            "epochs",
            "batch_size",
            "gradient_accumulation_steps",
            "max_grad_norm",
            "similarity_scale",
            "seed",
            "optimizer",
            "optimizer_scheduler",
            "bias",
            "task_type",
            "init_lora_weights",
            "torch_dtype",
            "objective",
            "chunk_scalars",
            "chunk_overlap",
            "chunk_batch_size",
        }
        if set(data) != keys:
            raise ValidationError("LoRA training config fields are missing or unknown", code="invalid_lora_config")
        target_modules = data["target_modules"]
        if isinstance(target_modules, list):
            target_modules = tuple(target_modules)
        fixed = {
            "optimizer": "AdamW",
            "optimizer_scheduler": "constant",
            "bias": "none",
            "task_type": "FEATURE_EXTRACTION",
            "init_lora_weights": True,
            "torch_dtype": "float32",
            "objective": LORA_TRAINING_OBJECTIVE,
            "chunk_scalars": _CHUNK_SCALARS,
            "chunk_overlap": _CHUNK_OVERLAP,
            "chunk_batch_size": _CHUNK_BATCH_SIZE,
        }
        if any(data[field] != expected for field, expected in fixed.items()):
            raise ValidationError("LoRA training config fixed settings do not match this runtime", code="invalid_lora_config")
        try:
            return cls(
                schema=data["schema"],
                rank=data["rank"],
                alpha=data["alpha"],
                dropout=data["dropout"],
                target_modules=target_modules,
                learning_rate=data["learning_rate"],
                weight_decay=data["weight_decay"],
                epochs=data["epochs"],
                batch_size=data["batch_size"],
                gradient_accumulation_steps=data["gradient_accumulation_steps"],
                max_grad_norm=data["max_grad_norm"],
                similarity_scale=data["similarity_scale"],
                seed=data["seed"],
            )
        except (KeyError, TypeError, ValueError) as exc:
            raise ValidationError("LoRA training config has invalid field values", code="invalid_lora_config") from exc


def _finite_number(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value))


@dataclass(frozen=True, slots=True)
class LoraTrainingExample:
    """One explicit in-memory pair offered to the LoRA trainer."""

    example_id: str
    left_text: str
    right_text: str
    label: Label
    split: Split
    component_id: str
    synthetic: bool = False

    def __post_init__(self) -> None:
        if not isinstance(self.example_id, str) or not self.example_id.strip():
            raise ValidationError("training example_id must be a non-empty string", code="invalid_training_example")
        if not isinstance(self.left_text, str) or not isinstance(self.right_text, str):
            raise ValidationError("training pair texts must be strings", code="invalid_training_example")
        if not isinstance(self.label, Label):
            raise ValidationError("training label must be a Label", code="invalid_training_example")
        if not isinstance(self.split, Split):
            raise ValidationError("training split must be a Split", code="invalid_training_example")
        if not isinstance(self.component_id, str) or not self.component_id.strip():
            raise ValidationError("training component_id must be a non-empty string", code="invalid_training_example")
        if not isinstance(self.synthetic, bool):
            raise ValidationError("training synthetic flag must be boolean", code="invalid_training_example")


@dataclass(frozen=True, slots=True)
class LoraTrainingResult:
    """Result of one local LoRA optimization run (structural or future formal)."""

    encoder: Any
    adapter_id: str
    adapter_sha256: str
    encoder_artifact_id: str
    encoder_artifact_sha256: str
    training_data_sha256: str
    included_example_ids: tuple[str, ...]
    exclusions: Mapping[str, tuple[str, ...]]
    counts: Mapping[str, int]
    compute_cost: Mapping[str, Any]
    epoch_mean_losses: tuple[float, ...]
    adapter_dir: Path | None


@dataclass(frozen=True, slots=True)
class _PreparedPair:
    example_id: str
    label: float
    left_chunks: tuple[str, ...]
    right_chunks: tuple[str, ...]


def _prepare_pairs(
    examples: Sequence[LoraTrainingExample],
    partition: InnerValidationPartition,
    protocol: SelectionProtocol,
) -> tuple[list[_PreparedPair], dict[str, tuple[str, ...]], dict[str, int], dict[str, Any]]:
    if not isinstance(partition, InnerValidationPartition):
        raise ValidationError("partition must be an InnerValidationPartition", code="invalid_training_partition")
    if not isinstance(protocol, SelectionProtocol):
        raise ValidationError("protocol must be a SelectionProtocol", code="invalid_selection_protocol")
    if partition.protocol_sha256 != protocol.protocol_sha256:
        raise ValidationError(
            "inner-validation partition does not match the selected protocol", code="invalid_training_partition"
        )
    train_ids = set(partition.inner_train_example_ids)
    validation_ids = set(partition.inner_validation_example_ids)
    train_components = set(partition.inner_train_component_ids)
    validation_components = set(partition.inner_validation_component_ids)
    if (
        train_ids & validation_ids
        or train_components & validation_components
        or any(not isinstance(item, str) or not item for item in (*train_ids, *validation_ids))
        or partition.protocol_sha256 != SelectionProtocol().protocol_sha256
    ):
        raise ValidationError("inner-validation partition is not component-disjoint", code="invalid_training_partition")
    if isinstance(examples, (str, bytes, bytearray)) or not isinstance(examples, Sequence):
        raise ValidationError("examples must be a sequence of LoraTrainingExample", code="invalid_training_input")

    seen: set[str] = set()
    prepared: list[_PreparedPair] = []
    exclusions: dict[str, tuple[str, ...]] = {"uncertain": (), "invalid_missing_text": ()}
    invalid_missing: list[str] = []
    uncertain: list[str] = []
    counts: dict[str, int] = {
        "included": 0,
        "positive": 0,
        "negative": 0,
        "synthetic_included": 0,
        "excluded_uncertain": 0,
        "excluded_missing_text": 0,
    }
    rows: list[tuple[LoraTrainingExample, _PreparedPair | None]] = []
    for example in examples:
        if not isinstance(example, LoraTrainingExample):
            raise ValidationError("examples must contain LoraTrainingExample records", code="invalid_training_input")
        if example.example_id in seen:
            raise ValidationError("duplicate train example_id", code="duplicate_example_id")
        seen.add(example.example_id)
        if example.split != Split.TRAIN:
            raise SplitLeakageError(
                "LoRA training accepts locked train rows only", code="split_lock_violation"
            )
        if example.example_id in validation_ids or example.component_id in validation_components:
            raise SplitLeakageError(
                "LoRA training receives only inner-train rows, never inner validation",
                code="inner_validation_leakage",
            )
        if example.component_id not in train_components:
            raise ValidationError(
                "training row is not in the locked inner-train partition",
                code="row_not_in_locked_inner_train",
            )
        if example.label == Label.UNCERTAIN:
            uncertain.append(example.example_id)
            continue
        if example.example_id not in train_ids:
            raise ValidationError(
                "training row is not in the locked inner-train partition",
                code="row_not_in_locked_inner_train",
            )
        left_normalized = normalize_for_features(example.left_text)
        right_normalized = normalize_for_features(example.right_text)
        left_chunks = tuple(chunk_scalars(left_normalized)) if left_normalized else ()
        right_chunks = tuple(chunk_scalars(right_normalized)) if right_normalized else ()
        if not left_chunks or not right_chunks or not all(left_chunks) or not all(right_chunks):
            invalid_missing.append(example.example_id)
            continue
        pair = _PreparedPair(
            example_id=example.example_id,
            label=1.0 if example.label == Label.COPYING_POSITIVE else 0.0,
            left_chunks=left_chunks,
            right_chunks=right_chunks,
        )
        rows.append((example, pair))
        if example.synthetic:
            counts["synthetic_included"] += 1
    rows.sort(key=lambda item: item[0].example_id)
    for example, pair in rows:
        assert pair is not None
        prepared.append(pair)
        counts["included"] += 1
        counts["positive" if pair.label == 1.0 else "negative"] += 1
    exclusions["uncertain"] = tuple(sorted(uncertain))
    exclusions["invalid_missing_text"] = tuple(sorted(invalid_missing))
    counts["excluded_uncertain"] = len(uncertain)
    counts["excluded_missing_text"] = len(invalid_missing)
    if not prepared or counts["positive"] == 0 or counts["negative"] == 0:
        raise TrainingError(
            "LoRA training requires at least one included positive and one included negative inner-train pair",
            code="empty_lora_training_set",
        )
    training_records = [
        {
            "example_id": example.example_id,
            "component_id": example.component_id,
            "label": example.label.value,
            "synthetic": example.synthetic,
            "left_normalized_sha256": sha256_hex("\n".join(chunk for chunk in pair.left_chunks).encode("utf-8")),
            "right_normalized_sha256": sha256_hex("\n".join(chunk for chunk in pair.right_chunks).encode("utf-8")),
        }
        for example, pair in rows
        if pair is not None
    ]
    data_summary = {
        "schema": "homework-model.lora-training-data/1",
        "protocol_sha256": protocol.protocol_sha256,
        "partition_sha256": partition.partition_sha256,
        "included_example_ids": [example.example_id for example, _ in rows],
        "records": training_records,
    }
    digest = sha256_hex(canonical_json(data_summary))
    summary = {
        "digest": digest,
        "counts": counts,
        "included_example_ids": tuple(example.example_id for example, _ in rows),
        "exclusions": exclusions,
        "partition_sha256": partition.partition_sha256,
        "protocol_sha256": protocol.protocol_sha256,
    }
    return prepared, exclusions, counts, summary


def _validate_device_selector(device: object) -> str:
    if not isinstance(device, str) or device not in _DEVICE_SELECTORS:
        raise ValidationError("device must be auto, cpu, cuda, or mps", code="invalid_lora_device")
    return device


def _resolve_lora_device(torch: Any, device: str, *, error_type: type[ModelError]) -> str:
    selector = _validate_device_selector(device)
    try:
        resolved = resolve_device(torch, selector)
    except Exception as exc:
        raise error_type(
            f"requested device {selector!r} is unavailable", code="lora_device_unavailable"
        ) from exc
    if resolved not in ("cpu", "cuda", "mps"):
        raise error_type("resolved device is not supported", code="lora_device_unavailable")
    return resolved


def _seed_torch(torch: Any, seed: int, device: str) -> None:
    torch.manual_seed(seed)
    if device == "cuda" and torch.cuda.is_available():  # pragma: no cover - accelerator dependent
        torch.cuda.manual_seed_all(seed)
    elif device == "mps":  # pragma: no cover - accelerator dependent
        mps = getattr(torch, "mps", None)
        if mps is not None and hasattr(mps, "manual_seed"):
            mps.manual_seed(seed)


def _set_deterministic(torch: Any) -> None:
    try:
        torch.use_deterministic_algorithms(True)
    except Exception:  # pragma: no cover - older/limited runtime
        pass


def _build_peft_config(peft: Any, config: LoraTrainingConfig) -> Any:
    return peft.LoraConfig(
        task_type=peft.TaskType.FEATURE_EXTRACTION,
        r=config.rank,
        lora_alpha=config.alpha,
        lora_dropout=config.dropout,
        target_modules=list(config.target_modules),
        bias="none",
        init_lora_weights=True,
    )


def _last_token_hidden(
    peft_model: Any, torch: Any, tokenizer: Any, chunks: Sequence[str], device: str
) -> Any:
    """Run the wrapped local feature-extraction model over already-normalized chunks."""
    encoded = tokenizer(list(chunks), padding=True, truncation=False, return_tensors="pt")
    encoded = {name: tensor.to(device) for name, tensor in encoded.items()}
    output = peft_model(**encoded)
    hidden = output.last_hidden_state
    mask = encoded["attention_mask"]
    if bool((mask[:, -1] == 1).all()):
        pooled = hidden[:, -1].to(torch.float32)
    else:
        lengths = mask.sum(dim=1) - 1
        indices = torch.arange(hidden.shape[0], device=hidden.device)
        pooled = hidden[indices, lengths].to(torch.float32)
    return torch.nn.functional.normalize(pooled, p=2, dim=1)


def _encode_side_chunks(
    peft_model: Any,
    torch: Any,
    tokenizer: Any,
    chunks: Sequence[str],
    *,
    with_grad: bool,
    device: str,
) -> Any:
    """Encode one side's chunks through the same shared per-chunk encoder path."""
    vectors = []
    for start in range(0, len(chunks), _CHUNK_BATCH_SIZE):
        batch = chunks[start : start + _CHUNK_BATCH_SIZE]
        if with_grad:
            vectors.append(_last_token_hidden(peft_model, torch, tokenizer, batch, device))
        else:
            with torch.no_grad():
                vectors.append(_last_token_hidden(peft_model, torch, tokenizer, batch, device))
    return torch.cat(vectors, dim=0)


def _canonical_adapter_files(adapter_dir: Path) -> dict[str, bytes]:
    config_raw = (adapter_dir / "adapter_config.json").read_bytes()
    weights_raw = (adapter_dir / "adapter_model.safetensors").read_bytes()
    return {"adapter_config.json": config_raw, "adapter_model.safetensors": weights_raw}


def _hash_adapter_files(files: Mapping[str, bytes]) -> tuple[str, str, dict[str, str]]:
    """Return (adapter_id, adapter_sha256, per-file digests) over canonical PEFT files only."""
    file_sha = {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}
    body = {
        "schema": "homework-model.lora-adapter-files/1",
        "files": [{"name": name, "sha256": file_sha[name], "bytes": len(data)} for name, data in sorted(files.items())],
    }
    adapter_sha = sha256_hex(canonical_json(body))
    adapter_id = LORA_ADAPTER_ID_PREFIX + adapter_sha
    return adapter_id, adapter_sha, file_sha


def _composed_encoder_identity(
    *,
    base_artifact_id: str,
    base_artifact_sha256: str,
    adapter_id: str,
    adapter_sha256: str,
    config_sha256: str,
    training_data_sha256: str,
) -> tuple[str, str]:
    body = {
        "schema": LORA_SHARED_ENCODER_SCHEMA,
        "base_encoder_artifact_id": base_artifact_id,
        "base_encoder_artifact_sha256": base_artifact_sha256,
        "adapter_artifact_id": adapter_id,
        "adapter_artifact_sha256": adapter_sha256,
        "training_config_sha256": config_sha256,
        "training_data_sha256": training_data_sha256,
        "pooling": _POOLING_NORMALIZATION,
        "preprocessing": _PREPROCESSING,
    }
    return base_artifact_id + "+" + adapter_id, sha256_hex(canonical_json(body))


def _train_pairs(
    peft_model: Any,
    torch: Any,
    tokenizer: Any,
    pairs: Sequence[_PreparedPair],
    config: LoraTrainingConfig,
    device: str,
) -> tuple[list[float], dict[str, Any]]:
    trainable = [parameter for parameter in peft_model.parameters() if parameter.requires_grad]
    optimizer = torch.optim.AdamW(trainable, lr=config.learning_rate, weight_decay=config.weight_decay)
    epoch_losses: list[float] = []
    steps = 0
    for epoch in range(config.epochs):
        peft_model.train()
        order = list(range(len(pairs)))
        random.Random(config.seed + epoch).shuffle(order)
        running_loss = 0.0
        for begin in range(0, len(order), config.batch_size):
            batch_indices = order[begin : begin + config.batch_size]
            optimizer.zero_grad()
            batch_loss = 0.0
            for offset in range(0, len(batch_indices), config.gradient_accumulation_steps):
                subgroup = batch_indices[offset : offset + config.gradient_accumulation_steps]
                accumulated_loss = None
                for pair_index in subgroup:
                    pair = pairs[pair_index]
                    left_vectors = _encode_side_chunks(
                        peft_model, torch, tokenizer, pair.left_chunks, with_grad=True, device=device
                    )
                    right_vectors = _encode_side_chunks(
                        peft_model, torch, tokenizer, pair.right_chunks, with_grad=True, device=device
                    )
                    similarity = (left_vectors @ right_vectors.transpose(0, 1)).max()
                    target = torch.tensor(pair.label, dtype=torch.float32, device=similarity.device)
                    pair_loss = torch.nn.functional.binary_cross_entropy_with_logits(
                        config.similarity_scale * similarity, target
                    )
                    if not bool(torch.isfinite(pair_loss).all()):
                        raise TrainingError(
                            "LoRA training produced a non-finite loss", code="non_finite_lora_loss"
                        )
                    accumulated_loss = pair_loss if accumulated_loss is None else accumulated_loss + pair_loss
                assert accumulated_loss is not None
                (accumulated_loss / len(batch_indices)).backward()
                batch_loss += float(accumulated_loss.detach().item())
            torch.nn.utils.clip_grad_norm_(trainable, config.max_grad_norm)
            for parameter in trainable:
                if parameter.grad is not None and not bool(torch.isfinite(parameter.grad).all()):
                    raise TrainingError("LoRA training produced non-finite gradients", code="non_finite_lora_gradient")
            optimizer.step()
            steps += 1
            running_loss += batch_loss
        epoch_losses.append(running_loss / max(1, len(pairs)))
    return epoch_losses, {"optimizer_steps": steps, "epochs": config.epochs}


def _require_lora_runtime() -> tuple[Any, Any, Any]:
    torch, transformers = _require_runtime()
    try:
        import peft
    except ImportError as exc:
        raise ArtifactError(
            "LoRA runtime is unavailable; install the optional lora dependencies",
            code="lora_runtime_unavailable",
        ) from exc
    return torch, transformers, peft


def _canonicalize_adapter_config(raw: bytes) -> tuple[bytes, dict[str, Any]]:
    try:
        parsed = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("PEFT adapter configuration is not valid JSON", code="invalid_lora_adapter") from exc
    if not isinstance(parsed, dict):
        raise ArtifactError("PEFT adapter configuration must be an object", code="invalid_lora_adapter")
    modules = parsed.get("target_modules")
    if not isinstance(modules, list) or any(not isinstance(name, str) for name in modules):
        raise ArtifactError("PEFT adapter target_modules must be a list of names", code="invalid_lora_adapter")
    normalized = dict(parsed)
    normalized["target_modules"] = sorted(modules)
    return canonical_json(normalized), normalized


class LoraEncoder(PretrainedEncoder):
    """Versioned shared encoder: pinned offline base snapshot plus trained adapter.

    ``artifact_id`` and ``artifact_sha256`` compose the frozen base encoder
    identity with the adapter identity and training provenance. The base
    identity and adapter identity remain separately available for selection
    and inference-cost records. ``encode`` is inherited unchanged and applies
    the adapter to every content type in both pair directions.
    """

    def __init__(
        self,
        *,
        tokenizer: Any,
        peft_model: Any,
        dimension: int,
        max_tokens: int | None,
        adapter_artifact_id: str,
        adapter_sha256: str,
        provenance: Mapping[str, Any],
        device: str = "cpu",
    ) -> None:
        super().__init__(
            tokenizer=tokenizer,
            model=peft_model,
            artifact_id=str(provenance["encoder_artifact_id"]),
            artifact_sha256=str(provenance["encoder_artifact_sha256"]),
            dimension=dimension,
            pooling=_POOLING_NORMALIZATION,
            max_tokens=max_tokens,
            provenance=provenance,
            torch_dtype="float32",
            device=device,
        )
        self._adapter_artifact_id = adapter_artifact_id
        self._adapter_sha256 = adapter_sha256

    @property
    def base_artifact_id(self) -> str:
        return str(self.provenance["base_encoder_artifact_id"])

    @property
    def base_artifact_sha256(self) -> str:
        return str(self.provenance["base_encoder_artifact_sha256"])

    @property
    def adapter_artifact_id(self) -> str:
        return self._adapter_artifact_id

    @property
    def adapter_sha256(self) -> str:
        return self._adapter_sha256


def _write_frozen_adapter(
    target: Path | None,
    files: Mapping[str, bytes],
    provenance_bytes: bytes,
) -> Path | None:
    if target is None:
        return None
    if target.exists():
        raise ArtifactError("frozen adapter destination already exists", code="adapter_destination_exists")
    target.parent.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix=".lora-adapter-", dir=str(target.parent)))
    try:
        for name, data in files.items():
            (staging / name).write_bytes(data)
        (staging / LORA_PROVENANCE_FILENAME).write_bytes(provenance_bytes)
        staging.rename(target)
    except Exception:
        if staging.exists():
            for item in staging.iterdir():
                item.unlink()
            staging.rmdir()
        raise
    return target


def train_lora_adapter(
    snapshot: str | Path,
    examples: Sequence[LoraTrainingExample],
    partition: InnerValidationPartition,
    *,
    config: LoraTrainingConfig | None = None,
    protocol: SelectionProtocol | None = None,
    adapter_dir: str | Path | None = None,
    model_id: str | None = None,
    revision: str | None = None,
    expected_base_sha256: str | None = None,
    device: str = "auto",
) -> LoraTrainingResult:
    """Train a PEFT LoRA arm on explicit inner-train pairs and freeze provenance.

    Only typed train rows that belong to the inner-train partition are fitted.
    Base weights stay frozen. The returned encoder is ready for structural
    smoke checks; on real data a formal run also requires the maintainer's
    preregistered hyperparameters, B's locked handoff, and the matched
    frozen-base control under the same protocol.
    """
    cfg = config if config is not None else LoraTrainingConfig()
    if not isinstance(cfg, LoraTrainingConfig):
        raise ValidationError("config must be a LoraTrainingConfig", code="invalid_lora_config")
    proto = protocol if protocol is not None else SelectionProtocol()
    prepared, exclusions, counts, data_summary = _prepare_pairs(examples, partition, proto)
    _validate_device_selector(device)
    if adapter_dir is not None and Path(adapter_dir).exists():
        raise ArtifactError("frozen adapter destination already exists", code="adapter_destination_exists")
    torch, transformers, peft = _require_lora_runtime()
    root = Path(snapshot)
    if not root.is_dir():
        raise ArtifactError("pretrained snapshot directory is missing", code="missing_pretrained_file")
    identity = _snapshot_identity(root, model_id=model_id, revision=revision)
    if expected_base_sha256 is not None and expected_base_sha256 != identity.artifact_sha256:
        raise ArtifactError("pretrained encoder artifact digest does not match", code="artifact_hash_mismatch")
    resolved_device = _resolve_lora_device(torch, device, error_type=TrainingError)
    try:
        tokenizer = transformers.AutoTokenizer.from_pretrained(
            str(root), local_files_only=True, padding_side="left"
        )
        base_model = transformers.AutoModel.from_pretrained(
            str(root), local_files_only=True, dtype=torch.float32
        )
    except Exception as exc:
        raise ArtifactError("pretrained snapshot could not be loaded offline", code="pretrained_load_failed") from exc
    _seed_torch(torch, cfg.seed, resolved_device)
    _set_deterministic(torch)
    try:
        lora_config = _build_peft_config(peft, cfg)
        peft_model = peft.get_peft_model(base_model, lora_config)
    except Exception as exc:
        raise TrainingError(
            "LoRA target modules could not be attached to the base model", code="lora_attach_failed"
        ) from exc
    try:
        peft_model.to(resolved_device)
    except Exception as exc:
        raise TrainingError(
            "LoRA model could not be placed on the resolved device", code="lora_device_unavailable"
        ) from exc
    trainable = [(name, parameter) for name, parameter in peft_model.named_parameters() if parameter.requires_grad]
    if not trainable or any("lora_" not in name for name, _ in trainable):
        raise TrainingError("only LoRA parameters may be trainable", code="lora_frozen_base_violation")
    if any(parameter.requires_grad for name, parameter in peft_model.named_parameters() if "lora_" not in name):
        raise TrainingError("base model weights must remain frozen", code="lora_frozen_base_violation")
    wall_start = time.perf_counter()
    try:
        epoch_losses, step_info = _train_pairs(peft_model, torch, tokenizer, prepared, cfg, resolved_device)
    except TrainingError:
        raise
    except Exception as exc:
        raise TrainingError("LoRA optimization failed", code="lora_training_failed") from exc
    training_wall_seconds = time.perf_counter() - wall_start
    peft_model.eval()
    peft_model.requires_grad_(False)
    config_sha = sha256_hex(canonical_json(cfg.to_dict()))
    with tempfile.TemporaryDirectory(prefix="homework-lora-") as temporary:
        staging = Path(temporary)
        try:
            peft_model.save_pretrained(str(staging), safe_serialization=True)
        except Exception as exc:
            raise TrainingError("trained adapter could not be serialized", code="lora_save_failed") from exc
        raw_files: dict[str, bytes] = {}
        for name in _REQUIRED_PEFT_FILES:
            raw_files[name] = (staging / name).read_bytes()
        canonical_config, normalized_config = _canonicalize_adapter_config(raw_files["adapter_config.json"])
        expected_adapter = {
            "peft_type": "LORA",
            "task_type": "FEATURE_EXTRACTION",
            "r": cfg.rank,
            "lora_alpha": float(cfg.alpha),
            "lora_dropout": float(cfg.dropout),
            "target_modules": sorted(cfg.target_modules),
            "bias": "none",
        }
        if any(normalized_config.get(key) != value for key, value in expected_adapter.items()):
            raise TrainingError("saved PEFT adapter configuration differs from the training config", code="lora_config_mismatch")
        canonical_files = {"adapter_config.json": canonical_config, "adapter_model.safetensors": raw_files["adapter_model.safetensors"]}
    adapter_id, adapter_sha, adapter_file_sha = _hash_adapter_files(canonical_files)
    encoder_id, encoder_sha = _composed_encoder_identity(
        base_artifact_id=identity.artifact_id,
        base_artifact_sha256=identity.artifact_sha256,
        adapter_id=adapter_id,
        adapter_sha256=adapter_sha,
        config_sha256=config_sha,
        training_data_sha256=str(data_summary["digest"]),
    )
    trainable_parameters = sum(parameter.numel() for _, parameter in trainable)
    total_parameters = sum(parameter.numel() for _, parameter in peft_model.named_parameters())
    compute_cost = {
        "training_wall_seconds": round(training_wall_seconds, 6),
        "optimizer_steps": step_info["optimizer_steps"],
        "epochs": step_info["epochs"],
        "trainable_parameters": trainable_parameters,
        "total_parameters": total_parameters,
        "device": resolved_device,
        "precision": "float32",
        "torch_version": str(torch.__version__),
        "transformers_version": str(transformers.__version__),
        "peft_version": str(peft.__version__),
    }
    provenance_body: dict[str, Any] = {
        "schema": LORA_ADAPTER_PROVENANCE_SCHEMA,
        "encoder_artifact_id": encoder_id,
        "encoder_artifact_sha256": encoder_sha,
        "base_encoder_artifact_id": identity.artifact_id,
        "base_encoder_artifact_sha256": identity.artifact_sha256,
        "base_snapshot_revision": revision,
        "base_snapshot_sha256": identity.provenance["snapshot_sha256"],
        "base_file_sha256": identity.provenance["file_sha256"],
        "base_model_type": identity.provenance["model_type"],
        "base_architectures": identity.provenance["architectures"],
        "tokenizer": {"padding_side": "left", "max_tokens": identity.max_tokens},
        "pooling": _POOLING_NORMALIZATION,
        "preprocessing": _PREPROCESSING,
        "adapter_artifact_id": adapter_id,
        "adapter_sha256": adapter_sha,
        "adapter_files_sha256": adapter_file_sha,
        "adapter_schema": "homework-model.lora-adapter-files/1",
        "peft_adapter_config": {key: normalized_config[key] for key in sorted(normalized_config)},
        "training_config": cfg.to_dict(),
        "training_config_sha256": config_sha,
        "training_data_sha256": data_summary["digest"],
        "training_partition_sha256": partition.partition_sha256,
        "training_protocol_sha256": proto.protocol_sha256,
        "included_example_ids": data_summary["included_example_ids"],
        "exclusions": {reason: exclusions[reason] for reason in sorted(exclusions)},
        "counts": dict(counts),
        "optimizer_steps": step_info["optimizer_steps"],
        "epochs": step_info["epochs"],
        "epoch_mean_losses": tuple(round_f32(loss) for loss in epoch_losses),
        "trainable_parameters": trainable_parameters,
        "total_parameters": total_parameters,
        # Wall-clock observations stay in the returned result; the frozen
        # provenance keeps only deterministic training-summary fields.
        "training_summary": {
            key: value for key, value in compute_cost.items() if key != "training_wall_seconds"
        },
    }
    provenance_bytes = canonical_json(provenance_body)
    saved_dir = _write_frozen_adapter(Path(adapter_dir) if adapter_dir is not None else None, canonical_files, provenance_bytes)
    encoder = LoraEncoder(
        tokenizer=tokenizer,
        peft_model=peft_model,
        dimension=identity.dimension,
        max_tokens=identity.max_tokens,
        adapter_artifact_id=adapter_id,
        adapter_sha256=adapter_sha,
        provenance=provenance_body,
        device=resolved_device,
    )
    return LoraTrainingResult(
        encoder=encoder,
        adapter_id=adapter_id,
        adapter_sha256=adapter_sha,
        encoder_artifact_id=encoder_id,
        encoder_artifact_sha256=encoder_sha,
        training_data_sha256=str(data_summary["digest"]),
        included_example_ids=data_summary["included_example_ids"],
        exclusions=exclusions,
        counts=counts,
        compute_cost=compute_cost,
        epoch_mean_losses=tuple(epoch_losses),
        adapter_dir=saved_dir,
    )


def load_lora_encoder(
    snapshot: str | Path,
    adapter_dir: str | Path,
    *,
    expected_adapter_sha256: str | None = None,
    expected_encoder_sha256: str | None = None,
    model_id: str | None = None,
    revision: str | None = None,
    device: str = "auto",
) -> LoraEncoder:
    """Load a frozen local LoRA adapter over its pinned offline base snapshot."""
    _validate_device_selector(device)
    torch, transformers, peft = _require_lora_runtime()
    root = Path(snapshot)
    if not root.is_dir():
        raise ArtifactError("pretrained snapshot directory is missing", code="missing_pretrained_file")
    directory = Path(adapter_dir)
    if not directory.is_dir():
        raise ArtifactError("LoRA adapter directory is missing", code="missing_lora_adapter")
    allowed = {*_REQUIRED_PEFT_FILES, LORA_PROVENANCE_FILENAME}
    entries = {entry.name for entry in directory.iterdir()}
    if entries != allowed or any((directory / name).is_symlink() or not (directory / name).is_file() for name in allowed):
        raise ArtifactError("LoRA adapter directory does not contain the exact frozen artifact files", code="invalid_lora_adapter")
    canonical_files = {name: (directory / name).read_bytes() for name in _REQUIRED_PEFT_FILES}
    adapter_id, adapter_sha, adapter_file_sha = _hash_adapter_files(canonical_files)
    if expected_adapter_sha256 is not None and expected_adapter_sha256 != adapter_sha:
        raise ArtifactError("LoRA adapter digest does not match", code="artifact_hash_mismatch")
    try:
        provenance = json.loads((directory / LORA_PROVENANCE_FILENAME).read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("LoRA provenance is not valid JSON", code="invalid_lora_provenance") from exc
    if not isinstance(provenance, dict) or provenance.get("schema") != LORA_ADAPTER_PROVENANCE_SCHEMA:
        raise ArtifactError("LoRA provenance has an unsupported schema", code="invalid_lora_provenance")
    identity = _snapshot_identity(root, model_id=model_id, revision=revision)
    if (
        provenance.get("base_encoder_artifact_id") != identity.artifact_id
        or provenance.get("base_encoder_artifact_sha256") != identity.artifact_sha256
        or provenance.get("base_file_sha256") != identity.provenance["file_sha256"]
        or provenance.get("base_snapshot_revision") != revision
    ):
        raise ArtifactError("LoRA provenance does not match the base snapshot identity", code="lora_base_mismatch")
    if provenance.get("adapter_artifact_id") != adapter_id or provenance.get("adapter_sha256") != adapter_sha or provenance.get("adapter_files_sha256") != adapter_file_sha:
        raise ArtifactError("LoRA provenance does not match the adapter files", code="artifact_hash_mismatch")
    normalize_config = provenance.get("peft_adapter_config")
    canonical_config, normalized_config = _canonicalize_adapter_config(canonical_files["adapter_config.json"])
    if canonical_config != canonical_files["adapter_config.json"] or normalized_config != normalize_config:
        raise ArtifactError("LoRA adapter configuration is not the frozen canonical configuration", code="invalid_lora_adapter")
    try:
        training_config = LoraTrainingConfig.from_dict(provenance.get("training_config"))
    except ValidationError as exc:
        raise ArtifactError("LoRA provenance training config is invalid", code="invalid_lora_provenance") from exc
    expected_adapter_config = {
        "peft_type": "LORA",
        "task_type": "FEATURE_EXTRACTION",
        "r": training_config.rank,
        "lora_alpha": float(training_config.alpha),
        "lora_dropout": float(training_config.dropout),
        "target_modules": sorted(training_config.target_modules),
        "bias": "none",
    }
    if any(normalized_config.get(key) != value for key, value in expected_adapter_config.items()):
        raise ArtifactError("LoRA adapter configuration differs from the training provenance", code="lora_config_mismatch")
    config_sha = sha256_hex(canonical_json(training_config.to_dict()))
    if provenance.get("training_config_sha256") != config_sha:
        raise ArtifactError("LoRA training config digest mismatch", code="invalid_lora_provenance")
    encoder_id, encoder_sha = _composed_encoder_identity(
        base_artifact_id=identity.artifact_id,
        base_artifact_sha256=identity.artifact_sha256,
        adapter_id=adapter_id,
        adapter_sha256=adapter_sha,
        config_sha256=config_sha,
        training_data_sha256=str(provenance.get("training_data_sha256")),
    )
    if provenance.get("encoder_artifact_id") != encoder_id or provenance.get("encoder_artifact_sha256") != encoder_sha:
        raise ArtifactError("LoRA composed encoder provenance digest mismatch", code="invalid_lora_provenance")
    if expected_encoder_sha256 is not None and expected_encoder_sha256 != encoder_sha:
        raise ArtifactError("LoRA composed encoder digest does not match", code="artifact_hash_mismatch")
    # Re-serialize provenance canonically to reject edits that still parse as JSON.
    if canonical_json(provenance) != (directory / LORA_PROVENANCE_FILENAME).read_bytes():
        raise ArtifactError("LoRA provenance file is not canonical frozen JSON", code="invalid_lora_provenance")
    resolved_device = _resolve_lora_device(torch, device, error_type=ArtifactError)
    try:
        tokenizer = transformers.AutoTokenizer.from_pretrained(str(root), local_files_only=True, padding_side="left")
        base_model = transformers.AutoModel.from_pretrained(str(root), local_files_only=True, dtype=torch.float32)
        peft_model = peft.PeftModel.from_pretrained(
            base_model,
            str(directory),
            adapter_name="default",
            is_trainable=False,
            local_files_only=True,
        )
        peft_model.eval()
        peft_model.requires_grad_(False)
    except Exception as exc:
        raise ArtifactError("LoRA adapter could not be loaded offline", code="lora_adapter_load_failed") from exc
    try:
        peft_model.to(resolved_device)
    except Exception as exc:
        raise ArtifactError(
            "LoRA adapter could not be placed on the resolved device", code="lora_device_unavailable"
        ) from exc
    return LoraEncoder(
        tokenizer=tokenizer,
        peft_model=peft_model,
        dimension=identity.dimension,
        max_tokens=identity.max_tokens,
        adapter_artifact_id=adapter_id,
        adapter_sha256=adapter_sha,
        provenance=provenance,
        device=resolved_device,
    )
