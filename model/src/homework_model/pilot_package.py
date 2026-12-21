"""Read-only M1 authorized pilot package resolver following datasets v1 rules.

Aligned with the datasets package contract: `PackageManifest`,
`PackageDigestManifest`, `PackageFileReference`, and package annotations /
companion metadata / exchange / split proof requirements. This A-owned
resolver is standalone (no Rust build, no network, no writes) and distinct
from B's locked evaluation resolver.
"""

from __future__ import annotations

import json
from collections.abc import Iterable, Mapping
from datetime import date
from pathlib import Path, PurePosixPath
from typing import Any

from ._canonical import sha256_hex
from .errors import PackageError

__all__ = [
    "MAX_FILE_BYTES",
    "MAX_SUBMISSIONS",
    "MAX_TOTAL_BYTES",
    "REQUIRED_ARTIFACTS",
    "PilotPackageResolver",
]

MAX_SUBMISSIONS = 500
MAX_FILE_BYTES = 1024 * 1024
MAX_TOTAL_BYTES = 32 * 1024 * 1024
REQUIRED_ARTIFACTS = (
    "manifest.json",
    "annotations.json",
    "companion_metadata.json",
    "exchange.json",
    "split_proof.json",
)
_HEX = set("0123456789abcdef")


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and set(value) <= _HEX


def _is_nonempty_str(value: Any) -> bool:
    return isinstance(value, str) and bool(value)


def _is_iso_date(value: Any) -> bool:
    if not isinstance(value, str):
        return False
    try:
        date.fromisoformat(value)
    except ValueError:
        return False
    return True


def _load_json_file(path: Path, *, missing_code: str) -> Any:
    try:
        raw = path.read_bytes()
    except OSError as exc:
        raise PackageError("pilot package file is not readable", code=missing_code) from exc
    try:
        return json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PackageError("pilot package JSON is malformed", code="malformed_package") from exc


