"""Focused tests for the read-only M1 authorized pilot resolver (datasets v1 rules)."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from homework_model import PackageError, PilotPackageResolver


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_package(
    root: Path,
    *,
    files: dict[str, bytes] | None = None,
    extra_entries: list[dict] | None = None,
    manifest_path_override: str | None = None,
) -> Path:
    files = files or {"f1": b"hello world\n", "f2": b"other stuff\n", "f3": b"\xff\xfe invalid utf8\n"}
    (root / "files").mkdir(parents=True, exist_ok=True)
    submissions = []
    digest_entries: dict[str, str] = {}
    for file_id, data in files.items():
        relative = manifest_path_override if manifest_path_override and file_id == "f1" else f"files/{file_id}.txt"
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        digest_entries[relative] = _sha(data)
        submissions.append(
            {
                "submission_id": f"sub-{file_id}",
                "files": [
                    {
                        "file_id": file_id,
                        "path": relative,
                        "media_type": "text",
                        "encoding": "utf-8",
                        "byte_length": len(data),
                        "content_sha256": _sha(data),
                    }
                ],
            }
        )
    for extra in extra_entries or []:
        submissions.append(extra)
    manifest = {
        "schema_version": "1",
        "package_id": "synthetic-unit-package",
        "package_version": "1.0.0",
        "ontology_version": "1.0.0",
        "authorization": {
            "authorization_id": "auth-1",
            "policy_version": "1",
            "assignment_id": "assignment-1",
            "cohort_ids": ["cohort-1"],
            "cross_cohort_authorized": False,
            "authorized_by": "test",
            "authorized_on": "2026-12-21",
        },
        "approved_retention_expiry": "2027-01-01",
        "submissions": submissions,
    }
    manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
    (root / "manifest.json").write_bytes(manifest_bytes)
    digest_entries["manifest.json"] = _sha(manifest_bytes)
    (root / "digests.json").write_text(json.dumps({"files": digest_entries}), encoding="utf-8")
    return root


def grants(**overrides):
    value = {
        "permitted_files": ["f1", "f2", "f3"],
        "approved_retention_expiry": "2027-01-01",
        "authorization_id": "auth-1",
    }
    value.update(overrides)
    return value


class PilotResolverTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_package(Path(self._temp.name))

    def tearDown(self) -> None:
        self._temp.cleanup()

    def test_resolves_granted_file_and_byte_range(self) -> None:
        resolver = PilotPackageResolver(self.root, grants())
        self.assertEqual(resolver.resolve("f1"), b"hello world\n")
        self.assertEqual(resolver.resolve("f1", start=6, end=11), b"world")
        self.assertEqual(resolver.granted_file_ids(), ("f1", "f2", "f3"))
        self.assertEqual(resolver.access_log[-1]["outcome"], "ok")
        self.assertNotIn("hello", json.dumps(resolver.access_log))

    def test_rejects_ungranted_missing_and_invalid_ranges(self) -> None:
        resolver = PilotPackageResolver(self.root, grants(permitted_files=["f1"]))
        with self.assertRaises(PackageError) as ungranted:
            resolver.resolve("f2")
        self.assertEqual(ungranted.exception.code, "ungranted_package_path")
        with self.assertRaises(PackageError) as missing:
            resolver.resolve("unknown")
        self.assertEqual(missing.exception.code, "missing_package_file")
        with self.assertRaises(PackageError) as offsets:
            resolver.resolve("f1", start=0, end=999)
        self.assertEqual(offsets.exception.code, "invalid_offsets")

    def test_rejects_path_escape_attempts(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            bad_root = build_package(Path(directory))
            manifest = json.loads((bad_root / "manifest.json").read_text(encoding="utf-8"))
            manifest["submissions"][0]["files"][0]["path"] = "../outside.txt"
            manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
            (bad_root / "manifest.json").write_bytes(manifest_bytes)
            digests = json.loads((bad_root / "digests.json").read_text(encoding="utf-8"))
            digests["files"]["manifest.json"] = _sha(manifest_bytes)
            (bad_root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")
            with self.assertRaises(PackageError) as context:
                PilotPackageResolver(bad_root, grants())
            self.assertEqual(context.exception.code, "path_escape")
        resolver = PilotPackageResolver(self.root, grants(permitted_files=["f1"]))
        with self.assertRaises(PackageError) as context2:
            resolver._validate_relative_path("/etc/passwd")
        self.assertEqual(context2.exception.code, "path_escape")

    def test_rejects_hash_mismatch_and_invalid_utf8(self) -> None:
        (self.root / "files" / "f1.txt").write_bytes(b"HELLO WORLD\n")
        resolver = PilotPackageResolver(self.root, grants())
        with self.assertRaises(PackageError) as mismatch:
            resolver.resolve("f1")
        self.assertEqual(mismatch.exception.code, "content_hash_mismatch")
        with self.assertRaises(PackageError) as invalid:
            resolver.resolve("f3")
        self.assertEqual(invalid.exception.code, "invalid_utf8")

    def test_rejects_missing_file_and_malformed_manifest(self) -> None:
        resolver = PilotPackageResolver(self.root, grants())
        (self.root / "files" / "f2.txt").unlink()
        with self.assertRaises(PackageError) as missing:
            resolver.resolve("f2")
        self.assertEqual(missing.exception.code, "missing_package_file")
        (self.root / "manifest.json").write_text("{not json", encoding="utf-8")
        with self.assertRaises(PackageError) as malformed:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(malformed.exception.code, "malformed_package")

    def test_rejects_grant_mismatch_missing_grant_and_oversized_file(self) -> None:
        with self.assertRaises(PackageError) as mismatch:
            PilotPackageResolver(self.root, grants(authorization_id="other"))
        self.assertEqual(mismatch.exception.code, "grant_mismatch")
        with self.assertRaises(PackageError) as missing:
            PilotPackageResolver(self.root, {"permitted_files": []})
        self.assertEqual(missing.exception.code, "missing_grant")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            files = {"f1": b"ok\n"}
            root.mkdir(parents=True, exist_ok=True)
            (root / "files").mkdir()
            (root / "files" / "f1.txt").write_bytes(b"ok\n")
            manifest = {
                "schema_version": "1",
                "package_id": "p",
                "package_version": "1",
                "ontology_version": "1",
                "authorization": {
                    "authorization_id": "auth-1",
                    "policy_version": "1",
                    "assignment_id": "a",
                    "cohort_ids": ["c"],
                    "authorized_by": "t",
                    "authorized_on": "2026-12-21",
                },
                "approved_retention_expiry": "2027-01-01",
                "submissions": [
                    {
                        "submission_id": "s",
                        "files": [
                            {
                                "file_id": "big",
                                "path": "files/f1.txt",
                                "media_type": "text",
                                "encoding": "utf-8",
                                "byte_length": 1024 * 1024 + 1,
                                "content_sha256": _sha(b"ok\n"),
                            }
                        ],
                    }
                ],
            }
            (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
            resolver = PilotPackageResolver(root, {"permitted_files": ["big"]})
            with self.assertRaises(PackageError) as oversized:
                resolver.resolve("big")
            self.assertEqual(oversized.exception.code, "file_too_large")


if __name__ == "__main__":
    unittest.main()
