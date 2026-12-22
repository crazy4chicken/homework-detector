"""Read-only M1 lean dataset package resolver.

Supports the approved lean package contract: full manifest ``schema_version``
``"3"`` / ``package_kind`` ``"full"`` and derived development subset
``schema_version`` ``"2"`` / ``package_kind`` ``"development_subset"``. The
declared scope is only ``assignment_id`` plus sorted ``cohort_ids``; there is no
authorization field. This resolver validates the manifest, digest manifest and
root artifact bytes; it does not interpret exchange, companion, annotation or
split-proof semantics, and content files are resolved lazily.
"""

from __future__ import annotations

import json
import os
from collections.abc import Mapping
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
    "content_manifest.json",
    "exchange.json",
    "split_proof.json",
)
_RESERVED_PATHS = frozenset(REQUIRED_ARTIFACTS) | frozenset({"digests.json"})
_MANIFEST_KEYS = (
    "schema_version",
    "package_id",
    "package_version",
    "package_kind",
    "ontology_version",
    "scope",
    "submissions",
)
_SCOPE_KEYS = ("assignment_id", "cohort_ids")
_FILE_KEYS = ("file_id", "path", "media_type", "encoding", "byte_length", "content_sha256")
_DIGEST_KEYS = ("package_id", "package_version", "package_sha256", "entries")
_SUBMISSION_KEYS = ("submission_id", "cohort_id", "assignment_id", "files")
_SUBMISSION_KEYS_WITH_AUTHOR = (
    "submission_id",
    "author_key",
    "cohort_id",
    "assignment_id",
    "files",
)
_HEX = set("0123456789abcdef")


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and set(value) <= _HEX


def _is_nonempty_str(value: Any) -> bool:
    return isinstance(value, str) and bool(value)


def _utf8_sorted(values: tuple[str, ...] | list[str]) -> list[str]:
    return sorted(values, key=lambda value: value.encode("utf-8"))


def _reject_duplicate_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def _reject_constant(value: str) -> Any:
    raise ValueError(f"non-finite JSON constant: {value}")


def _decode_json_bytes(raw: bytes) -> Any:
    try:
        return json.loads(
            raw.decode("utf-8"),
            object_pairs_hook=_reject_duplicate_pairs,
            parse_constant=_reject_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, ValueError) as exc:
        raise PackageError("pilot package JSON is malformed", code="malformed_package") from exc


def _load_json_file(path: Path, *, missing_code: str) -> Any:
    try:
        raw = path.read_bytes()
    except OSError as exc:
        raise PackageError("pilot package file is not readable", code=missing_code) from exc
    return _decode_json_bytes(raw)


def _quote_canonical(value: str) -> str:
    pieces = ['"']
    for character in value:
        if character == '"':
            pieces.append('\\"')
        elif character == "\\":
            pieces.append("\\\\")
        elif character == "\n":
            pieces.append("\\n")
        elif character == "\r":
            pieces.append("\\r")
        elif character == "\t":
            pieces.append("\\t")
        elif ord(character) < 0x20:
            pieces.append(f"\\u{ord(character):04x}")
        else:
            pieces.append(character)
    pieces.append('"')
    return "".join(pieces)


def _canonical_json_v1(value: Any) -> str:
    """Serialize parsed values with canonical JSON v1 member order preserved."""
    if value is None:
        return "null"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, int) and not isinstance(value, bool):
        return str(value)
    if isinstance(value, str):
        return _quote_canonical(value)
    if isinstance(value, list):
        return "[" + ",".join(_canonical_json_v1(item) for item in value) + "]"
    if isinstance(value, Mapping):
        return (
            "{"
            + ",".join(
                f"{_quote_canonical(str(key))}:{_canonical_json_v1(item)}"
                for key, item in value.items()
            )
            + "}"
        )
    raise PackageError("package digest preimage has unsupported JSON values", code="malformed_package")


def package_digest_bytes(package_id: str, package_version: str, entries: Mapping[str, str]) -> bytes:
    """Return canonical digest preimage bytes for ``digests.json``."""
    ordered_entries = {
        path: entries[path] for path in sorted(entries, key=lambda item: item.encode("utf-8"))
    }
    body = _canonical_json_v1(
        {
            "package_id": package_id,
            "package_version": package_version,
            "entries": ordered_entries,
        }
    )
    return b"homework-datasets/package-digest/v1\n" + body.encode("utf-8")


