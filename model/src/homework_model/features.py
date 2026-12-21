"""Content-derived scoring features shared by standalone and embedded paths.

Only content is used: identifiers are chunk labels for ordering, never
predictive inputs (REQ-029).
"""

from __future__ import annotations

import unicodedata
from collections.abc import Sequence

from .boundary import Chunk, MediaType
from .encoders import HashingEncoder, cosine_similarity
from .errors import ValidationError

__all__ = [
    "FEATURE_NAMES",
    "extract_pair_features",
    "normalize_for_features",
]

FEATURE_NAMES: tuple[str, ...] = (
    "embedding_cosine",
    "chunk_max_cosine",
    "lexical_jaccard",
)

_DEFAULT_CHUNK_WORDS = 24


def normalize_for_features(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


def _chunks_for_text(text: str, side: str, media_type: MediaType, chunk_words: int) -> list[Chunk]:
    words = normalize_for_features(text).split()
    if not words:
        return [Chunk(chunk_id=f"{side}-chunk-0000", text="", media_type=media_type)]
    return [
        Chunk(
            chunk_id=f"{side}-chunk-{index:04d}",
            text=" ".join(words[start : start + chunk_words]),
            media_type=media_type,
        )
        for index, start in enumerate(range(0, len(words), chunk_words))
    ]


def _lexical_jaccard(left: str, right: str, size: int = 3) -> float:
    left_text = "".join(normalize_for_features(left).split())
    right_text = "".join(normalize_for_features(right).split())
    left_grams = {left_text[i : i + size] for i in range(max(len(left_text) - size + 1, 0))}
    right_grams = {right_text[i : i + size] for i in range(max(len(right_text) - size + 1, 0))}
    union = left_grams | right_grams
    if not union:
        return 0.0
    return len(left_grams & right_grams) / len(union)


def extract_pair_features(
    encoder: HashingEncoder,
    left_text: str,
    right_text: str,
    *,
    media_type: MediaType | str = MediaType.TEXT,
    chunk_words: int = _DEFAULT_CHUNK_WORDS,
) -> dict[str, float]:
    """Compute declared content-only features for one ordered pair of texts.

    The same encoder artifact derives both sides; no identifiers, timestamps,
    or side-specific path enter the features.
    """
    if not isinstance(left_text, str) or not isinstance(right_text, str):
        raise ValidationError("pair texts must be strings", code="invalid_text")
    if chunk_words < 1:
        raise ValidationError("chunk_words must be positive", code="invalid_chunk_size")
    try:
        media = media_type if isinstance(media_type, MediaType) else MediaType(str(media_type))
    except ValueError as exc:
        raise ValidationError("media_type must be text, code, or mixed", code="invalid_media_type") from exc
    docs = encoder.encode(
        [
            Chunk(chunk_id="left-doc", text=left_text, media_type=media),
            Chunk(chunk_id="right-doc", text=right_text, media_type=media),
        ]
    )
    left_doc, right_doc = docs.embeddings
    embedding_cosine = cosine_similarity(left_doc.vector, right_doc.vector)

    left_chunks = _chunks_for_text(left_text, "left", media, chunk_words)
    right_chunks = _chunks_for_text(right_text, "right", media, chunk_words)
    left_encoded = encoder.encode(left_chunks).embeddings
    right_encoded = encoder.encode(right_chunks).embeddings
    best = 0.0
    for left_item in left_encoded:
        for right_item in right_encoded:
            similarity = cosine_similarity(left_item.vector, right_item.vector)
            if similarity > best:
                best = similarity
    lexical = _lexical_jaccard(left_text, right_text)
    return {
        "embedding_cosine": float(embedding_cosine),
        "chunk_max_cosine": float(best),
        "lexical_jaccard": float(lexical),
    }
