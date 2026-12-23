"""Offline shared pretrained neural encoder adapter (REQ-017, REQ-018).

The optional ML runtime is loaded only when a pretrained encoder is opened or
used; importing ``homework_model`` and all synthetic structural paths keep
their dependency-free behavior. A snapshot directory must contain the pinned
model weights, tokenizer and pooling metadata. Every chunk, irrespective of
media type, uses the same tokenizer, weights and pooling path.
"""

from __future__ import annotations

import hashlib
import json
import math
import threading
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import round_f32, sha256_hex
from .boundary import Chunk, Embedding, EncodingResult, MediaType
from .errors import ArtifactError, ValidationError

__all__ = [
    "PRETRAINED_ENCODER_SCHEMA",
    "PretrainedEncoder",
    "load_pretrained_encoder",
    "resolve_device",
]

PRETRAINED_ENCODER_SCHEMA = "homework-model.pretrained-encoder-artifact/1"
_REQUIRED_SNAPSHOT_FILES = (
    "config.json",
    "config_sentence_transformers.json",
    "modules.json",
    "1_Pooling/config.json",
    "model.safetensors",
    "tokenizer.json",
    "tokenizer_config.json",
    "vocab.json",
    "merges.txt",
)
_POOLING_NORMALIZATION = "l2-normalized-last-token-left-padding-v1"
_PREPROCESSING = "frozen-nfkc-casefold-whitespace-v1-no-instruction"
_DEVICE_SELECTORS = ("auto", "cpu", "cuda", "mps")
_RESOLVED_DEVICES = ("cpu", "cuda", "mps")


def resolve_device(torch: Any, device: str = "auto") -> str:
    """Resolve a device selector using runtime availability only.

    ``auto`` selects CUDA (including ROCm builds exposing the CUDA device
    API), then Apple MPS, then CPU. Explicit ``cpu``, ``cuda``, and ``mps``
    are validated against the same runtime. Invalid selectors and unavailable
    explicit devices raise ``ValueError`` for translation at the caller's
    typed boundary, with no retry or fallback.
    """
    if not isinstance(device, str) or device not in _DEVICE_SELECTORS:
        raise ValueError("device selector must be one of auto, cpu, cuda, mps")
    if device == "cpu":
        return "cpu"
    if device in ("auto", "cuda"):
        try:
            cuda_available = bool(torch.cuda.is_available())
        except Exception as exc:
            raise ValueError("could not determine CUDA device availability") from exc
        if cuda_available:
            return "cuda"
        if device == "cuda":
            raise ValueError("requested CUDA device is unavailable")
    if device in ("auto", "mps"):
        backends = getattr(torch, "backends", None)
        mps = getattr(backends, "mps", None)
        try:
            mps_available = bool(mps is not None and mps.is_available())
        except Exception as exc:
            raise ValueError("could not determine MPS device availability") from exc
        if mps_available:
            return "mps"
        if device == "mps":
            raise ValueError("requested MPS device is unavailable")
    return "cpu"


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _require_runtime() -> tuple[Any, Any]:
    try:
        import torch
        import transformers
    except ImportError as exc:  # pragma: no cover - depends on optional install
        raise ArtifactError(
            "pretrained encoder runtime is unavailable; install the optional ML dependencies",
            code="pretrained_runtime_unavailable",
        ) from exc
    return torch, transformers


def _normalize_for_pretrained(text: str) -> str:
    """Apply the approved frozen NFKC/casefold/whitespace view before tokenization."""
    from ._unicode import casefold, nfkc

    return " ".join(casefold(nfkc(text)).split())


def _move_inputs_to_device(encoded: Any, device: str) -> dict[str, Any]:
    """Move every tensor in a tokenizer batch to the resolved device."""
    moved: dict[str, Any] = {}
    for name, value in encoded.items():
        moved[name] = value.to(device) if hasattr(value, "to") else value
    return moved


def _read_json(path: Path, *, unavailable_code: str = "missing_pretrained_file") -> Any:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise ArtifactError(
            f"pretrained snapshot file is missing: {path.name}", code=unavailable_code
        ) from exc
    try:
        return json.loads(raw)
    except json.JSONDecodeError as exc:
        raise ArtifactError(
            f"pretrained snapshot file is not valid JSON: {path.name}",
            code="invalid_pretrained_metadata",
        ) from exc


