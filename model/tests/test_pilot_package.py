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


def build_package(root: Path, *, files: dict[str, bytes] | None = None) -> Path:
    files = files or {"f1": b"hello world\n", "f2": b"other stuff\n", "f3": b"\xff\xfe invalid utf8\n"}
    (root / "files").mkdir(parents=True, exist_ok=True)
    submissions = []
    digest_entries: dict[str, str] = {}
    for file_id, data in files.items():
        relative = f"files/{file_id}.txt"
        path = root / relative
        path.write_bytes(data)
        digest_entries[relative] = _sha(data)
        submissions.append(
            {
                "submission_id": f"sub-{file_id}",
                "author_key": None,
                "cohort_id": "cohort-1",
                "assignment_id": "assignment-1",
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
    required_artifacts = {
        "annotations.json": b"{}",
        "companion_metadata.json": b"{}",
        "exchange.json": b"{}",
        "split_proof.json": b"{}",
    }
    for name, data in required_artifacts.items():
        (root / name).write_bytes(data)
        digest_entries[name] = _sha(data)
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
    digest_manifest = {
        "package_id": "synthetic-unit-package",
        "package_version": "1.0.0",
        "package_sha256": "a" * 64,
        "entries": digest_entries,
    }
    (root / "digest_manifest.json").write_text(json.dumps(digest_manifest), encoding="utf-8")
    return root


def grants(**overrides):
    value = {
        "permitted_files": ["f1", "f2", "f3"],
        "approved_retention_expiry": "2027-01-01",
        "as_of_date": "2026-12-21",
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
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["submissions"][0]["files"][0]["path"] = "../outside.txt"
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(context.exception.code, "path_escape")

    def test_rejects_unauthorized_cohort_or_assignment(self) -> None:
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["submissions"][0]["cohort_id"] = "other-cohort"
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(context.exception.code, "unauthorized_pilot_submission")

    def test_rejects_invalid_package_schema_version(self) -> None:
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["schema_version"] = "2"
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(context.exception.code, "invalid_package_schema_version")

    def test_rejects_hash_mismatch_and_invalid_utf8(self) -> None:
        # Same byte length, different bytes: resolver must catch the hash mismatch.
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
        with self.assertRaises(PackageError) as no_retention:
            PilotPackageResolver(self.root, grants(as_of_date=None))
        self.assertEqual(no_retention.exception.code, "retention_not_approved")
        with self.assertRaises(PackageError) as expired:
            PilotPackageResolver(self.root, grants(as_of_date="2027-01-01"))
        self.assertEqual(expired.exception.code, "retention_expired")
        with self.assertRaises(PackageError) as invalid_date:
            PilotPackageResolver(self.root, grants(as_of_date="not-a-date"))
        self.assertEqual(invalid_date.exception.code, "invalid_as_of_date")

        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["submissions"][0]["files"][0]["byte_length"] = 1024 * 1024 + 1
        manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
        (self.root / "manifest.json").write_bytes(manifest_bytes)
        digest_manifest = json.loads((self.root / "digest_manifest.json").read_text(encoding="utf-8"))
        digest_manifest["entries"]["manifest.json"] = _sha(manifest_bytes)
        (self.root / "digest_manifest.json").write_text(json.dumps(digest_manifest), encoding="utf-8")
        resolver = PilotPackageResolver(self.root, grants(permitted_files=["f1"]))
        with self.assertRaises(PackageError) as oversized:
            resolver.resolve("f1")
        self.assertEqual(oversized.exception.code, "file_too_large")

    def test_requires_digest_manifest_and_required_artifacts(self) -> None:
        digest_path = self.root / "digest_manifest.json"
        digest_manifest = json.loads(digest_path.read_text(encoding="utf-8"))
        digest_manifest["entries"].pop("exchange.json")
        digest_path.write_text(json.dumps(digest_manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as missing_entry:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(missing_entry.exception.code, "missing_required_digest_entry")

        # Restore a valid digest manifest then tamper an artifact's digest.
        digest_manifest["entries"]["exchange.json"] = _sha((self.root / "exchange.json").read_bytes())
        digest_path.write_text(json.dumps(digest_manifest), encoding="utf-8")
        (self.root / "exchange.json").write_bytes(b'{"tampered":true}')
        with self.assertRaises(PackageError) as digest_mismatch:
            PilotPackageResolver(self.root, grants())
        self.assertEqual(digest_mismatch.exception.code, "digest_mismatch")


if __name__ == "__main__":
    unittest.main()
