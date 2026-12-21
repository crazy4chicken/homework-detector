"""Python embedded-call surface checks: reuse, in-memory batches, no IO (REQ-018, REQ-060, M2-A1)."""

from __future__ import annotations

import builtins
import socket
import subprocess
import unittest
from unittest import mock

from homework_model import Chunk, MediaType, cosine_similarity
from homework_model.debug import default_artifact_dir, load_frozen_bundle
from homework_model.encoders import HashingEncoder


def forbidden(*args, **kwargs):  # pragma: no cover - must not be invoked
    raise AssertionError("model call attempted forbidden IO or process operation")


class EmbeddedCallSurfaceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.encoder, self.scorer, self.calibrator, self.manifest = load_frozen_bundle()
        self.chunks = [
            Chunk("left-0001", "def total_score(values):\n    return sum(values)", MediaType.CODE),
            Chunk("right-0001", "def total_score(items):\n    return sum(items)", MediaType.CODE),
            Chunk("text-0001", "shared encoder for text and code", MediaType.TEXT),
        ]

    def test_repeated_in_memory_batches_need_no_io_and_are_deterministic(self) -> None:
        with mock.patch.object(builtins, "open", forbidden), mock.patch.object(
            socket, "socket", forbidden
        ), mock.patch.object(subprocess, "Popen", forbidden):
            first = self.encoder.encode(self.chunks)
            second = self.encoder.encode(self.chunks)
            reversed_result = self.encoder.encode(list(reversed(self.chunks)))
            features = {name: 0.5 for name in self.scorer.feature_names}
            score_one = self.scorer.score(features)
            score_two = self.scorer.score(dict(reversed(list(features.items()))))
            outcome_one = self.calibrator.calibrate(score_one)
            outcome_two = self.calibrator.calibrate(score_two)
        self.assertEqual(first, second)
        self.assertEqual(score_one, score_two)
        self.assertEqual(outcome_one, outcome_two)
        by_id = {item.chunk_id: item.vector for item in first.embeddings}
        reversed_by_id = {item.chunk_id: item.vector for item in reversed_result.embeddings}
        self.assertEqual(by_id, reversed_by_id)
        self.assertEqual(
            cosine_similarity(by_id["left-0001"], by_id["right-0001"]),
            cosine_similarity(by_id["right-0001"], by_id["left-0001"]),
        )

    def test_loaded_instance_matches_fresh_standalone_instance(self) -> None:
        # A fresh instance loaded separately represents the standalone path; the
        # already-loaded persistent instance represents the embedded call surface.
        fresh = HashingEncoder.load(default_artifact_dir() / "encoder.json")
        self.assertEqual(fresh.encode(self.chunks), self.encoder.encode(self.chunks))
        self.assertEqual(fresh.artifact_sha256, self.encoder.artifact_sha256)
        # Same reusable object returns identical provenance and vectors across calls.
        before = self.encoder.encode(self.chunks)
        after = self.encoder.encode(self.chunks)
        self.assertEqual(before.embeddings[0].vector, after.embeddings[0].vector)
        self.assertEqual(before.artifact_id, self.manifest["artifacts"]["encoder"]["artifact_id"])


if __name__ == "__main__":
    unittest.main()
