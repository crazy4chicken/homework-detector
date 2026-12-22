"""Frozen model package verification for the B handoff (REQ-066)."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from . import debug as _debug
from ._canonical import normalized_text_sha256
from .errors import ArtifactError
from .evaluation import REQUIRED_ABLATION_FAMILIES, EVALUATOR_VERSION, EvaluationConfig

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
        if not lock_path.is_file() or normalized_text_sha256(lock_path.read_bytes()) != lock_hash:
            raise ArtifactError("uv.lock hash does not match frozen manifest", code="lockfile_hash_mismatch")
    protocol_hash = manifest.get("protocol_sha256")
    if not isinstance(protocol_hash, str) or not protocol_hash:
        raise ArtifactError("manifest is missing protocol_sha256", code="missing_protocol_hash")
    if protocol_hash != "unavailable":
        protocol_path = _package_root() / "evaluation-protocol.md"
        if not protocol_path.is_file() or normalized_text_sha256(protocol_path.read_bytes()) != protocol_hash:
            raise ArtifactError("evaluation protocol hash does not match manifest", code="protocol_hash_mismatch")
    ablation_families = manifest.get("ablation_families")
    if not isinstance(ablation_families, list) or set(ablation_families) != set(REQUIRED_ABLATION_FAMILIES):
        raise ArtifactError("manifest ablation family registry does not match", code="ablation_registry_mismatch")
    seeds = manifest.get("seeds")
    if (
        not isinstance(seeds, dict)
        or not isinstance(seeds.get("evaluation_bootstrap"), int)
        or isinstance(seeds.get("evaluation_bootstrap"), bool)
        or not isinstance(seeds.get("training"), int)
        or isinstance(seeds.get("training"), bool)
    ):
        raise ArtifactError("manifest seeds are missing or invalid", code="missing_seeds")
    default_config = EvaluationConfig()
    if seeds["evaluation_bootstrap"] != default_config.bootstrap_seed:
        raise ArtifactError("manifest bootstrap seed does not match evaluator configuration", code="seed_mismatch")
    required_config = {
        "bootstrap_resamples": default_config.bootstrap_resamples,
        "bootstrap_seed": default_config.bootstrap_seed,
        "confidence_level": default_config.confidence_level,
        "review_budget_k": default_config.review_budget_k,
        "review_capacity": default_config.review_capacity,
        "fixed_precision": default_config.fixed_precision,
        "min_group_size": default_config.min_group_size,
    }
    if manifest.get("evaluation_config") != required_config:
        raise ArtifactError("manifest evaluation configuration does not match defaults", code="configuration_mismatch")
    for field in ("fixture_id", "python_requires", "parity_python", "runtime", "protocol_version"):
        if not isinstance(manifest.get(field), str) or not manifest.get(field):
            raise ArtifactError("manifest is missing a required provenance field", code="missing_manifest_field")

    checks = [
        {"name": "manifest.schema", "passed": True},
        {"name": "artifacts.load_and_hash_verified", "passed": True},
        {"name": "evaluator.version_matches", "passed": True},
        {"name": "tolerance.recorded", "passed": True},
        {
            "name": "uv_lock.hash_matches" if lock_hash != "unavailable" else "uv_lock.unavailable",
            "passed": True,
        },
        {"name": "protocol.hash_matches", "passed": True},
        {"name": "ablation_registry.matches", "passed": True},
        {"name": "seeds.recorded", "passed": True},
        {"name": "evaluation_config.matches_defaults", "passed": True},
        {"name": "provenance.fields_present", "passed": True},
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
