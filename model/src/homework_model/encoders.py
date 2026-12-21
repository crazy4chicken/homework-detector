"""Deterministic offline shared encoders (REQ-017, REQ-018, REQ-060).

Every chunk, regardless of ``media_type``, passes through one tokenizer,
normalization, hashing, and pooling path and is covered by one hash-pinned
artifact. No network access or third-party dependency is involved.
"""

from __future__ import annotations

import hashlib
import json
import math
import re
import unicodedata
from collections import Counter
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from ._canonical import canonical_json, round_f32, sha256_hex
from .boundary import Chunk, Embedding, EncodingResult, MediaType
from .errors import ArtifactError, ValidationError

__all__ = [
    "EncoderArtifact",
    "HashingEncoder",
    "cosine_similarity",
    "load_encoder",
    "simple_encoder",
]

_TOKEN_RE = re.compile(r"[a-z0-9_]+")
_SCHEMA = "homework-model.encoder-artifact/1"


@dataclass(frozen=True, slots=True)
class EncoderArtifact:
    """Pinned parameters of one shared encoder version."""

    artifact_id: str
    version: str
    dimension: int
    token_ngram_min: int
    token_ngram_max: int
    char_ngram_min: int
    char_ngram_max: int
    hash_person: str
    normalization: str
    pooling: str
    sublinear_tf: bool
    token_weight: float
    char_weight: float
    schema: str = _SCHEMA

    def __post_init__(self) -> None:
        if not self.artifact_id or not self.version:
            raise ArtifactError("encoder artifact needs id and version")
        if self.dimension < 1:
            raise ArtifactError("encoder dimension must be positive")
        if not (1 <= self.token_ngram_min <= self.token_ngram_max):
            raise ArtifactError("invalid token n-gram range")
        if not (1 <= self.char_ngram_min <= self.char_ngram_max):
            raise ArtifactError("invalid character n-gram range")
        if len(self.hash_person.encode("utf-8")) > 16:
            raise ArtifactError("hash person must fit in 16 UTF-8 bytes")
        if self.normalization != "nfkc-casefold-whitespace-v1":
            raise ArtifactError("unsupported normalization version")
        if self.pooling != "l2-normalized-mean":
            raise ArtifactError("unsupported pooling version")
        for weight in (self.token_weight, self.char_weight):
            if not math.isfinite(weight) or weight < 0:
                raise ArtifactError("encoder feature weights must be finite and non-negative")

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema": self.schema,
            "artifact_id": self.artifact_id,
            "version": self.version,
            "dimension": self.dimension,
            "token_ngram_min": self.token_ngram_min,
            "token_ngram_max": self.token_ngram_max,
            "char_ngram_min": self.char_ngram_min,
            "char_ngram_max": self.char_ngram_max,
            "hash_person": self.hash_person,
            "normalization": self.normalization,
            "pooling": self.pooling,
            "sublinear_tf": self.sublinear_tf,
            "token_weight": self.token_weight,
            "char_weight": self.char_weight,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> EncoderArtifact:
        if not isinstance(data, Mapping):
            raise ArtifactError("encoder artifact must be an object")
        if data.get("schema") != _SCHEMA:
            raise ArtifactError("unsupported encoder artifact schema")
        try:
            return cls(
                artifact_id=str(data["artifact_id"]),
                version=str(data["version"]),
                dimension=int(data["dimension"]),
                token_ngram_min=int(data["token_ngram_min"]),
                token_ngram_max=int(data["token_ngram_max"]),
                char_ngram_min=int(data["char_ngram_min"]),
                char_ngram_max=int(data["char_ngram_max"]),
                hash_person=str(data["hash_person"]),
                normalization=str(data["normalization"]),
                pooling=str(data["pooling"]),
                sublinear_tf=bool(data["sublinear_tf"]),
                token_weight=float(data["token_weight"]),
                char_weight=float(data["char_weight"]),
            )
        except KeyError as exc:
            raise ArtifactError(f"encoder artifact missing field {exc.args[0]}") from exc
        except (TypeError, ValueError) as exc:
            raise ArtifactError("encoder artifact has invalid field values") from exc


def _validate_sha256(value: str) -> str:
    if not isinstance(value, str) or len(value) != 64:
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    lowered = value.lower()
    if any(ch not in "0123456789abcdef" for ch in lowered):
        raise ArtifactError("artifact sha256 must be 64 hexadecimal characters")
    return lowered