@dataclass(frozen=True, slots=True)
class _SnapshotIdentity:
    artifact_id: str
    artifact_sha256: str
    dimension: int
    max_tokens: int
    provenance: Mapping[str, Any]


class PretrainedEncoder:
    """Shared offline pretrained neural encoder implementing ``Encoder``.

    ``encode`` validates the public batch boundary before invoking the loaded
    model. Tokenization uses no truncation; the fixed chunking boundary is
    owned by callers. Output vectors are L2-normalized last-token hidden
    states (the final real token under left padding) rounded to finite IEEE 754
    binary32 values. No query/document instruction or media-type branch is
    applied, so text, code, and mixed chunks follow one shared path.
    """

    def __init__(
        self,
        *,
        tokenizer: Any,
        model: Any,
        artifact_id: str,
        artifact_sha256: str,
        dimension: int,
        pooling: str,
        max_tokens: int | None,
        provenance: Mapping[str, Any] | None = None,
        torch_dtype: str = "float32",
        device: str = "cpu",
    ) -> None:
        if not isinstance(device, str) or device not in _RESOLVED_DEVICES:
            raise ValidationError(
                "device must be a resolved cpu, cuda, or mps device", code="invalid_device"
            )
        self._tokenizer = tokenizer
        self._model = model
        self._artifact_id = artifact_id
        self._artifact_sha256 = artifact_sha256
        self._dimension = dimension
        self._pooling = pooling
        self._max_tokens = max_tokens
        self._provenance = dict(provenance) if provenance is not None else {}
        self._torch_dtype = torch_dtype
        self._device = device
        self._lock = threading.Lock()

    @property
    def artifact_id(self) -> str:
        return self._artifact_id

    @property
    def artifact_sha256(self) -> str:
        return self._artifact_sha256

    @property
    def dimension(self) -> int:
        return self._dimension

    @property
    def max_tokens(self) -> int | None:
        return self._max_tokens

    @property
    def provenance(self) -> Mapping[str, Any]:
        """Content hashes, base/tokenizer/pooling versions for this encoder."""
        return dict(self._provenance)

    @property
    def device(self) -> str:
        """Resolved runtime device for this loaded encoder."""
        return self._device

    def encode(self, chunks: Sequence[Chunk]) -> EncodingResult:
        if isinstance(chunks, (str, bytes)) or not isinstance(chunks, Sequence):
            raise ValidationError("chunks must be an ordered sequence", code="invalid_chunks")
        seen: set[str] = set()
        validated: list[Chunk] = []
        for chunk in chunks:
            if not isinstance(chunk, Chunk):
                raise ValidationError("chunks must be Chunk records", code="invalid_chunk")
            if not isinstance(chunk.chunk_id, str) or not chunk.chunk_id:
                raise ValidationError("chunk_id must be a non-empty string", code="invalid_chunk_id")
            if chunk.chunk_id in seen:
                raise ValidationError("chunk_id values must be unique", code="duplicate_chunk_id")
            seen.add(chunk.chunk_id)
            if not isinstance(chunk.text, str):
                raise ValidationError("chunk text must be a string", code="invalid_text")
            try:
                media = chunk.media_type if isinstance(chunk.media_type, MediaType) else MediaType(str(chunk.media_type))
            except ValueError as exc:
                raise ValidationError("media_type must be text, code, or mixed", code="invalid_media_type") from exc
            # Media type is validated only; it never selects a different path.
            validated.append(Chunk(chunk.chunk_id, chunk.text, media))
        if not validated:
            return EncodingResult(self._artifact_id, self._artifact_sha256, ())
        texts = [_normalize_for_pretrained(chunk.text) for chunk in validated]
        if self._max_tokens is not None:
            try:
                longest = max(
                    len(
                        self._tokenizer(
                            text, add_special_tokens=True, truncation=False, return_attention_mask=False
                        )["input_ids"]
                    )
                    for text in texts
                )
            except Exception as exc:
                raise ArtifactError(
                    "pretrained tokenizer failed while checking the sequence limit",
                    code="pretrained_inference_failed",
                ) from exc
            if longest > self._max_tokens:
                raise ArtifactError(
                    f"tokenized chunk exceeds the pinned {self._max_tokens}-token limit without truncation",
                    code="pretrained_sequence_exceeds_limit",
                )
        torch, _ = _require_runtime()
        with self._lock:
            try:
                encoded = self._tokenizer(
                    texts,
                    padding=True,
                    truncation=False,
                    return_tensors="pt",
                )
            except Exception as exc:
                raise ArtifactError("pretrained tokenizer failed", code="pretrained_inference_failed") from exc
            try:
                model_inputs = _move_inputs_to_device(encoded, self._device)
            except Exception as exc:
                raise ArtifactError(
                    "pretrained tokenized inputs could not be placed on the resolved device",
                    code="pretrained_device_error",
                ) from exc
            try:
                with torch.inference_mode():
                    output = self._model(**model_inputs)
                hidden = output.last_hidden_state
                mask = model_inputs["attention_mask"]
                # With left padding every row's final position is its last real
                # token. For right padding select the last non-padding token.
                if bool((mask[:, -1] == 1).all()):
                    pooled = hidden[:, -1].to(torch.float32)
                else:
                    lengths = mask.sum(dim=1) - 1
                    batch_indices = torch.arange(hidden.shape[0], device=hidden.device)
                    pooled = hidden[batch_indices, lengths].to(torch.float32)
                normalized = torch.nn.functional.normalize(pooled, p=2, dim=1)
                # Move to CPU only for the boundary conversion to Python floats.
                rows = normalized.detach().to("cpu").tolist()
            except Exception as exc:
                raise ArtifactError(
                    "pretrained encoder inference failed on the resolved device",
                    code="pretrained_inference_failed",
                ) from exc
        embeddings: list[Embedding] = []
        for chunk, row in zip(validated, rows, strict=True):
            if len(row) != self._dimension or any(
                not isinstance(v, (int, float)) or not math.isfinite(v) for v in row
            ):
                raise ArtifactError("pretrained encoder output is not finite", code="invalid_embedding_output")
            try:
                vector = tuple(round_f32(float(v)) for v in row)
            except (ValueError, OverflowError) as exc:
                raise ArtifactError("pretrained encoder output is not finite", code="invalid_embedding_output") from exc
            if any(not math.isfinite(v) for v in vector):
                raise ArtifactError("pretrained encoder output is not finite", code="invalid_embedding_output")
            embeddings.append(Embedding(chunk.chunk_id, vector))
        return EncodingResult(self._artifact_id, self._artifact_sha256, tuple(embeddings))


