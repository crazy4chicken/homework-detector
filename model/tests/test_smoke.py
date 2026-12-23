"""Focused tests for the M1 structural encoder smoke runner (no scoring/evaluation)."""

from __future__ import annotations

import hashlib
import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

from homework_model import (
    PackageError,
    PilotPackageResolver,
    ValidationError,
    chunk_scalars,
    load_encoder,
    run_encoder_smoke,
)
from homework_model.debug import default_artifact_dir, main as debug_main
from test_development_package import build_development_subset_package
from test_pilot_package import build_package, refresh_digests, reseal_package, write_json


class _DeviceEncoder:
    """Wrap a hashing encoder with a concrete resolved device for smoke tests."""

    def __init__(self, inner: object, device: str) -> None:
        self._inner = inner
        self.device = device

    @property
    def artifact_id(self) -> str:
        return self._inner.artifact_id  # type: ignore[attr-defined]

    @property
    def artifact_sha256(self) -> str:
        return self._inner.artifact_sha256  # type: ignore[attr-defined]

    def encode(self, chunks: object) -> object:
        return self._inner.encode(chunks)  # type: ignore[attr-defined]


class SmokeTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_development_subset_package(
            Path(self._temp.name),
            rows=[("e1", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-1")],
            file_contents={
                "sub-f1": b"hello world\n",
                "sub-f2": ("word " * 80).encode("utf-8"),
            },
        )

    def tearDown(self) -> None:
        self._temp.cleanup()

    def test_chunk_scalars_uses_256_scalars_with_64_overlap(self) -> None:
        chunks = chunk_scalars("x" * 300)
        self.assertEqual(len(chunks), 2)
        self.assertEqual(len(chunks[0]), 256)
        self.assertEqual(len(chunks[1]), 108)
        self.assertEqual(chunks[0][-64:], chunks[1][:64])
        self.assertEqual(chunk_scalars(""), [""])

    def test_smoke_is_structural_and_emits_no_scores(self) -> None:
        encoder = load_encoder(default_artifact_dir() / "encoder.json")
        resolver = PilotPackageResolver(self.root)
        with mock.patch("homework_model.scoring.LinearScorer.score", side_effect=AssertionError("score must not be called")):
            result = run_encoder_smoke(resolver)
        self.assertTrue(result["ok"])
        self.assertEqual(result["files_read"], 2)
        self.assertEqual(result["encoder_artifact_sha256"], encoder.artifact_sha256)
        self.assertEqual(result["device"], "cpu")
        self.assertEqual(result["dimension"], encoder.artifact.dimension)
        self.assertTrue(all(result["structural_checks"].values()))
        chunks = len(chunk_scalars("hello world\n")) + len(chunk_scalars("word " * 80))
        self.assertEqual(result["chunks_encoded"], chunks)
        self.assertEqual(result["batches"], (chunks + 15) // 16)
        self.assertIn("latency_ms", result)
        self.assertIn("peak_memory_bytes", result)
        payload = json.dumps(result)
        for forbidden in ("metrics", "average_precision", "candidates", "calibrated"):
            self.assertNotIn(forbidden, payload)

    def test_smoke_cli_reads_package_files(self) -> None:
        output = io.StringIO()
        with redirect_stdout(output):
            exit_code = debug_main(["smoke", "--package", str(self.root)])
        self.assertEqual(exit_code, 0)
        result = json.loads(output.getvalue())
        self.assertTrue(result["ok"])
        self.assertEqual(result["files_read"], 2)
        self.assertEqual(result["device"], "cpu")

    def test_smoke_cli_returns_typed_error_for_missing_package(self) -> None:
        output = io.StringIO()
        with redirect_stdout(output):
            exit_code = debug_main(["smoke", "--package", str(Path(self._temp.name) / "missing-package")])
        self.assertEqual(exit_code, 1)
        result = json.loads(output.getvalue())
        self.assertFalse(result["ok"])
        self.assertEqual(result["error"]["code"], "missing_manifest")

    def test_smoke_pretrained_records_resolved_device_not_auto(self) -> None:
        inner = load_encoder(default_artifact_dir() / "encoder.json")
        resolved = _DeviceEncoder(inner, "mps")
        package = Path(self._temp.name) / "snapshot"
        with mock.patch(
            "homework_model.pretrained.load_pretrained_encoder", return_value=resolved
        ) as loader:
            result = run_encoder_smoke(
                PilotPackageResolver(self.root), pretrained_encoder=package, device="auto"
            )
        loader.assert_called_once_with(package, device="auto")
        self.assertEqual(result["device"], "mps")
        self.assertTrue(result["ok"])

    def test_smoke_cli_passes_device_to_pretrained_loader(self) -> None:
        inner = load_encoder(default_artifact_dir() / "encoder.json")
        resolved = _DeviceEncoder(inner, "cuda")
        output = io.StringIO()
        with mock.patch(
            "homework_model.pretrained.load_pretrained_encoder", return_value=resolved
        ) as loader, redirect_stdout(output):
            exit_code = debug_main(
                [
                    "smoke",
                    "--package",
                    str(self.root),
                    "--pretrained-encoder",
                    "snapshot",
                    "--device",
                    "cuda",
                ]
            )
        self.assertEqual(exit_code, 0)
        loader.assert_called_once_with("snapshot", device="cuda")
        result = json.loads(output.getvalue())
        self.assertEqual(result["device"], "cuda")
        self.assertNotEqual(result["device"], "auto")

    def test_smoke_explicit_encoder_reports_device_and_rejects_conflict(self) -> None:
        inner = load_encoder(default_artifact_dir() / "encoder.json")
        resolver = PilotPackageResolver(self.root)
        result = run_encoder_smoke(resolver, encoder=_DeviceEncoder(inner, "mps"))
        self.assertEqual(result["device"], "mps")
        with self.assertRaises(ValidationError) as context:
            run_encoder_smoke(resolver, encoder=_DeviceEncoder(inner, "cpu"), device="mps")
        self.assertEqual(context.exception.code, "conflicting_device_selection")

    def test_smoke_rejects_invalid_or_unavailable_synthetic_device(self) -> None:
        resolver = PilotPackageResolver(self.root)
        with self.assertRaises(ValidationError) as invalid:
            run_encoder_smoke(resolver, device="tpu")
        self.assertEqual(invalid.exception.code, "invalid_device")
        with self.assertRaises(ValidationError) as unavailable:
            run_encoder_smoke(resolver, device="cuda")
        self.assertEqual(unavailable.exception.code, "device_unavailable")

    def test_smoke_cli_returns_typed_error_for_invalid_device(self) -> None:
        output = io.StringIO()
        with redirect_stdout(output):
            exit_code = debug_main(
                ["smoke", "--package", str(self.root), "--device", "tpu"]
            )
        self.assertEqual(exit_code, 1)
        result = json.loads(output.getvalue())
        self.assertFalse(result["ok"])
        self.assertEqual(result["error"]["code"], "invalid_device")

    def _assert_preflight_rejects(self, root: Path, code: str) -> None:
        resolver = PilotPackageResolver(root)
        with mock.patch.object(
            PilotPackageResolver,
            "resolve",
            side_effect=AssertionError("content read before preflight"),
        ):
            with self.assertRaises(PackageError) as context:
                run_encoder_smoke(resolver)
        self.assertEqual(context.exception.code, code)

    def test_smoke_preflight_rejects_full_test_and_held_out_inputs_before_reads(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            full_root = build_package(Path(directory) / "full", package_kind="full")
            self._assert_preflight_rejects(full_root, "not_development_subset")

        with tempfile.TemporaryDirectory() as directory:
            row_root = build_development_subset_package(Path(directory) / "test_row")
            exchange = json.loads((row_root / "exchange.json").read_text(encoding="utf-8"))
            exchange["examples"][0]["split"] = "test"
            write_json(row_root, "exchange.json", exchange)
            reseal_package(row_root)
            self._assert_preflight_rejects(row_root, "test_split_not_allowed")

        with tempfile.TemporaryDirectory() as directory:
            content_root = build_development_subset_package(Path(directory) / "test_content")
            content = json.loads((content_root / "content_manifest.json").read_text(encoding="utf-8"))
            content["entries"].append(
                {
                    "example_id": "test-only",
                    "side": "left",
                    "file_id": "f1",
                    "cohort_id": "cohort-1",
                    "content_sha256": hashlib.sha256(b"x").hexdigest(),
                    "byte_length": 1,
                }
            )
            content["entries"].sort(
                key=lambda entry: (entry["example_id"], entry["side"], entry["file_id"])
            )
            write_json(content_root, "content_manifest.json", content)
            reseal_package(content_root)
            self._assert_preflight_rejects(content_root, "test_split_not_allowed")

        with tempfile.TemporaryDirectory() as directory:
            held_root = build_development_subset_package(Path(directory) / "held_out")
            split_proof = json.loads((held_root / "split_proof.json").read_text(encoding="utf-8"))
            split_proof["held_out_example_ids"] = None
            write_json(held_root, "split_proof.json", split_proof)
            refresh_digests(held_root)
            self._assert_preflight_rejects(held_root, "test_split_not_allowed")

    def test_smoke_preflight_refuses_unreferenced_files_before_reads(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = build_development_subset_package(Path(directory) / "unreferenced_submission")
            data = b"unreferenced extra manifest file\n"
            (root / "files" / "f13.txt").write_bytes(data)
            manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
            manifest["submissions"].append(
                {
                    "submission_id": "sub-f13",
                    "cohort_id": "cohort-1",
                    "assignment_id": "assignment-1",
                    "files": [
                        {
                            "file_id": "f13",
                            "path": "files/f13.txt",
                            "media_type": "text",
                            "encoding": "utf-8",
                            "byte_length": len(data),
                            "content_sha256": hashlib.sha256(data).hexdigest(),
                        }
                    ],
                }
            )
            manifest["submissions"].sort(key=lambda entry: entry["submission_id"])
            write_json(root, "manifest.json", manifest)
            refresh_digests(root)
            self._assert_preflight_rejects(root, "test_split_not_allowed")

        with tempfile.TemporaryDirectory() as directory:
            root = build_development_subset_package(Path(directory) / "unreferenced_file")
            data = b"declared extra file missing from content coverage\n"
            (root / "files" / "f13.txt").write_bytes(data)
            manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
            submission = next(
                entry for entry in manifest["submissions"] if entry["submission_id"] == "sub-f1"
            )
            submission["files"].append(
                {
                    "file_id": "f13",
                    "path": "files/f13.txt",
                    "media_type": "text",
                    "encoding": "utf-8",
                    "byte_length": len(data),
                    "content_sha256": hashlib.sha256(data).hexdigest(),
                }
            )
            submission["files"].sort(key=lambda entry: entry["path"])
            write_json(root, "manifest.json", manifest)
            refresh_digests(root)
            self._assert_preflight_rejects(root, "missing_content_manifest_entry")

    def test_smoke_preflight_rejects_malformed_exchange_and_content_manifest(self) -> None:
        for name in ("exchange.json", "content_manifest.json"):
            with self.subTest(name=name):
                with tempfile.TemporaryDirectory() as directory:
                    root = build_development_subset_package(
                        Path(directory) / "malformed",
                        rows=[("e1", "sub-f1", "sub-f2", "unrelated_negative", "train", "g-1")],
                    )
                    (root / name).write_bytes(b"{not json")
                    reseal_package(root)
                    resolver = PilotPackageResolver(root)
                    with mock.patch.object(
                        PilotPackageResolver,
                        "resolve",
                        side_effect=AssertionError("content read before preflight"),
                    ):
                        with self.assertRaises(PackageError) as context:
                            run_encoder_smoke(resolver)
                    self.assertEqual(context.exception.code, "malformed_package")


if __name__ == "__main__":
    unittest.main()
