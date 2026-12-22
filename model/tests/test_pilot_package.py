"""Focused tests for the read-only M1 lean package resolver."""

from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from homework_model import PackageError, PilotPackageResolver


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _canonical_bytes(value: Any) -> bytes:
    return json.dumps(
        value,
        ensure_ascii=False,
        separators=(",", ":"),
        allow_nan=False,
    ).encode("utf-8")


def write_json(root: Path, name: str, value: Any) -> bytes:
    data = _canonical_bytes(value)
    (root / name).write_bytes(data)
    return data


def _content_paths(manifest: dict[str, Any]) -> list[str]:
    paths = [
        entry["path"]
        for submission in manifest["submissions"]
        for entry in submission["files"]
    ]
    return sorted(paths)


def refresh_digests(root: Path) -> dict[str, Any]:
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    entries = {
        name: _sha((root / name).read_bytes())
        for name in (
            "manifest.json",
            "annotations.json",
            "companion_metadata.json",
            "content_manifest.json",
            "exchange.json",
            "split_proof.json",
        )
    }
    for path in _content_paths(manifest):
        entries[path] = _sha((root / path).read_bytes())
    entries = {path: entries[path] for path in sorted(entries)}
    payload = {
        "package_id": manifest["package_id"],
        "package_version": manifest["package_version"],
        "entries": entries,
    }
    digest_input = b"homework-datasets/package-digest/v1\n" + _canonical_bytes(payload)
    digests = {
        "package_id": manifest["package_id"],
        "package_version": manifest["package_version"],
        "package_sha256": _sha(digest_input),
        "entries": entries,
    }
    write_json(root, "digests.json", digests)
    return digests


def reseal_package(root: Path) -> None:
    """Recompute the split proof artifact digests and digests.json after a fixture mutation."""
    split_proof = json.loads((root / "split_proof.json").read_text(encoding="utf-8"))
    split_proof["exchange_sha256"] = _sha((root / "exchange.json").read_bytes())
    split_proof["metadata_sha256"] = _sha((root / "companion_metadata.json").read_bytes())
    split_proof["adjudication_sha256"] = _sha((root / "annotations.json").read_bytes())
    split_proof["content_manifest_sha256"] = _sha((root / "content_manifest.json").read_bytes())
    write_json(root, "split_proof.json", split_proof)
    refresh_digests(root)


def _base_split_proof(
    manifest: dict[str, Any],
    ontology_version: str,
) -> dict[str, Any]:
    package_kind = manifest["package_kind"]
    package_version = manifest["package_version"]
    proof: dict[str, Any] = {
        "policy_version": "grouped-split/1",
        "seed": "7",
        "ontology_version": ontology_version,
        "near_duplicate_version": "homework-datasets/near-duplicate/v1",
        "held_out_unit_kind": None,
    }
    if package_kind == "full":
        proof["held_out_example_ids"] = None
    proof.update(
        {
            "immutable_version": f"split-proof/{package_version}",
            "package_kind": package_kind,
            "exchange_sha256": "",
            "metadata_sha256": "",
            "adjudication_sha256": "",
            "content_manifest_sha256": "",
            "source_package_sha256": None if package_kind == "full" else "b" * 64,
            "source_split_proof_sha256": None if package_kind == "full" else "c" * 64,
        }
    )
    return proof