def _snapshot_files(root: Path) -> list[Path]:
    files: list[Path] = []
    for relative in _REQUIRED_SNAPSHOT_FILES:
        path = root / relative
        if not path.is_file() or path.is_symlink():
            raise ArtifactError(f"pretrained snapshot file is missing: {relative}", code="missing_pretrained_file")
        files.append(path)
    return files


def _snapshot_hashes(root: Path) -> dict[str, str]:
    return {
        path.relative_to(root).as_posix(): _sha256_file(path) for path in _snapshot_files(root)
    }


def _snapshot_identity(root: Path, *, model_id: str | None, revision: str | None) -> _SnapshotIdentity:
    hashes = _snapshot_hashes(root)
    ordered_hashes = tuple(sorted(hashes.items()))
    model = _read_json(root / "config.json")
    pooling = _read_json(root / "1_Pooling" / "config.json")
    if not isinstance(model, Mapping):
        raise ArtifactError("pretrained model config is invalid", code="invalid_pretrained_metadata")
    architecture = model.get("architectures")
    if (
        not isinstance(architecture, list)
        or not architecture
        or any(not isinstance(name, str) or not name for name in architecture)
    ):
        raise ArtifactError("unsupported pretrained model architecture", code="unsupported_pretrained_model")
    model_type = model.get("model_type")
    if not isinstance(model_type, str) or not model_type:
        raise ArtifactError("pretrained model type is invalid", code="invalid_pretrained_metadata")
    hidden = model.get("hidden_size")
    if not isinstance(hidden, int) or isinstance(hidden, bool) or hidden < 1:
        raise ArtifactError("pretrained model hidden size is invalid", code="invalid_pretrained_metadata")
    if (
        not isinstance(pooling, Mapping)
        or pooling.get("word_embedding_dimension") != hidden
        or pooling.get("pooling_mode_lasttoken") is not True
        or any(
            pooling.get(mode) not in (None, False)
            for mode in (
                "pooling_mode_cls_token",
                "pooling_mode_mean_tokens",
                "pooling_mode_max_tokens",
                "pooling_mode_mean_sqrt_len_tokens",
                "pooling_mode_weightedmean_tokens",
            )
        )
    ):
        raise ArtifactError("unsupported pretrained pooling configuration", code="unsupported_pretrained_pooling")
    max_positions = model.get("max_position_embeddings")
    if not isinstance(max_positions, int) or isinstance(max_positions, bool) or max_positions < 1:
        raise ArtifactError("pretrained model position limit is invalid", code="invalid_pretrained_metadata")
    snapshot_sha256 = sha256_hex(
        "".join(name + ":" + digest + "\n" for name, digest in ordered_hashes).encode("ascii")
    )
    canonical: dict[str, Any] = {
        "schema": PRETRAINED_ENCODER_SCHEMA,
        "model_type": model_type,
        "architectures": list(architecture),
        "dimension": hidden,
        "pooling": _POOLING_NORMALIZATION,
        "preprocessing": _PREPROCESSING,
        "torch_dtype": "float32",
        "max_tokens": max_positions,
        "snapshot_sha256": snapshot_sha256,
        "file_sha256": hashes,
    }
    if model_id is not None:
        canonical["model_id"] = model_id
    if revision is not None:
        canonical["model_revision"] = revision
    digest = sha256_hex(
        json.dumps(canonical, ensure_ascii=True, sort_keys=True, separators=(",", ":")).encode("utf-8")
    )
    version = revision if revision is not None else snapshot_sha256
    return _SnapshotIdentity(
        artifact_id=canonical.get("model_id", "qwen3-embedding-0.6b") + "@" + version,
        artifact_sha256=digest,
        dimension=hidden,
        max_tokens=max_positions,
        provenance=canonical,
    )