def _normalize_text(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


class HashingEncoder:
    """Offline shared encoder implementing the public ``Encoder`` boundary."""

    def __init__(self, artifact: EncoderArtifact, artifact_sha256: str) -> None:
        self._artifact = artifact
        self._artifact_sha256 = _validate_sha256(artifact_sha256)
        self._person = artifact.hash_person.encode("utf-8")

    @property
    def artifact(self) -> EncoderArtifact:
        return self._artifact

    @property
    def artifact_id(self) -> str:
        return self._artifact.artifact_id

    @property
    def artifact_sha256(self) -> str:
        return self._artifact_sha256

    @classmethod
    def load(cls, path: str | Path, *, expected_sha256: str | None = None) -> HashingEncoder:
        """Load a pinned encoder artifact from a local JSON file."""
        artifact_path = Path(path)
        try:
            raw = artifact_path.read_bytes()
        except OSError as exc:
            raise ArtifactError("encoder artifact file is not readable", code="missing_artifact") from exc
        digest = sha256_hex(raw)
        if expected_sha256 is not None and _validate_sha256(expected_sha256) != digest:
            raise ArtifactError("encoder artifact hash does not match manifest", code="artifact_hash_mismatch")
        try:
            data = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ArtifactError("encoder artifact is not valid JSON") from exc
        return cls(EncoderArtifact.from_dict(data), digest)

    def _features(self, normalized: str) -> Counter[str]:
        tokens = _TOKEN_RE.findall(normalized)
        compact = "".join(normalized.split())
        counts: Counter[str] = Counter()
        artifact = self._artifact
        for size in range(artifact.token_ngram_min, artifact.token_ngram_max + 1):
            for start in range(0, max(len(tokens) - size + 1, 0)):
                counts["t:" + "\x1f".join(tokens[start : start + size])] += 1
        for size in range(artifact.char_ngram_min, artifact.char_ngram_max + 1):
            for start in range(0, max(len(compact) - size + 1, 0)):
                counts["c:" + compact[start : start + size]] += 1
        return counts

    def _embed(self, text: str) -> tuple[float, ...]:
        artifact = self._artifact
        normalized = _normalize_text(text)
        counts = self._features(normalized)
        vector = [0.0] * artifact.dimension
        for feature in sorted(counts):
            weight = artifact.token_weight if feature.startswith("t:") else artifact.char_weight
            if weight == 0.0:
                continue
            count = counts[feature]
            if artifact.sublinear_tf:
                weight *= 1.0 + math.log(count)
            else:
                weight *= float(count)
            digest = hashlib.blake2b(feature.encode("utf-8"), digest_size=8, person=self._person).digest()
            index = int.from_bytes(digest[:4], "little") % artifact.dimension
            sign = 1.0 if digest[4] & 1 else -1.0
            vector[index] += sign * weight
        norm = math.sqrt(math.fsum(component * component for component in vector))
        if norm == 0.0:
            return tuple(0.0 for _ in vector)
        return tuple(round_f32(component / norm) for component in vector)

    def encode(self, chunks: Sequence[Chunk]) -> EncodingResult:
        """Encode ordered chunks with one shared artifact; preserve order and IDs."""
        if isinstance(chunks, (str, bytes)) or not isinstance(chunks, Sequence):
            raise ValidationError("chunks must be an ordered sequence", code="invalid_chunks")
        seen: set[str] = set()
        embeddings: list[Embedding] = []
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
            media_type = chunk.media_type
            if not isinstance(media_type, MediaType):
                try:
                    media_type = MediaType(str(media_type))
                except ValueError as exc:
                    raise ValidationError(
                        "media_type must be text, code, or mixed",
                        code="invalid_media_type",
                    ) from exc
            # The media type is validated but never selects a different encoder
            # path: text and code share preprocessing, weights, and pooling.
            embeddings.append(Embedding(chunk_id=chunk.chunk_id, vector=self._embed(chunk.text)))
        return EncodingResult(
            artifact_id=self._artifact.artifact_id,
            artifact_sha256=self._artifact_sha256,
            embeddings=tuple(embeddings),
        )


def simple_encoder() -> HashingEncoder:
    """Return the pinned simple/stub encoder used for structural acceptance."""
    artifact = EncoderArtifact(
        artifact_id="stub-simple-hashing-encoder@1.0.0",
        version="1.0.0",
        dimension=16,
        token_ngram_min=1,
        token_ngram_max=1,
        char_ngram_min=2,
        char_ngram_max=2,
        hash_person="hm-stub-v1",
        normalization="nfkc-casefold-whitespace-v1",
        pooling="l2-normalized-mean",
        sublinear_tf=False,
        token_weight=1.0,
        char_weight=1.0,
        schema=_SCHEMA,
    )
    digest = sha256_hex(canonical_json(artifact.to_dict()))
    return HashingEncoder(artifact, digest)


def load_encoder(path: str | Path, *, expected_sha256: str | None = None) -> HashingEncoder:
    """Load a pinned hashed-ngram shared encoder artifact from disk."""
    return HashingEncoder.load(path, expected_sha256=expected_sha256)


def cosine_similarity(left: Sequence[float], right: Sequence[float]) -> float:
    """Cosine similarity between two equal-length finite vectors.

    A zero vector has similarity ``0.0`` with every vector. The function is
    symmetric: exchanging arguments leaves the value unchanged.
    """
    if len(left) != len(right):
        raise ValidationError("vectors must have the same dimension", code="dimension_mismatch")
    for value in (*left, *right):
        if not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value):
            raise ValidationError("vectors must contain finite numbers", code="invalid_vector")
    left_norm_sq = math.fsum(float(v) * float(v) for v in left)
    right_norm_sq = math.fsum(float(v) * float(v) for v in right)
    if left_norm_sq == 0.0 or right_norm_sq == 0.0:
        return 0.0
    dot = math.fsum(float(a) * float(b) for a, b in zip(left, right, strict=True))
    return dot / math.sqrt(left_norm_sq * right_norm_sq)