class PilotPackageResolver:
    """Validated read-only access to granted files of one M1 pilot package."""

    def __init__(self, package_dir: str | Path, grants: Mapping[str, Any]) -> None:
        self._root = Path(package_dir).resolve()
        if not isinstance(grants, Mapping):
            raise PackageError("pilot grants must be a mapping", code="invalid_grant")
        manifest_path = self._root / "manifest.json"
        manifest = _load_json_file(manifest_path, missing_code="missing_manifest")
        if not isinstance(manifest, Mapping):
            raise PackageError("pilot manifest must be an object", code="invalid_package_schema")
        for field in (
            "package_id",
            "package_version",
            "schema_version",
            "ontology_version",
            "authorization",
            "approved_retention_expiry",
            "submissions",
        ):
            if field not in manifest:
                raise PackageError("pilot manifest is missing a required field", code="invalid_package_schema")
        for field in ("package_id", "package_version", "schema_version", "ontology_version"):
            if not _is_nonempty_str(manifest[field]):
                raise PackageError("pilot manifest identity fields must be non-empty", code="invalid_package_schema")
        if manifest["schema_version"] != "1":
            raise PackageError("unsupported pilot package schema version", code="invalid_package_schema_version")
        if not _is_iso_date(manifest["approved_retention_expiry"]):
            raise PackageError("approved retention expiry must be an ISO date", code="invalid_retention_expiry")
        authorization = manifest["authorization"]
        if not isinstance(authorization, Mapping):
            raise PackageError("pilot authorization must be an object", code="invalid_package_schema")
        for field in (
            "authorization_id",
            "policy_version",
            "assignment_id",
            "cohort_ids",
            "cross_cohort_authorized",
            "authorized_by",
            "authorized_on",
        ):
            if field not in authorization:
                raise PackageError("pilot authorization is incomplete", code="invalid_package_schema")
        for field in ("authorization_id", "policy_version", "assignment_id", "authorized_by"):
            if not _is_nonempty_str(authorization[field]):
                raise PackageError("pilot authorization fields must be non-empty", code="invalid_package_schema")
        if not _is_iso_date(authorization["authorized_on"]):
            raise PackageError("authorization date must be an ISO date", code="invalid_package_schema")
        if not isinstance(authorization["cross_cohort_authorized"], bool):
            raise PackageError("cross_cohort_authorized must be a boolean", code="invalid_package_schema")
        cohort_ids = authorization["cohort_ids"]
        if (
            not isinstance(cohort_ids, list)
            or not cohort_ids
            or any(not _is_nonempty_str(item) for item in cohort_ids)
        ):
            raise PackageError("authorization cohort_ids must be a non-empty list", code="invalid_package_schema")
        authorized_cohorts = set(cohort_ids)

        submissions = manifest["submissions"]
        if not isinstance(submissions, list):
            raise PackageError("pilot manifest submissions must be a list", code="invalid_package_schema")
        if not submissions:
            raise PackageError("pilot package has no submissions", code="invalid_package_schema")
        if len(submissions) > MAX_SUBMISSIONS:
            raise PackageError("pilot package exceeds the submission limit", code="aggregate_limit_exceeded")
        file_entries: dict[str, dict[str, Any]] = {}
        submission_ids: set[str] = set()
        paths: set[str] = set()
        total_bytes = 0
        oversized: set[str] = set()
        for submission in submissions:
            if not isinstance(submission, Mapping):
                raise PackageError("malformed pilot submission entry", code="invalid_package_schema")
            submission_id = submission.get("submission_id")
            cohort_id = submission.get("cohort_id")
            assignment_id = submission.get("assignment_id")
            author_key = submission.get("author_key")
            if not _is_nonempty_str(submission_id) or not _is_nonempty_str(cohort_id) or not _is_nonempty_str(assignment_id):
                raise PackageError("malformed pilot submission entry", code="invalid_package_schema")
            if author_key is not None and not _is_nonempty_str(author_key):
                raise PackageError("author_key must be absent or non-empty", code="invalid_package_schema")
            if submission_id in submission_ids:
                raise PackageError("duplicate submission_id in pilot package", code="duplicate_submission_id")
            submission_ids.add(submission_id)
            if cohort_id not in authorized_cohorts or assignment_id != authorization["assignment_id"]:
                raise PackageError("pilot submission is outside the authorized cohort/assignment", code="unauthorized_pilot_submission")
            files = submission.get("files")
            if not isinstance(files, list) or not files:
                raise PackageError("every pilot submission requires files", code="invalid_package_schema")
            for entry in files:
                if not isinstance(entry, Mapping):
                    raise PackageError("malformed pilot file entry", code="invalid_package_schema")
                file_id = entry.get("file_id")
                path = entry.get("path")
                media_type = entry.get("media_type")
                encoding = entry.get("encoding")
                byte_length = entry.get("byte_length")
                content_sha256 = entry.get("content_sha256")
                if not _is_nonempty_str(file_id):
                    raise PackageError("pilots require a file_id", code="invalid_package_schema")
                if file_id in file_entries:
                    raise PackageError("duplicate file_id in pilot package", code="duplicate_file_id")
                if not _is_nonempty_str(path) or not isinstance(media_type, str) or media_type not in ("text", "code", "mixed"):
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if not isinstance(encoding, str) or encoding.lower() not in ("utf-8", "utf8"):
                    raise PackageError("pilot files must declare UTF-8 encoding", code="invalid_encoding")
                if isinstance(byte_length, bool) or not isinstance(byte_length, int) or byte_length < 0:
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if not _is_sha256(content_sha256):
                    raise PackageError("malformed file content hash", code="invalid_package_schema")
                self._validate_relative_path(path)
                if path in paths:
                    raise PackageError("duplicate package path in pilot package", code="duplicate_package_path")
                paths.add(path)
                file_entries[file_id] = {
                    "file_id": file_id,
                    "path": path,
                    "media_type": media_type,
                    "encoding": "utf-8",
                    "byte_length": byte_length,
                    "content_sha256": content_sha256,
                    "submission_id": submission_id,
                }
                total_bytes += byte_length
                if byte_length > MAX_FILE_BYTES:
                    oversized.add(file_id)
        if total_bytes > MAX_TOTAL_BYTES:
            raise PackageError("pilot package exceeds the aggregate decoded byte limit", code="aggregate_limit_exceeded")

        # B-style PackageDigestManifest: required artifacts and every original file covered.
        digest_path = None
        for candidate_name in ("digest_manifest.json", "digests.json"):
            candidate = self._root / candidate_name
            if candidate.exists():
                digest_path = candidate
                break
        if digest_path is None:
            raise PackageError("pilot package digest manifest is missing", code="missing_digest_manifest")
        digests = _load_json_file(digest_path, missing_code="malformed_package")
        if not isinstance(digests, Mapping):
            raise PackageError("digest manifest is malformed", code="malformed_package")
        for field in ("package_id", "package_version", "package_sha256", "entries"):
            if field not in digests:
                raise PackageError("digest manifest is incomplete", code="malformed_package")
        if digests["package_id"] != manifest["package_id"] or digests["package_version"] != manifest["package_version"]:
            raise PackageError("digest manifest identity mismatch", code="digest_manifest_identity_mismatch")
        if not _is_sha256(digests["package_sha256"]):
            raise PackageError("package_sha256 must be a lowercase SHA-256", code="invalid_package_schema")
        entries = digests["entries"]
        if not isinstance(entries, Mapping) or not entries:
            raise PackageError("digest manifest entries are missing", code="malformed_package")
        for path, digest in entries.items():
            if not isinstance(path, str):
                raise PackageError("digest manifest paths must be strings", code="malformed_package")
            self._validate_relative_path(path)
            if not _is_sha256(digest):
                raise PackageError("digest manifest contains an invalid digest", code="invalid_package_schema")
        for required in REQUIRED_ARTIFACTS:
            if required not in entries:
                raise PackageError("digest manifest is missing a required artifact entry", code="missing_required_digest_entry")
        for entry in file_entries.values():
            recorded = entries.get(entry["path"])
            if recorded is None:
                raise PackageError("digest manifest is missing a file digest entry", code="missing_file_digest_entry")
            if recorded != entry["content_sha256"]:
                raise PackageError("digest manifest conflicts with manifest file hash", code="digest_mismatch")
        for required in REQUIRED_ARTIFACTS:
            required_path = self._root / required
            if not required_path.is_file():
                raise PackageError("required pilot package artifact is missing", code="missing_package_file")
            if sha256_hex(required_path.read_bytes()) != entries[required]:
                raise PackageError("pilot package artifact digest mismatch", code="digest_mismatch")

        permitted: set[str] = set()
        raw_permitted = grants.get("permitted_files", grants.get("file_ids"))
        if raw_permitted is None:
            raise PackageError("pilot grants must list permitted files", code="missing_grant")
        if isinstance(raw_permitted, str) or not isinstance(raw_permitted, Iterable):
            raise PackageError("pilot grants permitted_files must be a list", code="invalid_grant")
        for item in raw_permitted:
            if not isinstance(item, str):
                raise PackageError("pilot grant entries must be strings", code="invalid_grant")
            permitted.add(item)
        granted_ids = {file_id for file_id in file_entries if file_id in permitted}
        granted_paths = {entry["path"] for entry in file_entries.values() if entry["path"] in permitted}
        if not granted_ids and not granted_paths:
            raise PackageError("no granted pilot files are present in the package", code="missing_grant")
        grant_expiry = grants.get("approved_retention_expiry")
        if grant_expiry is None:
            raise PackageError("approved retention expiry is required", code="retention_not_approved")
        if not _is_iso_date(grant_expiry):
            raise PackageError("approved retention expiry must be an ISO date", code="invalid_retention_expiry")
        if grant_expiry != manifest["approved_retention_expiry"]:
            raise PackageError("pilot grant retention expiry conflicts with manifest", code="grant_mismatch")
        grant_authorization = grants.get("authorization_id")
        if grant_authorization is not None and grant_authorization != authorization["authorization_id"]:
            raise PackageError("pilot grant authorization conflicts with manifest", code="grant_mismatch")
        as_of_date = grants.get("as_of_date")
        if as_of_date is None:
            raise PackageError("explicit as_of_date retention context is required", code="retention_not_approved")
        if not _is_iso_date(as_of_date):
            raise PackageError("as_of_date must be an ISO date", code="invalid_as_of_date")
        if date.fromisoformat(as_of_date) >= date.fromisoformat(grant_expiry):
            raise PackageError("pilot package retention has expired", code="retention_expired")
        self._files = file_entries
        self._granted_ids = granted_ids
        self._granted_paths = granted_paths
        self._oversized = oversized
        self._manifest = manifest
        self.access_log: list[dict[str, str]] = []

    def _validate_relative_path(self, relative: str) -> None:
        if not relative or "\\" in relative or "\x00" in relative or any(ord(ch) < 32 for ch in relative):
            raise PackageError("pilot file path is not a safe package-relative path", code="path_escape")
        path = PurePosixPath(relative)
        if path.is_absolute() or any(part in ("", ".", "..") for part in path.parts):
            raise PackageError("pilot file path escapes the package", code="path_escape")

    def _resolve_path(self, relative: str) -> Path:
        self._validate_relative_path(relative)
        candidate = self._root.joinpath(*PurePosixPath(relative).parts)
        resolved = candidate.resolve(strict=False)
        try:
            resolved.relative_to(self._root)
        except ValueError as exc:
            raise PackageError("pilot file path escapes the package", code="path_escape") from exc
        return resolved

    @property
    def manifest(self) -> Mapping[str, Any]:
        return self._manifest

    def granted_file_ids(self) -> tuple[str, ...]:
        return tuple(
            sorted(
                file_id
                for file_id, entry in self._files.items()
                if file_id in self._granted_ids or entry["path"] in self._granted_paths
            )
        )

    def file_descriptor(self, file_id: str) -> Mapping[str, Any]:
        """Return a copy of the validated descriptor for a granted file (no content)."""
        entry = self._files.get(file_id)
        if entry is None:
            raise PackageError("requested pilot file is not in the package", code="missing_package_file")
        if file_id not in self._granted_ids and entry["path"] not in self._granted_paths:
            raise PackageError("requested pilot file is not granted", code="ungranted_package_path")
        return dict(entry)

    def resolve(self, file_id: str, *, start: int = 0, end: int | None = None) -> bytes:
        """Return verified immutable bytes (or requested byte range) for a granted file."""
        entry = self._files.get(file_id)
        if entry is None:
            self.access_log.append({"file_id": str(file_id), "outcome": "missing_package_file"})
            raise PackageError("requested pilot file is not in the package", code="missing_package_file")
        if file_id not in self._granted_ids and entry["path"] not in self._granted_paths:
            self.access_log.append({"file_id": file_id, "outcome": "ungranted_package_path"})
            raise PackageError("requested pilot file is not granted", code="ungranted_package_path")
        if file_id in self._oversized:
            self.access_log.append({"file_id": file_id, "outcome": "file_too_large"})
            raise PackageError("pilot file exceeds the per-file decoded size limit", code="file_too_large")
        path = self._resolve_path(entry["path"])
        try:
            raw = path.read_bytes()
        except OSError as exc:
            self.access_log.append({"file_id": file_id, "outcome": "missing_package_file"})
            raise PackageError("granted pilot file is missing", code="missing_package_file") from exc
        if len(raw) != entry["byte_length"]:
            self.access_log.append({"file_id": file_id, "outcome": "content_length_mismatch"})
            raise PackageError("pilot file length does not match manifest", code="content_length_mismatch")
        if sha256_hex(raw) != entry["content_sha256"]:
            self.access_log.append({"file_id": file_id, "outcome": "content_hash_mismatch"})
            raise PackageError("pilot file hash does not match manifest", code="content_hash_mismatch")
        try:
            raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            self.access_log.append({"file_id": file_id, "outcome": "invalid_utf8"})
            raise PackageError("pilot file is not valid UTF-8", code="invalid_utf8") from exc
        if isinstance(start, bool) or isinstance(end, bool) or not isinstance(start, int):
            raise PackageError("invalid byte range", code="invalid_offsets")
        limit = len(raw) if end is None else end
        if not isinstance(limit, int) or start < 0 or limit < start or limit > len(raw):
            raise PackageError("invalid byte range", code="invalid_offsets")
        self.access_log.append({"file_id": file_id, "outcome": "ok"})
        return raw[start:limit]