def build_package(
    root: Path,
    *,
    files: dict[str, bytes] | None = None,
    scope: dict | None = None,
    package_kind: str = "development_subset",
    author_keys: dict[str, str] | None = None,
) -> Path:
    files = files or {
        "f1": b"hello world\n",
        "f2": b"other stuff\n",
        "f3": b"\xff\xfe invalid utf8\n",
    }
    author_keys = author_keys or {}
    scope = scope or {"assignment_id": "assignment-1", "cohort_ids": ["cohort-1"]}
    ontology_version = "homework-ontology/1"
    package_id = "synthetic-unit-package"
    package_version = "1.0.0"
    schema_version = "3" if package_kind == "full" else "2"
    (root / "files").mkdir(parents=True, exist_ok=True)
    submissions = []
    for file_id, data in files.items():
        relative = f"files/{file_id}.txt"
        path = root / relative
        path.write_bytes(data)
        entry = {
            "submission_id": f"sub-{file_id}",
        }
        if file_id in author_keys:
            entry["author_key"] = author_keys[file_id]
        entry.update(
            {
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
        submissions.append(entry)
    submissions.sort(key=lambda item: item["submission_id"])
    for submission in submissions:
        submission["files"].sort(key=lambda item: item["path"])
    manifest = {
        "schema_version": schema_version,
        "package_id": package_id,
        "package_version": package_version,
        "package_kind": package_kind,
        "ontology_version": ontology_version,
        "scope": {
            "assignment_id": scope["assignment_id"],
            "cohort_ids": list(scope["cohort_ids"]),
            **{
                key: value
                for key, value in scope.items()
                if key not in ("assignment_id", "cohort_ids")
            },
        },
        "submissions": submissions,
    }
    write_json(root, "manifest.json", manifest)
    annotations = {
        "schema_version": "1",
        "ontology_version": ontology_version,
        "annotations": {},
        "conflict_resolutions": [],
    }
    companion: dict[str, Any] = {}
    content = {"entries": []}
    exchange = {"examples": []}
    write_json(root, "annotations.json", annotations)
    write_json(root, "companion_metadata.json", companion)
    write_json(root, "content_manifest.json", content)
    write_json(root, "exchange.json", exchange)
    split_proof = _base_split_proof(manifest, ontology_version)
    split_proof["exchange_sha256"] = _sha((root / "exchange.json").read_bytes())
    split_proof["metadata_sha256"] = _sha((root / "companion_metadata.json").read_bytes())
    split_proof["adjudication_sha256"] = _sha((root / "annotations.json").read_bytes())
    split_proof["content_manifest_sha256"] = _sha((root / "content_manifest.json").read_bytes())
    write_json(root, "split_proof.json", split_proof)
    refresh_digests(root)
    return root


def _rewrite_manifest(root: Path, mutate) -> dict[str, Any]:
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    mutate(manifest)
    write_json(root, "manifest.json", manifest)
    refresh_digests(root)
    return manifest


class PilotResolverTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_package(Path(self._temp.name))

    def tearDown(self) -> None:
        self._temp.cleanup()

    def test_resolves_lean_package_without_legacy_scope_or_grants(self) -> None:
        resolver = PilotPackageResolver(self.root)
        self.assertEqual(resolver.resolve("f1"), b"hello world\n")
        self.assertEqual(resolver.resolve("f1", start=6, end=11), b"world")
        self.assertEqual(resolver.file_ids(), ("f1", "f2", "f3"))
        self.assertEqual(resolver.file_descriptor("f1")["media_type"], "text")
        self.assertEqual(
            dict(resolver.manifest["scope"]),
            {"assignment_id": "assignment-1", "cohort_ids": ["cohort-1"]},
        )
        self.assertNotIn("scope_id", resolver.manifest["scope"])
        self.assertNotIn("cross_cohort_authorized", resolver.manifest["scope"])
        self.assertEqual(resolver.access_log[-1]["outcome"], "ok")

    def test_accepts_optional_author_key_in_strict_position(self) -> None:
        root = build_package(
            Path(self._temp.name) / "author",
            author_keys={"f1": "author-1"},
        )
        resolver = PilotPackageResolver(root)
        submission = resolver.manifest["submissions"][0]
        self.assertEqual(list(submission)[:2], ["submission_id", "author_key"])
        self.assertEqual(submission["author_key"], "author-1")
        self.assertEqual(resolver.resolve("f1"), b"hello world\n")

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
        # Keep the manifest canonical; path validation must reject it before digest reads.
        write_json(self.root, "manifest.json", manifest)
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "path_escape")

    def test_rejects_out_of_scope_and_allows_covered_cross_cohort(self) -> None:
        def out_of_scope(manifest: dict[str, Any]) -> None:
            manifest["submissions"][0]["cohort_id"] = "other-cohort"

        _rewrite_manifest(self.root, out_of_scope)
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "out_of_scope_submission")

        def out_of_assignment(manifest: dict[str, Any]) -> None:
            manifest["submissions"][0]["assignment_id"] = "assignment-2"

        _rewrite_manifest(self.root, out_of_assignment)
        with self.assertRaises(PackageError) as context:
            PilotPackageResolver(self.root)
        self.assertEqual(context.exception.code, "out_of_scope_submission")

        with tempfile.TemporaryDirectory() as directory:
            root = build_package(
                Path(directory),
                files={"f1": b"hello\n", "f2": b"other\n"},
                scope={"assignment_id": "assignment-1", "cohort_ids": ["cohort-1", "cohort-2"]},
            )

            def cover_second(manifest: dict[str, Any]) -> None:
                manifest["submissions"][1]["cohort_id"] = "cohort-2"

            _rewrite_manifest(root, cover_second)
            self.assertEqual(PilotPackageResolver(root).resolve("f2"), b"other\n")

            def uncover_second(manifest: dict[str, Any]) -> None:
                manifest["scope"]["cohort_ids"] = ["cohort-1"]

            _rewrite_manifest(root, uncover_second)
            with self.assertRaises(PackageError) as uncovered:
                PilotPackageResolver(root)
            self.assertEqual(uncovered.exception.code, "out_of_scope_submission")

    def test_rejects_invalid_schema_version_and_kind_pairing(self) -> None:
        cases = [
            (lambda manifest: manifest.update(schema_version="1"), "invalid_package_schema_version"),
            (lambda manifest: manifest.update(schema_version=None), "invalid_package_schema_version"),
            (lambda manifest: manifest.update(schema_version="3"), "invalid_package_schema_version"),
            (lambda manifest: manifest.update(package_kind="full"), "invalid_package_schema_version"),
            (lambda manifest: manifest.update(package_kind="unknown"), "invalid_package_schema"),
            (lambda manifest: manifest.update(package_kind=None), "invalid_package_schema"),
        ]
        for mutate, code in cases:
            with self.subTest(code=code):
                with tempfile.TemporaryDirectory() as directory:
                    root = build_package(Path(directory))
                    _rewrite_manifest(root, mutate)
                    with self.assertRaises(PackageError) as context:
                        PilotPackageResolver(root)
                    self.assertEqual(context.exception.code, code)

        full_root = build_package(Path(self._temp.name) / "full", package_kind="full")
        self.assertEqual(PilotPackageResolver(full_root).manifest["schema_version"], "3")

    def test_rejects_unknown_missing_and_removed_fields(self) -> None:
        cases = [
            lambda manifest: manifest.update(extra_field=True),
            lambda manifest: manifest.pop("scope"),
            lambda manifest: manifest["scope"].update(scope_id="scope-1"),
            lambda manifest: manifest["scope"].update(cross_cohort_authorized=True),
            lambda manifest: manifest["scope"].pop("assignment_id"),
            lambda manifest: manifest["submissions"][0].update(extra_key="x"),
            lambda manifest: manifest["submissions"][0]["files"][0].update(extra_key="x"),
            lambda manifest: manifest["submissions"][0]["files"][0].pop("content_sha256"),
        ]
        for index, mutate in enumerate(cases):
            with self.subTest(index=index):
                with tempfile.TemporaryDirectory() as directory:
                    root = build_package(Path(directory))
                    _rewrite_manifest(root, mutate)
                    with self.assertRaises(PackageError) as context:
                        PilotPackageResolver(root)
                    self.assertEqual(context.exception.code, "invalid_package_schema")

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

    def test_rejects_artifact_digest_and_package_digest_mismatch(self) -> None:
        (self.root / "exchange.json").write_bytes(b"{}")
        with self.assertRaises(PackageError) as artifact_mismatch:
            PilotPackageResolver(self.root)
        self.assertEqual(artifact_mismatch.exception.code, "digest_mismatch")

        with tempfile.TemporaryDirectory() as directory:
            root = build_package(Path(directory))
            digests = json.loads((root / "digests.json").read_text(encoding="utf-8"))
            digests["package_sha256"] = "0" * 64
            write_json(root, "digests.json", digests)
            with self.assertRaises(PackageError) as package_mismatch:
                PilotPackageResolver(root)
            self.assertEqual(package_mismatch.exception.code, "digest_mismatch")

    def test_rejects_unexpected_package_files_and_reserved_path_collision(self) -> None:
        extra = self.root / "unexpected.txt"
        extra.write_bytes(b"extra")
        with self.assertRaises(PackageError) as unexpected:
            PilotPackageResolver(self.root)
        self.assertEqual(unexpected.exception.code, "unexpected_package_file")
        extra.unlink()

        def mutate(manifest: dict[str, Any]) -> None:
            manifest["submissions"][0]["files"][0]["path"] = "digests.json"

        _rewrite_manifest(self.root, mutate)
        with self.assertRaises(PackageError) as reserved:
            PilotPackageResolver(self.root)
        self.assertEqual(reserved.exception.code, "path_escape")

    def test_oversized_file_is_isolated(self) -> None:
        def mutate(manifest: dict[str, Any]) -> None:
            manifest["submissions"][0]["files"][0]["byte_length"] = 1024 * 1024 + 1

        _rewrite_manifest(self.root, mutate)
        resolver = PilotPackageResolver(self.root)
        with self.assertRaises(PackageError) as oversized:
            resolver.resolve("f1")
        self.assertEqual(oversized.exception.code, "file_too_large")


if __name__ == "__main__":
    unittest.main()