class PilotPackageResolver:
    """Validated read-only access to files of one lean dataset package."""

    def __init__(self, package_dir: str | Path) -> None:
        self._root = Path(package_dir).resolve()
        manifest_path = self._root / "manifest.json"
        try:
            manifest_raw = manifest_path.read_bytes()
        except OSError as exc:
            raise PackageError("pilot manifest is missing", code="missing_manifest") from exc
        manifest = _decode_json_bytes(manifest_raw)
        if not isinstance(manifest, Mapping):
            raise PackageError("pilot manifest must be an object", code="invalid_package_schema")
        if "schema_version" not in manifest:
            raise PackageError("pilot manifest is missing schema_version", code="invalid_package_schema")
        schema_version = manifest["schema_version"]
        if not isinstance(schema_version, str) or schema_version not in ("2", "3"):
            raise PackageError("unsupported pilot package schema version", code="invalid_package_schema_version")
        if list(manifest.keys()) != list(_MANIFEST_KEYS):
            raise PackageError("pilot manifest keys or member order are invalid", code="invalid_package_schema")
        package_kind = manifest["package_kind"]
        if not isinstance(package_kind, str) or package_kind not in ("full", "development_subset"):
            raise PackageError("unsupported package_kind", code="invalid_package_schema")
        expected_kind = "full" if schema_version == "3" else "development_subset"
        if package_kind != expected_kind:
            raise PackageError("schema_version and package_kind do not pair", code="invalid_package_schema_version")
        for field in ("package_id", "package_version", "ontology_version"):
            if not _is_nonempty_str(manifest[field]):
                raise PackageError("pilot manifest identity fields must be non-empty", code="invalid_package_schema")

        scope = manifest["scope"]
        if not isinstance(scope, Mapping) or list(scope.keys()) != list(_SCOPE_KEYS):
            raise PackageError(
                "pilot scope must contain only assignment_id and cohort_ids",
                code="invalid_package_schema",
            )
        if not _is_nonempty_str(scope["assignment_id"]):
            raise PackageError("pilot scope assignment_id must be non-empty", code="invalid_package_schema")
        cohort_ids = scope["cohort_ids"]
        if (
            not isinstance(cohort_ids, list)
            or not cohort_ids
            or any(not _is_nonempty_str(item) for item in cohort_ids)
            or len(set(cohort_ids)) != len(cohort_ids)
            or cohort_ids != _utf8_sorted(cohort_ids)
        ):
            raise PackageError(
                "scope cohort_ids must be a non-empty unique ascending list",
                code="invalid_package_schema",
            )
        authorized_cohorts = set(cohort_ids)

        submissions = manifest["submissions"]
        if not isinstance(submissions, list):
            raise PackageError("pilot manifest submissions must be a list", code="invalid_package_schema")
        if not submissions:
            raise PackageError("pilot package has no submissions", code="invalid_package_schema")
        if len(submissions) > MAX_SUBMISSIONS:
            raise PackageError("pilot package exceeds the submission limit", code="aggregate_limit_exceeded")
        file_entries: dict[str, dict[str, Any]] = {}
        submission_ids: list[str] = []
        submission_id_set: set[str] = set()
        paths: list[str] = []
        total_bytes = 0
        oversized: set[str] = set()
        for submission in submissions:
            if not isinstance(submission, Mapping):
                raise PackageError("malformed pilot submission entry", code="invalid_package_schema")
            keys = list(submission.keys())
            if keys not in (list(_SUBMISSION_KEYS), list(_SUBMISSION_KEYS_WITH_AUTHOR)):
                raise PackageError("pilot submission keys or member order are invalid", code="invalid_package_schema")
            submission_id = submission["submission_id"]
            cohort_id = submission["cohort_id"]
            assignment_id = submission["assignment_id"]
            if "author_key" in submission:
                author_key = submission["author_key"]
                if not _is_nonempty_str(author_key):
                    raise PackageError("author_key must be non-empty when present", code="invalid_package_schema")
            if not _is_nonempty_str(submission_id) or not _is_nonempty_str(cohort_id) or not _is_nonempty_str(assignment_id):
                raise PackageError("malformed pilot submission entry", code="invalid_package_schema")
            if submission_id in submission_id_set:
                raise PackageError("duplicate submission_id in pilot package", code="duplicate_submission_id")
            submission_id_set.add(submission_id)
            submission_ids.append(submission_id)
            if cohort_id not in authorized_cohorts or assignment_id != scope["assignment_id"]:
                raise PackageError("pilot submission is outside the declared scope", code="out_of_scope_submission")
            files = submission["files"]
            if not isinstance(files, list) or not files:
                raise PackageError("every pilot submission requires files", code="invalid_package_schema")
            submission_paths: list[str] = []
            for entry in files:
                if not isinstance(entry, Mapping) or list(entry.keys()) != list(_FILE_KEYS):
                    raise PackageError("malformed pilot file entry", code="invalid_package_schema")
                file_id = entry["file_id"]
                path = entry["path"]
                media_type = entry["media_type"]
                encoding = entry["encoding"]
                byte_length = entry["byte_length"]
                content_sha256 = entry["content_sha256"]
                if not _is_nonempty_str(file_id):
                    raise PackageError("pilots require a file_id", code="invalid_package_schema")
                if file_id in file_entries:
                    raise PackageError("duplicate file_id in pilot package", code="duplicate_file_id")
                if not _is_nonempty_str(path):
                    raise PackageError("malformed pilot file path", code="invalid_package_schema")
                if not isinstance(media_type, str) or media_type not in ("text", "code", "mixed"):
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if not isinstance(encoding, str) or encoding.lower() not in ("utf-8", "utf8"):
                    raise PackageError("pilot files must declare UTF-8 encoding", code="invalid_encoding")
                if isinstance(byte_length, bool) or not isinstance(byte_length, int) or byte_length < 0:
                    raise PackageError("malformed pilot file metadata", code="invalid_package_schema")
                if not _is_sha256(content_sha256):
                    raise PackageError("malformed file content hash", code="invalid_package_schema")
                self._validate_relative_path(path)
                if path in _RESERVED_PATHS:
                    raise PackageError("pilot file path collides with a root artifact", code="path_escape")
                if path in paths:
                    raise PackageError("duplicate package path in pilot package", code="duplicate_package_path")
                paths.append(path)
                submission_paths.append(path)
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
            if submission_paths != _utf8_sorted(submission_paths):
                raise PackageError("submission files must be sorted by path", code="invalid_package_schema")
        if submission_ids != _utf8_sorted(submission_ids):
            raise PackageError("submissions must be sorted by submission_id", code="invalid_package_schema")
        if total_bytes > MAX_TOTAL_BYTES:
            raise PackageError("pilot package exceeds the aggregate decoded byte limit", code="aggregate_limit_exceeded")

        digest_path = self._root / "digests.json"
        if not digest_path.exists():
            raise PackageError("pilot package digest manifest is missing", code="missing_digest_manifest")
        expected_entry_paths = set(REQUIRED_ARTIFACTS) | set(paths)
        allowed_files = expected_entry_paths | {"digests.json"}
        self._validate_package_file_set(allowed_files)

        digests = _load_json_file(digest_path, missing_code="missing_digest_manifest")
        if not isinstance(digests, Mapping) or list(digests.keys()) != list(_DIGEST_KEYS):
            raise PackageError("digest manifest is malformed", code="malformed_package")
        if digests["package_id"] != manifest["package_id"] or digests["package_version"] != manifest["package_version"]:
            raise PackageError("digest manifest identity mismatch", code="digest_manifest_identity_mismatch")
        if not _is_sha256(digests["package_sha256"]):
            raise PackageError("package_sha256 must be a lowercase SHA-256", code="invalid_package_schema")
        entries = digests["entries"]
        if not isinstance(entries, Mapping) or not entries:
            raise PackageError("digest manifest entries are missing", code="malformed_package")
        if list(entries.keys()) != _utf8_sorted(list(entries.keys())):
            raise PackageError("digest manifest entries must be sorted by path", code="malformed_package")
        for path, digest in entries.items():
            if not isinstance(path, str):
                raise PackageError("digest manifest paths must be strings", code="malformed_package")
            self._validate_relative_path(path)
            if not _is_sha256(digest):
                raise PackageError("digest manifest contains an invalid digest", code="invalid_package_schema")
        for required in REQUIRED_ARTIFACTS:
            if required not in entries:
                raise PackageError("digest manifest is missing a required artifact entry", code="missing_required_digest_entry")
        for path in paths:
            if path not in entries:
                raise PackageError("digest manifest is missing a file digest entry", code="missing_file_digest_entry")
        for path in entries:
            if path not in expected_entry_paths:
                raise PackageError("digest manifest contains an unexpected entry", code="digest_mismatch")
        for entry in file_entries.values():
            recorded = entries.get(entry["path"])
            if recorded is None:
                raise PackageError("digest manifest is missing a file digest entry", code="missing_file_digest_entry")
            if recorded != entry["content_sha256"]:
                raise PackageError("digest manifest conflicts with manifest file hash", code="digest_mismatch")
        artifact_bytes: dict[str, bytes] = {"manifest.json": manifest_raw}
        for required in REQUIRED_ARTIFACTS:
            if required == "manifest.json":
                raw = manifest_raw
            else:
                required_path = self._root / required
                if not required_path.is_file():
                    raise PackageError("required pilot package artifact is missing", code="missing_package_file")
                try:
                    raw = required_path.read_bytes()
                except OSError as exc:
                    raise PackageError("required pilot package artifact is not readable", code="missing_package_file") from exc
            if sha256_hex(raw) != entries[required]:
                raise PackageError("pilot package artifact digest mismatch", code="digest_mismatch")
            artifact_bytes[required] = raw
        expected_package_digest = sha256_hex(
            package_digest_bytes(manifest["package_id"], manifest["package_version"], entries)
        )
        if digests["package_sha256"] != expected_package_digest:
            raise PackageError("package_sha256 does not match digest preimage", code="digest_mismatch")
        if set(entries) != expected_entry_paths:
            raise PackageError("digest manifest does not cover the exact package file set", code="digest_mismatch")

        self._files = file_entries
        self._oversized = oversized
        self._manifest = manifest
        self._artifact_bytes = artifact_bytes
        self.access_log: list[dict[str, str]] = []

    def _validate_relative_path(self, relative: str) -> None:
        if not relative or "\\" in relative or "\x00" in relative or any(ord(ch) < 32 for ch in relative):
            raise PackageError("pilot file path is not a safe package-relative path", code="path_escape")
        if relative.startswith("/") or relative.endswith("/"):
            raise PackageError("pilot file path escapes the package", code="path_escape")
        for segment in relative.split("/"):
            if segment in ("", ".", ".."):
                raise PackageError("pilot file path escapes the package", code="path_escape")
        path = PurePosixPath(relative)
        if path.is_absolute() or any(part in ("", ".", "..") for part in path.parts):
            raise PackageError("pilot file path escapes the package", code="path_escape")

    def _validate_package_file_set(self, allowed_paths: set[str]) -> None:
        seen_files: set[str] = set()
        for current, directory_names, file_names in os.walk(self._root, followlinks=False):
            current_path = Path(current)
            for name in directory_names:
                candidate = current_path / name
                if candidate.is_symlink():
                    raise PackageError("pilot package contains a symlink", code="path_escape")
            for name in file_names:
                candidate = current_path / name
                if candidate.is_symlink():
                    raise PackageError("pilot package contains a symlink", code="path_escape")
                relative = candidate.relative_to(self._root).as_posix()
                if relative not in allowed_paths:
                    raise PackageError("pilot package contains an unexpected file", code="unexpected_package_file")
                seen_files.add(relative)
        required_files = set(REQUIRED_ARTIFACTS) | {"digests.json"}
        if not required_files <= seen_files:
            raise PackageError("required pilot package artifact is missing", code="missing_package_file")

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

    def artifact_bytes(self, name: str) -> bytes:
        """Return verified immutable bytes of a validated root JSON artifact."""
        raw = self._artifact_bytes.get(name)
        if raw is None:
            raise PackageError("requested root artifact is not available", code="missing_package_file")
        return raw

    def file_ids(self) -> tuple[str, ...]:
        return tuple(sorted(self._files))

    def file_descriptor(self, file_id: str) -> Mapping[str, Any]:
        """Return a copy of the validated descriptor."""
        entry = self._files.get(file_id)
        if entry is None:
            raise PackageError("requested pilot file is not in the package", code="missing_package_file")
        return dict(entry)

    def resolve(self, file_id: str, *, start: int = 0, end: int | None = None) -> bytes:
        """Return verified immutable bytes (or requested byte range) for a package file."""
        entry = self._files.get(file_id)
        if entry is None:
            self.access_log.append({"file_id": str(file_id), "outcome": "missing_package_file"})
            raise PackageError("requested pilot file is not in the package", code="missing_package_file")
        if file_id in self._oversized:
            self.access_log.append({"file_id": file_id, "outcome": "file_too_large"})
            raise PackageError("pilot file exceeds the per-file decoded size limit", code="file_too_large")
        path = self._resolve_path(entry["path"])
        try:
            raw = path.read_bytes()
        except OSError as exc:
            self.access_log.append({"file_id": file_id, "outcome": "missing_package_file"})
            raise PackageError("pilot file is missing", code="missing_package_file") from exc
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
