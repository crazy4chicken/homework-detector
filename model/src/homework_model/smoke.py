"""M1 standalone encoder smoke/inference over a pilot package.

Structural only: encodes UTF-8 files in deterministic 256-Unicode-scalar
chunks with 64-scalar overlap and batches of 16 chunks, verifies IDs/order,
finite f32 components and artifact provenance, and records latency/memory.
It never runs the scorer, trainer, calibrator or evaluator and emits no
effectiveness metrics, fitting or model-selection output.
"""

from __future__ import annotations

import math
import struct
import time
import tracemalloc
from pathlib import Path
from typing import Any

from .boundary import Chunk, Encoder, MediaType
from .encoders import load_encoder
from .errors import ArtifactError, ValidationError
from .pilot_package import PilotPackageResolver

__all__ = ["chunk_scalars", "run_encoder_smoke"]

_CHUNK_SCALARS = 256
_CHUNK_OVERLAP = 64
_BATCH = 16


def chunk_scalars(text: str, chunk_scalars: int = _CHUNK_SCALARS, overlap: int = _CHUNK_OVERLAP) -> list[str]:
    """Deterministic Unicode-scalar chunks with overlap (empty text -> one empty chunk)."""
    if chunk_scalars <= 0 or overlap < 0 or overlap >= chunk_scalars:
        raise ValueError("invalid scalar chunking parameters")
    if not text:
        return [""]
    step = chunk_scalars - overlap
    chunks: list[str] = []
    start = 0
    while start < len(text):
        end = min(start + chunk_scalars, len(text))
        chunks.append(text[start:end])
        if end == len(text):
            break
        start += step
    return chunks


def _is_finite_f32(value: float) -> bool:
    if not math.isfinite(value):
        return False
    try:
        return value == struct.unpack("<f", struct.pack("<f", value))[0]
    except (OverflowError, struct.error):
        return False


def run_encoder_smoke(
    resolver: PilotPackageResolver,
    *,
    artifact_dir: str | Path | None = None,
    encoder: Encoder | None = None,
    pretrained_encoder: str | Path | None = None,
) -> dict[str, Any]:
    """Run structural encoder smoke on pilot files; return structural summary."""
    from .development_package import preflight_development_subset

    preflight = preflight_development_subset(resolver)
    if pretrained_encoder is not None and (artifact_dir is not None or encoder is not None):
        raise ValidationError(
            "select at most one encoder source for smoke", code="conflicting_encoder_selection"
        )
    if encoder is None:
        if pretrained_encoder is not None:
            from .pretrained import load_pretrained_encoder

            encoder = load_pretrained_encoder(pretrained_encoder)
        elif artifact_dir is not None:
            directory = Path(artifact_dir)
            if not directory.is_dir():
                raise ArtifactError(
                    "synthetic encoder artifact directory does not exist", code="missing_artifact"
                )
            encoder = load_encoder(directory / "encoder.json")
        else:
            from .debug import default_artifact_dir

            encoder = load_encoder(default_artifact_dir() / "encoder.json")
    file_ids = preflight.visible_file_ids
    chunks: list[Chunk] = []
    files_read = 0
    for file_id in file_ids:
        descriptor = resolver.file_descriptor(file_id)
        raw = resolver.resolve(file_id)
        files_read += 1
        text = raw.decode("utf-8")
        media_type = MediaType(descriptor["media_type"])
        for index, piece in enumerate(chunk_scalars(text)):
            chunks.append(Chunk(f"{file_id}-chunk-{index:04d}", piece, media_type))

    ids_order_preserved = True
    finite_f32 = True
    provenance_consistent = True
    dimensions: set[int] = set()
    chunk_count = len(chunks)
    batch_count = 0

    tracemalloc.start()
    started = time.perf_counter()
    for offset in range(0, chunk_count, _BATCH):
        batch = chunks[offset : offset + _BATCH]
        result = encoder.encode(batch)
        batch_count += 1
        provenance_consistent = provenance_consistent and (
            result.artifact_id == encoder.artifact_id
            and result.artifact_sha256 == encoder.artifact_sha256
        )
        ids_order_preserved = ids_order_preserved and (
            [item.chunk_id for item in result.embeddings] == [item.chunk_id for item in batch]
        )
        for embedding in result.embeddings:
            dimensions.add(len(embedding.vector))
            for value in embedding.vector:
                if not _is_finite_f32(value):
                    finite_f32 = False
    elapsed_ms = (time.perf_counter() - started) * 1000.0
    _, peak_memory = tracemalloc.get_traced_memory()
    tracemalloc.stop()

    checks = {
        "ids_order_preserved": ids_order_preserved,
        "finite_f32_components": finite_f32,
        "provenance_consistent": provenance_consistent,
        "single_dimension": len(dimensions) == 1,
    }
    return {
        "schema": "homework-model.encoder-smoke/1",
        "ok": all(checks.values()),
        "package_id": resolver.manifest.get("package_id"),
        "encoder_artifact_id": encoder.artifact_id,
        "encoder_artifact_sha256": encoder.artifact_sha256,
        "files_read": files_read,
        "chunks_encoded": chunk_count,
        "batches": batch_count,
        "dimension": next(iter(dimensions)) if len(dimensions) == 1 else None,
        "structural_checks": checks,
        "latency_ms": elapsed_ms,
        "peak_memory_bytes": peak_memory,
        "scope": "M1 structural encoder smoke only; no scoring, evaluation, fitting, or selection",
    }
