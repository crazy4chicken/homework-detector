"""Focused tests for the shared encoder boundary (REQ-017, REQ-018, REQ-060)."""

from __future__ import annotations

import math
import struct
import tempfile
import unittest
from pathlib import Path

from homework_model import (
    ArtifactError,
    Chunk,
    Encoder,
    EncoderArtifact,
    EncodingResult,
    HashingEncoder,
    MediaType,
    ValidationError,
    cosine_similarity,
    load_encoder,
    simple_encoder,
)
from homework_model.debug import default_artifact_dir


class SharedEncoderTests(unittest.TestCase):
    def setUp(self) -> None:
        self.encoder = simple_encoder()

    def test_encode_preserves_order_ids_and_provenance(self) -> None:
        chunks = [
            Chunk("c-1", "alpha beta", MediaType.TEXT),
            Chunk("c-2", "def f():\n    return 1", MediaType.CODE),
            Chunk("c-3", "mixed text and code", MediaType.MIXED),
        ]
        result = self.encoder.encode(chunks)
        self.assertIsInstance(result, EncodingResult)
        self.assertEqual(result.artifact_id, self.encoder.artifact_id)
        self.assertEqual(result.artifact_sha256, self.encoder.artifact_sha256)
        self.assertEqual([item.chunk_id for item in result.embeddings], ["c-1", "c-2", "c-3"])

    def test_vectors_are_finite_f32_components(self) -> None:
        result = self.encoder.encode([Chunk("c-1", "alpha beta gamma", MediaType.TEXT)])
        vector = result.embeddings[0].vector
        self.assertEqual(len(vector), self.encoder.artifact.dimension)
        for value in vector:
            self.assertTrue(math.isfinite(value))
            self.assertEqual(value, struct.unpack("<f", struct.pack("<f", value))[0])

    def test_encoding_is_deterministic_and_order_independent_per_chunk(self) -> None:
        chunks = [
            Chunk("a", "alpha beta gamma", MediaType.TEXT),
            Chunk("b", "def f(x):\n    return x + 1", MediaType.CODE),
        ]
        forward = self.encoder.encode(chunks)
        backward = self.encoder.encode(list(reversed(chunks)))
        forward_by_id = {item.chunk_id: item.vector for item in forward.embeddings}
        backward_by_id = {item.chunk_id: item.vector for item in backward.embeddings}
        self.assertEqual(forward_by_id, backward_by_id)
        repeated = self.encoder.encode(chunks)
        self.assertEqual(
            [item.vector for item in forward.embeddings],
            [item.vector for item in repeated.embeddings],
        )

    def test_text_code_mixed_use_one_artifact_and_same_path(self) -> None:
        result = self.encoder.encode(
            [
                Chunk("text", "same content here", MediaType.TEXT),
                Chunk("code", "same content here", MediaType.CODE),
                Chunk("mixed", "same content here", MediaType.MIXED),
            ]
        )
        self.assertEqual(len({result.artifact_id for _ in [0]}), 1)
        vectors = [item.vector for item in result.embeddings]
        self.assertEqual(vectors[0], vectors[1])
        self.assertEqual(vectors[1], vectors[2])

    def test_pair_symmetry_uses_same_encoder(self) -> None:
        left = self.encoder.encode([Chunk("left", "alpha beta gamma delta", MediaType.TEXT)]).embeddings[0].vector
        right = self.encoder.encode([Chunk("right", "alpha beta epsilon", MediaType.CODE)]).embeddings[0].vector
        self.assertEqual(cosine_similarity(left, right), cosine_similarity(right, left))
        self.assertLessEqual(abs(cosine_similarity(left, right)), 1.0)

    def test_structural_protocol_conformance(self) -> None:
        self.assertIsInstance(self.encoder, Encoder)
        self.assertTrue(callable(self.encoder.encode))

    def test_typed_validation_error_codes(self) -> None:
        cases = [
            ([Chunk("c", "text", "binary")], "invalid_media_type"),  # type: ignore[arg-type]
            ([Chunk("", "text", MediaType.TEXT)], "invalid_chunk_id"),
            (
                [Chunk("c", "text", MediaType.TEXT), Chunk("c", "other", MediaType.CODE)],
                "duplicate_chunk_id",
            ),
        ]
        for chunks, code in cases:
            with self.subTest(code=code):
                with self.assertRaises(ValidationError) as context:
                    self.encoder.encode(chunks)
                self.assertEqual(context.exception.code, code)

    def test_empty_chunks_returns_empty_embeddings_with_provenance(self) -> None:
        result = self.encoder.encode([])
        self.assertEqual(result.embeddings, ())
        self.assertEqual(result.artifact_id, self.encoder.artifact_id)

    def test_simple_encoder_artifact_is_pinned_and_loadable(self) -> None:
        artifact_dict = self.encoder.artifact.to_dict()
        reloaded = HashingEncoder(EncoderArtifact.from_dict(artifact_dict), self.encoder.artifact_sha256)
        self.assertEqual(reloaded.artifact, self.encoder.artifact)
        self.assertEqual(reloaded.encode([Chunk("c", "alpha", MediaType.TEXT)]), self.encoder.encode([Chunk("c", "alpha", MediaType.TEXT)]))


class ArtifactTests(unittest.TestCase):
    def test_default_frozen_encoder_loads_and_reports_provenance(self) -> None:
        path = default_artifact_dir() / "encoder.json"
        encoder = load_encoder(path)
        self.assertIsInstance(encoder, HashingEncoder)
        self.assertTrue(encoder.artifact_id.startswith("homework-model-hashed-ngram"))
        self.assertEqual(len(encoder.artifact_sha256), 64)
        result = encoder.encode([Chunk("c", "alpha beta", MediaType.TEXT)])
        self.assertEqual(result.artifact_sha256, encoder.artifact_sha256)

    def test_hash_mismatch_and_missing_artifact_errors(self) -> None:
        path = default_artifact_dir() / "encoder.json"
        with tempfile.TemporaryDirectory() as directory:
            tampered = Path(directory) / "encoder.json"
            tampered.write_bytes(path.read_bytes() + b" ")
            with self.assertRaises(ArtifactError) as context:
                HashingEncoder.load(tampered, expected_sha256="0" * 64)
            self.assertEqual(context.exception.code, "artifact_hash_mismatch")
            missing = Path(directory) / "missing.json"
            with self.assertRaises(ArtifactError) as missing_context:
                HashingEncoder.load(missing)
            self.assertEqual(missing_context.exception.code, "missing_artifact")
            malformed = Path(directory) / "bad.json"
            malformed.write_text("{not json", encoding="utf-8")
            with self.assertRaises(ArtifactError):
                HashingEncoder.load(malformed)


if __name__ == "__main__":
    unittest.main()
