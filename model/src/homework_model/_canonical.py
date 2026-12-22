"""Canonical serialization and binary32 rounding helpers (REQ-066)."""

from __future__ import annotations

import hashlib
import json
import math
import struct
from collections.abc import Mapping
from typing import Any

__all__ = [
    "canonical_json",
    "normalized_text_sha256",
    "round_f32",
    "sha256_hex",
    "to_jsonable",
]


def canonical_json(value: Any) -> bytes:
    """Return deterministic UTF-8 JSON bytes for hashing and artifact files."""
    return json.dumps(
        value,
        ensure_ascii=True,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
    ).encode("utf-8")


def sha256_hex(data: bytes) -> str:
    """Return the lowercase hexadecimal SHA-256 digest of ``data``."""
    return hashlib.sha256(data).hexdigest()


def normalized_text_sha256(data: bytes) -> str:
    """Hash text content with CRLF normalized to LF for checkout-independent hashes."""
    return sha256_hex(data.replace(b"\r\n", b"\n"))


def round_f32(value: float) -> float:
    """Round a finite float to the nearest IEEE 754 binary32 value."""
    if not math.isfinite(value):
        raise ValueError("binary32 rounding requires a finite value")
    try:
        packed = struct.pack("<f", value)
    except OverflowError as exc:  # pragma: no cover - defensive
        raise ValueError("value overflows binary32") from exc
    return float(struct.unpack("<f", packed)[0])


def to_jsonable(value: Any) -> Any:
    """Convert frozen dataclasses, mappings, tuples, and enums to JSON data."""
    from dataclasses import fields, is_dataclass
    from enum import Enum

    if isinstance(value, Enum):
        return value.value
    if is_dataclass(value) and not isinstance(value, type):
        return {f.name: to_jsonable(getattr(value, f.name)) for f in fields(value)}
    if isinstance(value, Mapping):
        return {str(key): to_jsonable(item) for key, item in value.items()}
    if isinstance(value, (list, tuple, set, frozenset)):
        return [to_jsonable(item) for item in value]
    if isinstance(value, float):
        return value if math.isfinite(value) else None
    return value
