"""Read-only M1 authorized pilot package resolver (datasets v1 rules).

A-owned standalone resolver: reads only granted pilot package files via
package-relative canonical paths, verifies UTF-8, byte length, SHA-256 and
optional byte ranges, and returns typed redacted errors. It never writes,
never performs network access, and never exposes locked-test content.
"""

from __future__ import annotations

import json
from collections.abc import Iterable, Mapping
from pathlib import Path, PurePosixPath
from typing import Any

from ._canonical import sha256_hex
from .errors import PackageError

__all__ = [
    "MAX_FILE_BYTES",
    "MAX_SUBMISSIONS",
    "MAX_TOTAL_BYTES",
    "PilotPackageResolver",
]

MAX_SUBMISSIONS = 500
MAX_FILE_BYTES = 1024 * 1024
MAX_TOTAL_BYTES = 32 * 1024 * 1024
_HEX = set("0123456789abcdef")


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and set(value) <= _HEX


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
        if not isinstance(manifest, Mapping) or manifest.get("schema_version") != "1":
            raise PackageError("unsupported or malformed pilot manifest", code="invalid_package_schema")
        for field in (
            "package_id",
            "package_version",
            "ontology_version",
            "authorization",
            "approved_retention_expiry",
            "submissions",
        ):
            if field not in manifest:
                raise PackageError("pilot manifest is missing a required field", code="invalid_package_schema")
        authorization = manifest["authorization"]
        if not isinstance(authorization, Mapping):
            raise PackageError("pilot authorization must be an object", code="invalid_package_schema")
        for field in ("authorization_id", "policy_version", "assignment_id", "cohort_ids", "authorized_by", "authorized_on"):
            if field not in authorization:
                raise PackageError("pilot authorization is incomplete", code="invalid_package_schema")
        if not isinstance(manifest["approved_retention_expiry"], str) or not manifest["approved_retention_expiry"]:
            raise PackageError("approved retention expiry is required", code="invalid_package_schema")

        submissions = manifest["submissions"]
        if not isinstance(submissions, list):
            raise PackageError("pilot manifest submissions must be a list", code="invalid_package_schema")
        if len(submissions) > MAX_SUBMISSIONS:
            raise PackageError("pilot package exceeds the submission limit", code="aggregate_limit_exceeded")
        file_entries: dict[str, dict[str, Any]] = {}
        submission_ids: set[str] = set()
        total_bytes = 0
        for submission in submissions:
            if not isinstance(submission, Mapping) or not isinstance(submission.get("submission_id"), str):
                raise PackageError("malformed pilot submission entry", code="invalid_package_schema")
            submission_id = submission["submission_id"]
            if submission_id in submission_ids:
                raise PackageError("duplicate submission_id in pilot package", code="duplicate_submission_id")
            submission_ids.add(submission_id)
            files = submission.get("files")
            if not isinstance(files, list):
                raise PackageError("malformed pilot files entry", code="invalid_package_schema")
            for entry in files:
                if not isinstance(entry, Mapping):
                    raise PackageError("malformed pilot file entry", code="invalid_package_schema")
                file_id = entry.get("file_id")
                path = entry.get("path")
                media_type = entry.get("media_type")
                encoding = entry.get("encoding")
                byte_length = entry.get("byte_length")
                content_sha256 = entry.get("content_sha256")
                if not isinstance(file_id, str) or not file_id:
                    raise PackageError("pilots require a file_id", code="invalid_package_schema")
                if file_id in file_entries:
                    raise PackageError("duplicate file_id in pilot package", code="duplicate_file_id")
                if not isinstance(path, str) or not isinstance(media_type, str) or media_type not in ("text", "code", "mixed"):
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if encoding not in ("utf-8", "UTF-8", "utf8") or not isinstance(byte_length, int) or byte_length < 0:
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if not _is_sha256(content_sha256):
                    raise PackageError("malformed file content hash", code="invalid_package_schema")
                self._validate_relative_path(path)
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
        if total_bytes > MAX_TOTAL_BYTES:
            raise PackageError("pilot package exceeds the aggregate decoded byte limit", code="aggregate_limit_exceeded")

        # Verify the digest manifest when present; it must at least cover the manifest and each file.
        digests_path = self._root / "digests.json"
        if digests_path.exists():
            digests = _load_json_file(digests_path, missing_code="malformed_package")
            if not isinstance(digests, Mapping):
                raise PackageError("digest manifest is malformed", code="malformed_package")
            entries = digests.get("files", digests)
            if not isinstance(entries, Mapping):
                raise PackageError("digest manifest is malformed", code="malformed_package")
            manifest_digest = entries.get("manifest.json")
            if manifest_digest is not None:
                if manifest_digest != sha256_hex(manifest_path.read_bytes()):
                    raise PackageError("manifest digest mismatch", code="package_digest_mismatch")
            for entry in file_entries.values():
                declared = entries.get(entry["path"])
                if declared is not None and declared != entry["content_sha256"]:
                    raise PackageError("digest manifest conflicts with file hash", code="content_hash_mismatch")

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
        if grant_expiry is not None and grant_expiry != manifest["approved_retention_expiry"]:
            raise PackageError("pilot grant retention expiry conflicts with manifest", code="grant_mismatch")
        grant_authorization = grants.get("authorization_id")
        if grant_authorization is not None and grant_authorization != authorization["authorization_id"]:
            raise PackageError("pilot grant authorization conflicts with manifest", code="grant_mismatch")
        self._files = file_entries
        self._granted_ids = granted_ids
        self._granted_paths = granted_paths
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
        return tuple(sorted(self._granted_ids))

    def resolve(self, file_id: str, *, start: int = 0, end: int | None = None) -> bytes:
        """Return verified immutable bytes (or requested byte range) for a granted file."""
        entry = self._files.get(file_id)
        if entry is None:
            self.access_log.append({"file_id": str(file_id), "outcome": "missing_package_file"})
            raise PackageError("requested pilot file is not in the package", code="missing_package_file")
        if file_id not in self._granted_ids and entry["path"] not in self._granted_paths:
            self.access_log.append({"file_id": file_id, "outcome": "ungranted_package_path"})
            raise PackageError("requested pilot file is not granted", code="ungranted_package_path")
        if entry["byte_length"] > MAX_FILE_BYTES:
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