def load_pretrained_encoder(
    snapshot: str | Path,
    *,
    model_id: str | None = None,
    revision: str | None = None,
    expected_artifact_sha256: str | None = None,
    device: str = "auto",
    torch_dtype: str = "float32",
) -> PretrainedEncoder:
    """Load a pinned local pretrained snapshot without network access."""
    if not isinstance(device, str) or device not in _DEVICE_SELECTORS:
        raise ValidationError(
            "device selector must be one of auto, cpu, cuda, mps", code="invalid_device"
        )
    root = Path(snapshot)
    if not root.is_dir():
        raise ArtifactError("pretrained snapshot directory is missing", code="missing_pretrained_file")
    identity = _snapshot_identity(root, model_id=model_id, revision=revision)
    if torch_dtype != "float32":
        raise ArtifactError("only float32 pretrained inference is supported", code="unsupported_pretrained_dtype")
    if expected_artifact_sha256 is not None:
        expected = expected_artifact_sha256.lower() if isinstance(expected_artifact_sha256, str) else ""
        if len(expected) != 64 or any(ch not in "0123456789abcdef" for ch in expected):
            raise ArtifactError("expected artifact digest must be 64 hexadecimal characters", code="invalid_expected_sha256")
        if expected != identity.artifact_sha256:
            raise ArtifactError("pretrained encoder artifact digest does not match", code="artifact_hash_mismatch")
    torch, transformers = _require_runtime()
    try:
        resolved_device = resolve_device(torch, device)
    except ValueError as exc:
        raise ArtifactError(str(exc), code="pretrained_device_unavailable") from exc
    try:
        tokenizer = transformers.AutoTokenizer.from_pretrained(str(root), local_files_only=True, padding_side="left")
        model = transformers.AutoModel.from_pretrained(str(root), local_files_only=True, dtype=torch.float32)
    except Exception as exc:  # optional third-party loader errors stay typed at boundary
        raise ArtifactError("pretrained snapshot could not be loaded offline", code="pretrained_load_failed") from exc
    try:
        model.eval()
        model.to(resolved_device)
    except Exception as exc:  # optional runtime/device errors stay typed at boundary
        raise ArtifactError("pretrained snapshot could not be placed on the requested device", code="pretrained_load_failed") from exc
    return PretrainedEncoder(
        tokenizer=tokenizer,
        model=model,
        artifact_id=identity.artifact_id,
        artifact_sha256=identity.artifact_sha256,
        dimension=identity.dimension,
        pooling=_POOLING_NORMALIZATION,
        max_tokens=identity.max_tokens,
        provenance=identity.provenance,
        torch_dtype=torch_dtype,
        device=resolved_device,
    )
