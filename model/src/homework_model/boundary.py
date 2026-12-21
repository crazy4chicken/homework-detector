"""Shared model boundary protocols and immutable records."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from typing import Protocol, runtime_checkable

__all__ = [
    "Chunk",
    "Embedding",
    "Encoder",
    "EncodingResult",
    "MediaType",
    "Scorer",
]


class MediaType(StrEnum):
    """Declared media type of submission content."""

    TEXT = "text"
    CODE = "code"
    MIXED = "mixed"


@dataclass(frozen=True, slots=True)
class Chunk:
    """A single chunk submitted to the shared encoder.

    Chunk provenance and raw-span mapping remain the caller's responsibility;
    the encoder only needs these fields to produce a comparable embedding.
    """

    chunk_id: str
    text: str
    media_type: MediaType


@dataclass(frozen=True, slots=True)
class Embedding:
    """A float32 embedding vector for one chunk.

    Each vector component is finite and rounded to IEEE 754 binary32 (f32)
    on model output.
    """

    chunk_id: str
    vector: tuple[float, ...]


@dataclass(frozen=True, slots=True)
class EncodingResult:
    """Ordered encoder output tagged with its pinned artifact provenance."""

    artifact_id: str
    artifact_sha256: str
    embeddings: tuple[Embedding, ...]


@runtime_checkable
class Encoder(Protocol):
    """Shared text/code encoder boundary (REQ-017, REQ-018)."""

    def encode(self, chunks: Sequence[Chunk]) -> EncodingResult:
        """Encode chunks into one shared vector space.

        Embeddings must be returned in the same order as ``chunks``, with each
        chunk ID preserved, and carry the pinned artifact ID and SHA-256.
        The same encoder artifact applies identically to text and code.
        Every output vector component is finite and rounded to IEEE 754
        binary32 (f32) on model output.
        """
        ...


@runtime_checkable
class Scorer(Protocol):
    """Raw model scoring boundary."""

    def score(self, features: Mapping[str, float]) -> float:
        """Return a raw model score for named float features.

        Feature names are unique, and the score is independent of the order in
        which named features are supplied. The result is a raw score only; it
        must never be presented as a calibrated probability of copying or
        misconduct (REQ-032).
        """
        ...
