"""Frozen model package verification for the B handoff (REQ-066)."""

from __future__ import annotations

import json
import math
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from . import debug as _debug
from ._canonical import normalized_text_sha256
from .calibration import CALIBRATION_REPORT_SCHEMA, load_verified_calibration
from .errors import ArtifactError
from .evaluation import REQUIRED_ABLATION_FAMILIES, EVALUATOR_VERSION, EvaluationConfig

__all__ = ["MANIFEST_SCHEMA", "verify_frozen_package"]

MANIFEST_SCHEMA = "homework-model.artifact-manifest/1"
_REQUIRED_TOLERANCE = ("cosine", "score", "probability")
_REQUIRED_ARTIFACTS = ("encoder", "scorer", "calibrator")


def _artifact_file_path(value: object) -> str:
    """Require a plain artifact filename resolved directly inside the package."""
    if not isinstance(value, str) or not value:
        raise ArtifactError("artifact filename must be a non-empty string", code="invalid_artifact_entry")
    if (
        Path(value).is_absolute()
        or Path(value).name != value
        or value in (".", "..")
        or "/" in value
        or "\\" in value
    ):
        raise ArtifactError(
            "artifact filename must stay inside the artifact directory",
            code="invalid_artifact_path",
        )
    return value


def _load_manifest(directory: Path) -> Mapping[str, Any]:
    """Read and type-check the frozen manifest without touching artifacts."""
    manifest_path = directory / "manifest.json"
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except OSError as exc:
        raise ArtifactError("frozen manifest is not readable", code="missing_manifest") from exc
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ArtifactError("frozen manifest is not valid JSON", code="invalid_manifest") from exc
    if not isinstance(manifest, Mapping):
        raise ArtifactError("frozen manifest must be a JSON object", code="invalid_manifest")
    if manifest.get("schema") != MANIFEST_SCHEMA:
        raise ArtifactError("unsupported frozen manifest schema", code="invalid_manifest_schema")
    return manifest


def _required_artifact_entries(
    manifest: Mapping[str, Any], directory: Path
) -> Mapping[str, Mapping[str, Any]]:
    """Validate required artifact entries and return them after path checks."""
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, Mapping):
        raise ArtifactError("frozen manifest artifacts entry is invalid", code="invalid_artifact_entry")
    entries: dict[str, Mapping[str, Any]] = {}
    for name in _REQUIRED_ARTIFACTS:
        entry = artifacts.get(name)
        if not isinstance(entry, Mapping) or any(
            not isinstance(entry.get(field), str) or not entry[field]
            for field in ("file", "artifact_id", "sha256")
        ):
            raise ArtifactError(
                f"frozen manifest {name} artifact entry is incomplete", code="invalid_artifact_entry"
            )
        _artifact_file_path(entry["file"])
        candidate = directory / entry["file"]
        if not candidate.is_file() or candidate.is_symlink():
            raise ArtifactError("artifact file is not a regular package file", code="invalid_artifact_path")
        entries[name] = entry
    return entries


def _package_root() -> Path:
    return Path(__file__).resolve().parents[2]


