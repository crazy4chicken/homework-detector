"""Frozen model package verification for the B handoff (REQ-066)."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from . import debug as _debug
from ._canonical import sha256_hex
from .errors import ArtifactError
from .evaluation import EVALUATOR_VERSION

__all__ = ["MANIFEST_SCHEMA", "verify_frozen_package"]

MANIFEST_SCHEMA = "homework-model.artifact-manifest/1"
_REQUIRED_TOLERANCE = ("cosine", "score", "probability")


def _package_root() -> Path:
    return Path(__file__).resolve().parents[2]


def verify_frozen_package(artifact_dir: str | Path | None = None) -> dict[str, Any]:
    """Validate frozen artifact hashes, ids, evaluator version, tolerance and lockfile.

    Returns a typed verification summary on success. Raises ``ArtifactError``
    with a stable code on any mismatch; never returns submission content.
    """
    directory = Path(artifact_dir) if artifact_dir is not None else _debug.default_artifact_dir()
    manifest_path = directory / "manifest.json"
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except OSError as exc:
        raise ArtifactError("frozen manifest is not readable", code="missing_manifest") from exc
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("frozen manifest is not valid JSON", code="invalid_manifest") from exc
    if manifest.get("schema") != MANIFEST_SCHEMA:
        raise ArtifactError("unsupported frozen manifest schema", code="invalid_manifest_schema")

    encoder, scorer, calibrator, loaded_manifest = _debug.load_frozen_bundle(directory)
    if manifest.get("evaluator_version") != EVALUATOR_VERSION:
        raise ArtifactError("evaluator version does not match frozen manifest", code="evaluator_version_mismatch")
    tolerance = manifest.get("tolerance")
    if not isinstance(tolerance, dict) or any(
        not isinstance(tolerance.get(name), (int, float))
        or isinstance(tolerance.get(name), bool)
        or float(tolerance[name]) < 0
        for name in _REQUIRED_TOLERANCE
    ):
        raise ArtifactError("manifest tolerance is missing required numeric entries", code="missing_tolerance")
    lock_hash = manifest.get("uv_lock_sha256")
    if not isinstance(lock_hash, str) or not lock_hash:
        raise ArtifactError("manifest is missing uv_lock_sha256", code="missing_lockfile_hash")
    if lock_hash != "unavailable":
        lock_path = _package_root() / "uv.lock"
        if not lock_path.is_file() or sha256_hex(lock_path.read_bytes()) != lock_hash:
            raise ArtifactError("uv.lock hash does not match frozen manifest", code="lockfile_hash_mismatch")

    checks = [
        {"name": "manifest.schema", "passed": True},
        {"name": "artifacts.load_and_hash_verified", "passed": True},
        {"name": "evaluator.version_matches", "passed": True},
        {"name": "tolerance.recorded", "passed": True},
        {
            "name": "uv_lock.hash_matches" if lock_hash != "unavailable" else "uv_lock.unavailable",
            "passed": True,
        },
    ]
    return {
        "ok": True,
        "manifest": loaded_manifest,
        "checks": checks,
        "artifact_hashes": {
            "encoder": encoder.artifact_sha256,
            "scorer": scorer.artifact_sha256,
            "calibrator": calibrator.artifact_sha256,
        },
    }
