"""Focused tests for the M1 structural encoder smoke runner (no scoring/evaluation)."""

from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

from homework_model import PilotPackageResolver, chunk_scalars, load_encoder, run_encoder_smoke
from homework_model.debug import default_artifact_dir, main as debug_main
from test_pilot_package import build_package, grants


class SmokeTests(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.root = build_package(
            Path(self._temp.name),
            files={"f1": b"hello world\n", "f2": ("word " * 80).encode("utf-8")},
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

    def test_smoke_is_structural_and_emits_no_scores_or_content(self) -> None:
        encoder = load_encoder(default_artifact_dir() / "encoder.json")
        resolver = PilotPackageResolver(self.root, grants())
        with mock.patch("homework_model.scoring.LinearScorer.score", side_effect=AssertionError("score must not be called")):
            result = run_encoder_smoke(resolver)
        self.assertTrue(result["ok"])
        self.assertEqual(result["files_read"], 2)
        self.assertEqual(result["encoder_artifact_sha256"], encoder.artifact_sha256)
        self.assertEqual(result["dimension"], encoder.artifact.dimension)
        self.assertTrue(all(result["structural_checks"].values()))
        chunks = len(chunk_scalars("hello world\n")) + len(chunk_scalars("word " * 80))
        self.assertEqual(result["chunks_encoded"], chunks)
        self.assertEqual(result["batches"], (chunks + 15) // 16)
        self.assertIn("latency_ms", result)
        self.assertIn("peak_memory_bytes", result)
        payload = json.dumps(result)
        self.assertNotIn("hello", payload)
        for forbidden in ("metrics", "average_precision", "candidates", "calibrated"):
            self.assertNotIn(forbidden, payload)

    def test_smoke_cli_reads_granted_package_only(self) -> None:
        grants_file = Path(self._temp.name) / "grants.json"
        grants_file.write_text(json.dumps(grants(permitted_files=["f1"])), encoding="utf-8")
        output = io.StringIO()
        with redirect_stdout(output):
            exit_code = debug_main(["smoke", "--package", str(self.root), "--grants", str(grants_file)])
        self.assertEqual(exit_code, 0)
        result = json.loads(output.getvalue())
        self.assertTrue(result["ok"])
        self.assertEqual(result["files_read"], 1)

    def test_smoke_cli_returns_typed_error_for_ungranted_file_cases(self) -> None:
        grants_file = Path(self._temp.name) / "grants-empty.json"
        grants_file.write_text(json.dumps({"permitted_files": ["nope"]}), encoding="utf-8")
        output = io.StringIO()
        with redirect_stdout(output):
            exit_code = debug_main(["smoke", "--package", str(self.root), "--grants", str(grants_file)])
        self.assertEqual(exit_code, 1)
        result = json.loads(output.getvalue())
        self.assertFalse(result["ok"])
        self.assertEqual(result["error"]["code"], "missing_grant")


if __name__ == "__main__":
    unittest.main()