def verify_frozen_package(artifact_dir: str | Path | None = None) -> dict[str, Any]:
    """Validate frozen artifact hashes, ids, evaluator version, tolerance and lockfile.

    When the manifest declares ``artifacts.calibration_report``, also verify the
    report bytes against that trusted digest, its schema, and its calibrator and
    scorer bindings. Packages without that legacy entry still verify. Passing
    this check does not assert usable calibration quality or a frozen threshold.
    Returns a typed verification summary on success. Raises ``ArtifactError``
    with a stable code on any mismatch.
    """
    directory = Path(artifact_dir) if artifact_dir is not None else _debug.default_artifact_dir()
    manifest = _load_manifest(directory)
    artifacts = _required_artifact_entries(manifest, directory)
    encoder, scorer, calibrator, loaded_manifest = _debug.load_frozen_bundle(directory)
    if manifest.get("evaluator_version") != EVALUATOR_VERSION:
        raise ArtifactError("evaluator version does not match frozen manifest", code="evaluator_version_mismatch")
    tolerance = manifest.get("tolerance")
    if not isinstance(tolerance, Mapping) or any(name not in tolerance for name in _REQUIRED_TOLERANCE):
        raise ArtifactError("manifest tolerance is missing required numeric entries", code="missing_tolerance")
    if any(
        isinstance(tolerance[name], bool)
        or not isinstance(tolerance[name], (int, float))
        or not math.isfinite(float(tolerance[name]))
        or float(tolerance[name]) < 0
        for name in _REQUIRED_TOLERANCE
    ):
        raise ArtifactError(
            "manifest tolerance entries must be finite non-negative numbers", code="invalid_tolerance"
        )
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
    if (
        not isinstance(ablation_families, list)
        or any(not isinstance(name, str) for name in ablation_families)
        or set(ablation_families) != set(REQUIRED_ABLATION_FAMILIES)
        or len(ablation_families) != len(REQUIRED_ABLATION_FAMILIES)
    ):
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
    report_entry = manifest["artifacts"].get("calibration_report")
    report_summary: dict[str, Any] | None = None
    if report_entry is not None:
        required_report_fields = ("file", "schema", "sha256", "artifact_id", "artifact_sha256")
        if not isinstance(report_entry, dict) or any(
            not isinstance(report_entry.get(field), str) or not report_entry[field]
            for field in required_report_fields
        ):
            raise ArtifactError(
                "manifest calibration report binding is incomplete",
                code="invalid_calibration_report_entry",
            )
        if report_entry["schema"] != CALIBRATION_REPORT_SCHEMA:
            raise ArtifactError(
                "manifest calibration report schema does not match",
                code="invalid_calibration_report_schema",
            )
        report_file = _artifact_file_path(report_entry["file"])
        calibrator_entry = manifest["artifacts"]["calibrator"]
        scorer_entry = manifest["artifacts"]["scorer"]
        if (
            report_entry["artifact_id"] != calibrator_entry["artifact_id"]
            or report_entry["artifact_sha256"] != calibrator_entry["sha256"]
        ):
            raise ArtifactError(
                "manifest calibration report binding does not match the calibrator entry",
                code="calibration_report_artifact_mismatch",
            )
        verified = load_verified_calibration(
            directory / calibrator_entry["file"],
            expected_artifact_sha256=calibrator_entry["sha256"],
            report_path=directory / report_file,
            expected_report_sha256=report_entry["sha256"],
            scorer_path=directory / scorer_entry["file"],
            expected_scorer_sha256=scorer_entry["sha256"],
            expected_scorer_artifact_id=scorer_entry["artifact_id"],
        )
        if verified.report is None:
            raise ArtifactError(
                "manifest calibration report was not verified", code="invalid_calibration_report_entry"
            )
        if verified.report.scorer is not None and verified.scorer_status != "verified":
            raise ArtifactError(
                "calibration report scorer binding does not match the loaded scorer",
                code="calibration_report_scorer_mismatch",
            )
        checks.append({"name": "calibration_report.verified", "passed": True})
        # Binding verification only; reported quality/threshold availability is
        # derived from the verified report, never asserted by this handoff check.
        report_summary = {
            "schema": CALIBRATION_REPORT_SCHEMA,
            "sha256": verified.report_sha256,
            "artifact_id": verified.artifact_id,
            "artifact_sha256": verified.artifact_sha256,
            "scorer_status": verified.scorer_status,
            "quality_status": verified.quality_status,
            "threshold_status": verified.threshold_status,
        }
    result: dict[str, Any] = {
        "ok": True,
        "manifest": loaded_manifest,
        "checks": checks,
        "artifact_hashes": {
            "encoder": encoder.artifact_sha256,
            "scorer": scorer.artifact_sha256,
            "calibrator": calibrator.artifact_sha256,
        },
    }
    if report_summary is not None:
        result["calibration_report"] = report_summary
    return result
