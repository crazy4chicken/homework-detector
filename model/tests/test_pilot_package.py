"""Focused tests for the read-only M1 trimmed datasets v1 package resolver."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from homework_model import PackageError, PilotPackageResolver


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build_package(root: Path, *, files: dict[str, bytes] | None = None, scope: dict | None = None) -> Path:
    files = files or {"f1": b"hello world\n", "f2": b"other stuff\n", "f3": b"\xff\xfe invalid utf8\n"}
    scope = scope or {
        "scope_id": "scope-1",
        "assignment_id": "assignment-1",
        "cohort_ids": ["cohort-1"],
        "cross_cohort_authorized": False,
    }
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
        "content_manifest.json": b'{"entries":[]}',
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
        "package_kind": "development_subset",
        "ontology_version": "homework-ontology/1",
        "scope": scope,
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
    (root / "digests.json").write_text(json.dumps(digest_manifest), encoding="utf-8")
    return root


class PilotResolverTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_package(Path(self._temp.name))

    def tearDown(self) -> None:
        self._temp.cleanup()

    def test_resolves_trimmed_package_without_grants_or_expiry(self) -> None:
        resolver = PilotPackageResolver(self.root)
        self.assertEqual(resolver.resolve("f1"), b"hello world\n")
        self.assertEqual(resolver.resolve("f1", start=6, end=11), b"world")
        self.assertEqual(resolver.file_ids(), ("f1", "f2", "f3"))
        self.assertEqual(resolver.granted_file_ids(), ("f1", "f2", "f3"))
        self.assertEqual(resolver.file_descriptor("f1")["media_type"], "text")
        self.assertEqual(resolver.manifest["scope"]["scope_id"], "scope-1")
        self.assertEqual(resolver.access_log[-1]["outcome"], "ok")
        self.assertNotIn("hello", json.dumps(resolver.access_log))

    def test_rejects_missing_unknown_and_invalid_ranges(self) -> None:
        resolver = PilotPackageResolver(self.root)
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
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "path_escape")

    def test_rejects_out_of_scope_and_unauthorized_cross_cohort(self) -> None:
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["submissions"][0]["cohort_id"] = "other-cohort"
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "out_of_scope_submission")

        with tempfile.TemporaryDirectory() as directory:
            root = build_package(
                Path(directory),
                files={"f1": b"hello\n", "f2": b"other\n"},
                scope={
                    "scope_id": "scope-2",
                    "assignment_id": "assignment-1",
                    "cohort_ids": ["cohort-1", "cohort-2"],
                    "cross_cohort_authorized": False,
                },
            )
            manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
            manifest["submissions"][1]["cohort_id"] = "cohort-2"
            manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
            (root / "manifest.json").write_bytes(manifest_bytes)
            digests = json.loads((root / "digests.json").read_text(encoding="utf-8"))
            digests["entries"]["manifest.json"] = _sha(manifest_bytes)
            (root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")
            with self.assertRaises(PackageError) as cross:
                PilotPackageResolver(root)
            self.assertEqual(cross.exception.code, "cross_cohort_unauthorized")
            scope = manifest["scope"]
            scope["cross_cohort_authorized"] = True
            manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
            (root / "manifest.json").write_bytes(manifest_bytes)
            digests["entries"]["manifest.json"] = _sha(manifest_bytes)
            (root / "digests.json").write_text(json.dumps(digests), encoding="utf-8")
            self.assertEqual(PilotPackageResolver(root).resolve("f2"), b"other\n")

    def test_rejects_invalid_schema_version_and_kind(self) -> None:
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["schema_version"] = "2"
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "invalid_package_schema_version")

    def test_rejects_hash_mismatch_and_invalid_utf8(self) -> None:
        (self.root / "files" / "f1.txt").write_bytes(b"HELLO WORLD\n")
        resolver = PilotPackageResolver(self.root)
        with self.assertRaises(PackageError) as mismatch:
            resolver.resolve("f1")
        self.assertEqual(mismatch.exception.code, "content_hash_mismatch")
        with self.assertRaises(PackageError) as invalid:
            resolver.resolve("f3")
        self.assertEqual(invalid.exception.code, "invalid_utf8")

    def test_rejects_missing_file_and_malformed_manifest(self) -> None:
        resolver = PilotPackageResolver(self.root)
        (self.root / "files" / "f2.txt").unlink()
        with self.assertRaises(PackageError) as missing:
            resolver.resolve("f2")
        self.assertEqual(missing.exception.code, "missing_package_file")
        (self.root / "manifest.json").write_text("{not json", encoding="utf-8")
        with self.assertRaises(PackageError) as malformed:
            PilotPackageResolver(self.root)
        self.assertEqual(malformed.exception.code, "malformed_package")

    def test_requires_digest_manifest_and_required_artifacts(self) -> None:
        digest_path = self.root / "digests.json"
        digest_manifest = json.loads(digest_path.read_text(encoding="utf-8"))
        digest_manifest["entries"].pop("exchange.json")
        digest_path.write_text(json.dumps(digest_manifest), encoding="utf-8")
        with self.assertRaises(PackageError) as missing_entry:
            PilotPackageResolver(self.root)
        self.assertEqual(missing_entry.exception.code, "missing_required_digest_entry")

    def test_oversized_file_is_isolated(self) -> None:
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        manifest["submissions"][0]["files"][0]["byte_length"] = 1024 * 1024 + 1
        manifest_bytes = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode("utf-8")
        (self.root / "manifest.json").write_bytes(manifest_bytes)
        digest_manifest = json.loads((self.root / "digests.json").read_text(encoding="utf-8"))
        digest_manifest["entries"]["manifest.json"] = _sha(manifest_bytes)
        (self.root / "digests.json").write_text(json.dumps(digest_manifest), encoding="utf-8")
        resolver = PilotPackageResolver(self.root)
        with self.assertRaises(PackageError) as oversized:
            resolver.resolve("f1")
        self.assertEqual(oversized.exception.code, "file_too_large")


if __name__ == "__main__":
    unittest.main()
