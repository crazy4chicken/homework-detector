mod common;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use homework_core::embedding::{
    ArtifactSpec, ENCODE_BATCH_SIZE, EmbeddedModel, EncoderSpec, V1_SCORING_FEATURE_NAMES,
    chunks_for_prepared_file, chunks_for_prepared_submission, cosine_similarity,
    encode_prepared_submission,
};
use homework_core::lexical::PreparedSubmission;
use homework_core::{Chunk, MediaType, ModelBoundary};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

const ENCODER_ID: &str = "homework-model-hashed-ngram-shared-encoder@1.0.0";
const ENCODER_SHA: &str = "02122716a4911ea0a8d3482be57588d2793c3983e12f914e9b4e7f4c1be4cbf2";
const SCORER_ID: &str = "homework-model-logistic-scorer@1.1.0";
const SCORER_SHA: &str = "a0a335042780925a4e61ff2d9866f56d78815bad7729ce21a333a354f39fda7b";
const ATOL: f64 = 1e-6;
const RTOL: f64 = 1e-5;

const S01: &str = "def total_score(values):\n    result = 0\n    for value in values:\n        result += value * 2\n    return result\n";
const S02: &str = "def total_score(items):\n  result = 0\n  for item in items:\n      result += item * 2\n  return result\n";
const S06: &str = "The quick brown fox jumps over the lazy dog near the quiet river while the sun sets behind the hills.";
const S07: &str = "The quick brown fox jumps over the lazy dog near the quiet river while the sun slowly sets behind the green hills.";
const EXPECTED_COSINE_S01_S02: f64 = 0.7489371879100915;
const EXPECTED_COSINE_S06_S07: f64 = 0.9015831709852983;
const EXPECTED_RAW_SCORE_T01: f64 = 1.5037412804004822;

fn model_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../model")
        .join(relative)
}

fn encoder_spec() -> ArtifactSpec {
    ArtifactSpec::new(
        model_path("artifacts/encoder.json"),
        ENCODER_ID,
        ENCODER_SHA,
    )
    .expect("pinned encoder artifact spec must be valid")
}

fn hashing_encoder_spec() -> EncoderSpec {
    EncoderSpec::Hashing(encoder_spec())
}

fn scorer_spec() -> ArtifactSpec {
    ArtifactSpec::new(model_path("artifacts/scorer.json"), SCORER_ID, SCORER_SHA)
        .expect("pinned scorer artifact spec must be valid")
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    let tolerance = ATOL + RTOL * actual.abs().max(expected.abs());
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: actual {actual} expected {expected} tolerance {tolerance}"
    );
}

fn sample_chunks() -> Vec<Chunk> {
    let mut chunks = vec![
        Chunk {
            chunk_id: "chunk-0000".to_owned(),
            text: "def total_score(values):\n    return sum(values)\n".to_owned(),
            media_type: MediaType::Code,
        },
        Chunk {
            chunk_id: "chunk-0001".to_owned(),
            text: "The quick brown fox jumps over the lazy dog.".to_owned(),
            media_type: MediaType::Text,
        },
        Chunk {
            chunk_id: "chunk-0002".to_owned(),
            text: "mixed text and code: for value in values: result += value".to_owned(),
            media_type: MediaType::Mixed,
        },
        Chunk {
            chunk_id: "chunk-0003".to_owned(),
            text: String::new(),
            media_type: MediaType::Text,
        },
        Chunk {
            chunk_id: "chunk-0004".to_owned(),
            text: "Café — 数据 science naïve".to_owned(),
            media_type: MediaType::Text,
        },
    ];
    for index in 5..18 {
        let media_type = match index % 3 {
            0 => MediaType::Text,
            1 => MediaType::Code,
            _ => MediaType::Mixed,
        };
        chunks.push(Chunk {
            chunk_id: format!("chunk-{index:04}"),
            text: format!("deterministic paragraph {index} about hashing and vectors"),
            media_type,
        });
    }
    chunks
}

fn reference_module<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    match PyModule::import(py, "homework_model") {
        Ok(module) => Ok(module),
        Err(original) => {
            let sys = PyModule::import(py, "sys")?;
            let path = sys.getattr("path")?;
            let rendered = model_path("src")
                .canonicalize()
                .unwrap_or_else(|_| model_path("src"))
                .to_string_lossy()
                .into_owned();
            let present = path
                .call_method1("__contains__", (rendered.as_str(),))?
                .extract::<bool>()?;
            if !present {
                path.call_method1("insert", (0usize, rendered.as_str()))?;
            }
            PyModule::import(py, "homework_model").map_err(|_| original)
        }
    }
}

fn python_reference_encode(chunks: &[Chunk]) -> Vec<(String, Vec<f64>)> {
    Python::initialize();
    Python::attach(|py| -> PyResult<Vec<(String, Vec<f64>)>> {
        let module = reference_module(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("expected_sha256", ENCODER_SHA)?;
        let encoder_path = model_path("artifacts/encoder.json")
            .to_string_lossy()
            .into_owned();
        let encoder = module
            .getattr("load_encoder")?
            .call((encoder_path,), Some(&kwargs))?;
        let chunk_class = module.getattr("Chunk")?;
        let media_class = module.getattr("MediaType")?;
        let media_text = media_class.getattr("TEXT")?;
        let media_code = media_class.getattr("CODE")?;
        let media_mixed = media_class.getattr("MIXED")?;
        let py_chunks = PyList::empty(py);
        for chunk in chunks {
            let media = match chunk.media_type {
                MediaType::Text => media_text.clone(),
                MediaType::Code => media_code.clone(),
                MediaType::Mixed => media_mixed.clone(),
            };
            let item = chunk_class.call1((chunk.chunk_id.as_str(), chunk.text.as_str(), media))?;
            py_chunks.append(item)?;
        }
        let result = encoder.call_method1("encode", (py_chunks,))?;
        let mut vectors = Vec::new();
        for item in result.getattr("embeddings")?.try_iter()? {
            let item = item?;
            let chunk_id: String = item.getattr("chunk_id")?.extract()?;
            let mut vector = Vec::new();
            for component in item.getattr("vector")?.try_iter()? {
                vector.push(component?.extract::<f64>()?);
            }
            vectors.push((chunk_id, vector));
        }
        Ok(vectors)
    })
    .expect("standalone Python encoder reference must succeed")
}

fn python_reference_cosine(left: &[f32], right: &[f32]) -> f64 {
    Python::initialize();
    Python::attach(|py| -> PyResult<f64> {
        let module = reference_module(py)?;
        let left_values = PyList::new(py, left.iter().copied().collect::<Vec<f32>>())?;
        let right_values = PyList::new(py, right.iter().copied().collect::<Vec<f32>>())?;
        module
            .getattr("cosine_similarity")?
            .call1((left_values, right_values))?
            .extract()
    })
    .expect("standalone Python cosine reference must succeed")
}

fn python_fixture_reference(
    left: &str,
    right: &str,
    media_type: &str,
) -> (BTreeMap<String, f64>, f64) {
    Python::initialize();
    Python::attach(|py| -> PyResult<(BTreeMap<String, f64>, f64)> {
        let module = reference_module(py)?;
        let encoder_kwargs = PyDict::new(py);
        encoder_kwargs.set_item("expected_sha256", ENCODER_SHA)?;
        let encoder_path = model_path("artifacts/encoder.json")
            .to_string_lossy()
            .into_owned();
        let encoder = module
            .getattr("load_encoder")?
            .call((encoder_path,), Some(&encoder_kwargs))?;
        let feature_kwargs = PyDict::new(py);
        feature_kwargs.set_item("media_type", media_type)?;
        let features_object = module
            .getattr("extract_pair_features")?
            .call((encoder, left, right), Some(&feature_kwargs))?;
        let mut features = BTreeMap::new();
        for item in features_object.call_method0("items")?.try_iter()? {
            let (name, value): (String, f64) = item?.extract()?;
            features.insert(name, value);
        }
        let scorer_kwargs = PyDict::new(py);
        scorer_kwargs.set_item("expected_sha256", SCORER_SHA)?;
        let scorer_path = model_path("artifacts/scorer.json")
            .to_string_lossy()
            .into_owned();
        let scorer = module
            .getattr("LinearScorer")?
            .getattr("load")?
            .call((scorer_path,), Some(&scorer_kwargs))?;
        let score: f64 = scorer
            .call_method1("score", (features_object,))?
            .extract()?;
        Ok((features, score))
    })
    .expect("standalone Python fixture reference must succeed")
}

#[test]
fn encoder_matches_direct_standalone_reference_and_preserves_order() {
    let adapter =
        EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("encoder artifact loads");
    let encoder = adapter.encoder_identity();
    assert_eq!(encoder.artifact_id, ENCODER_ID);
    assert_eq!(encoder.artifact_sha256, ENCODER_SHA);
    assert_eq!(encoder.version, "1.0.0");
    assert_eq!(encoder.model_revision, None);
    assert_eq!(encoder.device, None);
    assert_eq!(encoder.normalization, "nfkc-casefold-whitespace-v1");
    assert_eq!(encoder.pooling, "l2-normalized-mean");
    assert_eq!(encoder.dimension, 64);

    let runtime = adapter.runtime_identity();
    assert_eq!(runtime.implementation, "cpython");
    assert_eq!(runtime.major, 3);
    assert_eq!(runtime.minor, 12);
    assert_eq!(runtime.model_package_version, "0.2.0");
    assert!(adapter.is_parity_python());
    assert_eq!(runtime.python_version, format!("3.12.{}", runtime.micro));

    let identity = adapter.verified_identity();
    assert_eq!(identity.encoder_id, ENCODER_ID);
    assert_eq!(identity.encoder_sha256, ENCODER_SHA);
    assert_eq!(identity.encoder_version, "1.0.0");
    assert_eq!(identity.model_revision, None);
    assert_eq!(identity.device, None);
    assert_eq!(identity.scorer, None);
    assert!(!identity.scorer_v1);
    assert_eq!(
        identity.runtime,
        format!(
            "{}-{}-homework-model-{}",
            runtime.implementation, runtime.python_version, runtime.model_package_version
        )
    );

    let chunks = sample_chunks();
    assert!(chunks.len() > ENCODE_BATCH_SIZE);
    let first = adapter.encode(&chunks).expect("chunks encode");
    let second = adapter.encode_chunks(&chunks).expect("chunks re-encode");
    assert_eq!(first, second);
    assert_eq!(first.artifact_id, ENCODER_ID);
    assert_eq!(first.artifact_sha256, ENCODER_SHA);
    assert_eq!(first.embeddings.len(), chunks.len());
    for (chunk, embedding) in chunks.iter().zip(&first.embeddings) {
        assert_eq!(chunk.chunk_id, embedding.chunk_id);
        assert_eq!(embedding.vector.len(), 64);
        assert!(embedding.vector.iter().all(|value| value.is_finite()));
    }

    let reversed_chunks: Vec<Chunk> = chunks.iter().rev().cloned().collect();
    let reversed = adapter
        .encode(&reversed_chunks)
        .expect("reversed chunks encode");
    let by_id: HashMap<&str, &Vec<f32>> = first
        .embeddings
        .iter()
        .map(|embedding| (embedding.chunk_id.as_str(), &embedding.vector))
        .collect();
    for embedding in &reversed.embeddings {
        let expected = by_id
            .get(embedding.chunk_id.as_str())
            .expect("reversed chunk ID must match an original chunk ID");
        assert_eq!(&embedding.vector, *expected);
    }

    let empty = adapter.encode(&[]).expect("empty batch encodes");
    assert!(empty.embeddings.is_empty());
    assert_eq!(empty.artifact_id, ENCODER_ID);
    assert_eq!(empty.artifact_sha256, ENCODER_SHA);

    let reference = python_reference_encode(&chunks);
    assert_eq!(reference.len(), first.embeddings.len());
    for (embedding, (reference_id, reference_vector)) in first.embeddings.iter().zip(reference) {
        assert_eq!(embedding.chunk_id, reference_id);
        assert_eq!(embedding.vector.len(), reference_vector.len());
        for (actual, expected) in embedding.vector.iter().zip(reference_vector) {
            assert_close(
                f64::from(*actual),
                expected,
                "embedded encoder vector versus standalone Python reference",
            );
        }
    }
}

#[test]
fn precomputed_fixture_cosines_and_scores_match_and_synthetic_scorer_is_parity_only() {
    let adapter = EmbeddedModel::load(hashing_encoder_spec(), Some(scorer_spec()))
        .expect("encoder and scorer artifacts load");
    let scorer_identity = adapter.scorer_identity().expect("scorer identity recorded");
    assert_eq!(scorer_identity.artifact_id, SCORER_ID);
    assert_eq!(scorer_identity.artifact_sha256, SCORER_SHA);
    assert_eq!(scorer_identity.version, "1.1.0");
    assert!(!scorer_identity.compatibility.is_v1_compatible());
    let compatibility = adapter
        .scorer_compatibility()
        .expect("loaded scorer has compatibility classification");
    assert!(!compatibility.is_v1_compatible());

    let identity = adapter.verified_identity();
    assert_eq!(identity.encoder_id, ENCODER_ID);
    assert_eq!(identity.encoder_sha256, ENCODER_SHA);
    assert_eq!(identity.encoder_version, "1.0.0");
    assert_eq!(
        identity.scorer,
        Some((
            SCORER_ID.to_owned(),
            SCORER_SHA.to_owned(),
            "1.1.0".to_owned()
        ))
    );
    assert!(!identity.scorer_v1);
    let runtime = adapter.runtime_identity();
    assert_eq!(
        identity.runtime,
        format!(
            "{}-{}-homework-model-{}",
            runtime.implementation, runtime.python_version, runtime.model_package_version
        )
    );

    let encoded = adapter
        .encode(&[
            Chunk {
                chunk_id: "left".to_owned(),
                text: S01.to_owned(),
                media_type: MediaType::Code,
            },
            Chunk {
                chunk_id: "right".to_owned(),
                text: S02.to_owned(),
                media_type: MediaType::Code,
            },
        ])
        .expect("fixture code pair encodes");
    assert_eq!(encoded.embeddings.len(), 2);
    let code_cosine =
        cosine_similarity(&encoded.embeddings[0].vector, &encoded.embeddings[1].vector)
            .expect("cosine valid");
    assert_close(
        code_cosine,
        EXPECTED_COSINE_S01_S02,
        "precomputed fixture s01/s02 cosine",
    );
    let reference_code_cosine =
        python_reference_cosine(&encoded.embeddings[0].vector, &encoded.embeddings[1].vector);
    assert_close(
        code_cosine,
        reference_code_cosine,
        "cosine helper versus standalone Python cosine",
    );

    let fox = adapter
        .encode(&[
            Chunk {
                chunk_id: "left".to_owned(),
                text: S06.to_owned(),
                media_type: MediaType::Text,
            },
            Chunk {
                chunk_id: "right".to_owned(),
                text: S07.to_owned(),
                media_type: MediaType::Text,
            },
        ])
        .expect("fixture text pair encodes");
    let fox_cosine = cosine_similarity(&fox.embeddings[0].vector, &fox.embeddings[1].vector)
        .expect("cosine valid");
    assert_close(
        fox_cosine,
        EXPECTED_COSINE_S06_S07,
        "precomputed fixture s06/s07 cosine",
    );

    let (features, reference_score) = python_fixture_reference(S01, S02, "code");
    assert_eq!(features.len(), V1_SCORING_FEATURE_NAMES.len());
    assert_close(
        reference_score,
        EXPECTED_RAW_SCORE_T01,
        "precomputed standalone fixture raw score",
    );
    let adapter_score = adapter
        .score_features(&features)
        .expect("raw parity score succeeds");
    assert_close(
        adapter_score,
        reference_score,
        "raw score parity with Python",
    );
    assert_close(
        adapter_score,
        EXPECTED_RAW_SCORE_T01,
        "adapter raw score versus precomputed fixture",
    );

    let trait_gated = adapter
        .score(&features)
        .expect_err("trait score must reject the synthetic parity scorer");
    assert_eq!(trait_gated.code, "scorer_not_compatible");
    assert_eq!(trait_gated.category, "artifact");

    assert!(adapter.require_v1_scorer().is_err());
    let gated = adapter
        .score_v1(&features)
        .expect_err("synthetic parity scorer must not pass v1 gating");
    assert_eq!(gated.code, "scorer_not_compatible");
    assert_eq!(gated.category, "artifact");
}

#[test]
fn scorer_validation_errors_preserve_code_and_category() {
    let adapter = EmbeddedModel::load(hashing_encoder_spec(), Some(scorer_spec()))
        .expect("encoder and scorer artifacts load");
    let mut features = BTreeMap::new();
    for name in V1_SCORING_FEATURE_NAMES {
        features.insert(name.to_owned(), 0.5);
    }
    let score = adapter
        .score_features(&features)
        .expect("complete finite features score");
    assert!(score.is_finite());
    let gated = adapter
        .score(&features)
        .expect_err("trait score refuses the synthetic parity scorer");
    assert_eq!(gated.code, "scorer_not_compatible");
    assert_eq!(gated.category, "artifact");

    let mut missing = features.clone();
    missing.remove("bilateral_min_coverage");
    let error = adapter
        .score_features(&missing)
        .expect_err("missing feature fails");
    assert_eq!(error.code, "missing_feature");
    assert_eq!(error.category, "feature");

    let mut unknown = features.clone();
    unknown.insert("unknown_feature_name".to_owned(), 1.0);
    let error = adapter
        .score_features(&unknown)
        .expect_err("unknown feature fails");
    assert_eq!(error.code, "unknown_feature");
    assert_eq!(error.category, "feature");

    let mut non_finite = features.clone();
    non_finite.insert("max_cosine".to_owned(), f64::NAN);
    let error = adapter
        .score_features(&non_finite)
        .expect_err("non-finite feature fails");
    assert_eq!(error.code, "non_finite_feature");
    assert_eq!(error.category, "feature");

    let encoder_only =
        EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("encoder-only adapter loads");
    let error = encoder_only
        .score(&features)
        .expect_err("missing scorer fails");
    assert_eq!(error.code, "scorer_unavailable");
    assert_eq!(error.category, "artifact");
    let error = encoder_only
        .score_features(&features)
        .expect_err("missing scorer fails for parity scoring");
    assert_eq!(error.code, "scorer_unavailable");
    assert_eq!(error.category, "artifact");
}

#[test]
fn artifact_checks_and_encoder_validation_errors_are_typed() {
    let invalid_hash = ArtifactSpec::new(
        model_path("artifacts/encoder.json"),
        ENCODER_ID,
        "A".repeat(64),
    )
    .expect_err("uppercase sha must be rejected before loading");
    assert_eq!(invalid_hash.code, "invalid_artifact_sha256");
    assert_eq!(invalid_hash.category, "artifact");

    let missing_path = ArtifactSpec::new(
        model_path("artifacts/missing-encoder.json"),
        ENCODER_ID,
        ENCODER_SHA,
    )
    .expect("spec shape is valid");
    let error = EmbeddedModel::load_encoder(EncoderSpec::Hashing(missing_path))
        .expect_err("missing artifact fails");
    assert_eq!(error.code, "missing_artifact");
    assert_eq!(error.category, "artifact");
    assert!(!error.message.contains("missing-encoder.json"));

    let wrong_hash = ArtifactSpec::new(
        model_path("artifacts/encoder.json"),
        ENCODER_ID,
        "0".repeat(64),
    )
    .expect("spec shape is valid");
    let error = EmbeddedModel::load_encoder(EncoderSpec::Hashing(wrong_hash))
        .expect_err("hash mismatch fails");
    assert_eq!(error.code, "artifact_hash_mismatch");
    assert_eq!(error.category, "artifact");
    assert!(!error.message.contains("encoder.json"));

    let wrong_id = ArtifactSpec::new(
        model_path("artifacts/encoder.json"),
        "wrong-encoder-artifact",
        ENCODER_SHA,
    )
    .expect("spec shape is valid");
    let error = EmbeddedModel::load_encoder(EncoderSpec::Hashing(wrong_id))
        .expect_err("artifact id mismatch fails");
    assert_eq!(error.code, "artifact_id_mismatch");
    assert_eq!(error.category, "artifact");

    let wrong_scorer_hash = ArtifactSpec::new(
        model_path("artifacts/scorer.json"),
        SCORER_ID,
        "0".repeat(64),
    )
    .expect("spec shape is valid");
    let error = EmbeddedModel::load(hashing_encoder_spec(), Some(wrong_scorer_hash))
        .expect_err("scorer hash mismatch fails");
    assert_eq!(error.code, "artifact_hash_mismatch");
    assert_eq!(error.category, "artifact");

    let adapter = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("encoder loads");
    let error = adapter
        .encode(&[Chunk {
            chunk_id: String::new(),
            text: "chunk body text".to_owned(),
            media_type: MediaType::Text,
        }])
        .expect_err("empty chunk id fails");
    assert_eq!(error.code, "invalid_chunk_id");
    assert_eq!(error.category, "validation");

    let mut duplicate_chunks = sample_chunks();
    let duplicate_id = duplicate_chunks[0].chunk_id.clone();
    duplicate_chunks
        .last_mut()
        .expect("sample chunks are non-empty")
        .chunk_id = duplicate_id;
    let error = adapter
        .encode(&duplicate_chunks)
        .expect_err("duplicate chunk id across batch boundary fails");
    assert_eq!(error.code, "duplicate_chunk_id");
    assert_eq!(error.category, "validation");
}

#[test]
fn prepared_submission_helpers_encode_in_order_across_batches() {
    let long_body: String = (0..4_000)
        .map(|index| char::from(b'a' + (index % 26) as u8))
        .collect();
    let short_body = "The quick brown fox jumps over the lazy dog";
    let run = common::prepared(&[("s2", long_body.as_str()), ("s1", short_body)]);
    let adapter = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("encoder loads");
    let mut total_chunks = 0usize;

    for submission in run.submissions() {
        let prepared = PreparedSubmission::new(submission);
        for file in prepared.files() {
            let file_chunks = chunks_for_prepared_file(file);
            assert_eq!(file_chunks.len(), file.chunks().len());
            for (chunk, prepared_chunk) in file_chunks.iter().zip(file.chunks()) {
                let text_chunk = prepared_chunk.text_chunk();
                assert_eq!(chunk.chunk_id, text_chunk.id);
                assert_eq!(
                    chunk.text,
                    file.view().text()[text_chunk.view_range.clone()].to_owned()
                );
                assert_eq!(chunk.media_type, text_chunk.media_type);
            }
        }

        let chunks = chunks_for_prepared_submission(&prepared);
        assert!(!chunks.is_empty());
        let result =
            encode_prepared_submission(&adapter, &prepared).expect("prepared submission encodes");
        assert_eq!(result.embeddings.len(), chunks.len());
        assert_eq!(result.artifact_id, ENCODER_ID);
        assert_eq!(result.artifact_sha256, ENCODER_SHA);
        for (chunk, embedding) in chunks.iter().zip(&result.embeddings) {
            assert_eq!(chunk.chunk_id, embedding.chunk_id);
            assert_eq!(embedding.vector.len(), 64);
            assert!(embedding.vector.iter().all(|value| value.is_finite()));
        }
        let direct = adapter.encode(&chunks).expect("direct chunk encode");
        assert_eq!(result, direct);
        total_chunks += chunks.len();
    }
    assert!(
        total_chunks > ENCODE_BATCH_SIZE,
        "prepared helper test must cross a batch boundary"
    );
}

#[test]
fn pretrained_selection_is_explicit_validated_and_never_falls_back() {
    let empty_model_id = EncoderSpec::Pretrained {
        artifact: encoder_spec(),
        model_id: String::new(),
        revision: "rev-1".to_owned(),
        device: None,
    };
    let error = EmbeddedModel::load_encoder(empty_model_id).expect_err("empty model id fails");
    assert_eq!(error.code, "invalid_model_id");
    assert_eq!(error.category, "artifact");

    let empty_revision = EncoderSpec::Pretrained {
        artifact: encoder_spec(),
        model_id: "model-1".to_owned(),
        revision: String::new(),
        device: None,
    };
    let error = EmbeddedModel::load_encoder(empty_revision).expect_err("empty revision fails");
    assert_eq!(error.code, "invalid_revision");
    assert_eq!(error.category, "artifact");

    let invalid_device = EncoderSpec::Pretrained {
        artifact: encoder_spec(),
        model_id: "model-1".to_owned(),
        revision: "rev-1".to_owned(),
        device: Some("tpu".to_owned()),
    };
    let error = EmbeddedModel::load_encoder(invalid_device)
        .expect_err("invalid explicit device selector must be rejected");
    assert_eq!(error.code, "invalid_device");
    assert_eq!(error.category, "validation");

    let explicit_cpu = EncoderSpec::Pretrained {
        artifact: encoder_spec(),
        model_id: "model-1".to_owned(),
        revision: "rev-1".to_owned(),
        device: Some("cpu".to_owned()),
    };
    let error = EmbeddedModel::load_encoder(explicit_cpu)
        .expect_err("explicit cpu selection must not fall back to the hashing loader");
    assert_eq!(error.code, "missing_pretrained_file");
    assert_eq!(error.category, "artifact");

    let file_not_snapshot = EncoderSpec::Pretrained {
        artifact: encoder_spec(),
        model_id: "model-1".to_owned(),
        revision: "rev-1".to_owned(),
        device: None,
    };
    let error = EmbeddedModel::load_encoder(file_not_snapshot)
        .expect_err("pretrained selection must not fall back to the hashing loader");
    assert_eq!(error.code, "missing_pretrained_file");
    assert_eq!(error.category, "artifact");

    let root = std::env::temp_dir().join(format!(
        "homework-core-pretrained-snapshot-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    write_minimal_pretrained_snapshot(&root);
    let digest_spec = ArtifactSpec::new(root.clone(), "model-1@rev-1", "0".repeat(64))
        .expect("spec shape is valid");
    let error = EmbeddedModel::load_encoder(EncoderSpec::Pretrained {
        artifact: digest_spec,
        model_id: "model-1".to_owned(),
        revision: "rev-1".to_owned(),
        device: None,
    })
    .expect_err("validated digest mismatch must fail before runtime load");
    assert_eq!(error.code, "artifact_hash_mismatch");
    assert_eq!(error.category, "artifact");
    let _ = std::fs::remove_dir_all(&root);
}

fn write_minimal_pretrained_snapshot(root: &Path) {
    std::fs::create_dir_all(root.join("1_Pooling")).expect("snapshot directory is writable");
    std::fs::write(
        root.join("config.json"),
        r#"{"architectures":["Qwen3ForCausalLM"],"model_type":"qwen3","hidden_size":4,"max_position_embeddings":8}"#,
    )
    .expect("model config is writable");
    std::fs::write(
        root.join("1_Pooling").join("config.json"),
        r#"{"word_embedding_dimension":4,"pooling_mode_lasttoken":true}"#,
    )
    .expect("pooling config is writable");
    for relative in [
        "config_sentence_transformers.json",
        "modules.json",
        "model.safetensors",
        "tokenizer.json",
        "tokenizer_config.json",
        "vocab.json",
        "merges.txt",
    ] {
        std::fs::write(root.join(relative), "{}").expect("snapshot file is writable");
    }
}

#[test]
fn cosine_helper_matches_python_and_validates_inputs() {
    let left = [0.5_f32, -0.25, 0.75, 0.125];
    let right = [0.25_f32, 0.5, -0.125, 0.875];
    let actual = cosine_similarity(&left, &right).expect("cosine valid");
    let expected = python_reference_cosine(&left, &right);
    assert_close(actual, expected, "cosine helper versus Python reference");
    let reversed = cosine_similarity(&right, &left).expect("cosine symmetric");
    assert_close(actual, reversed, "cosine symmetry");
    assert_eq!(
        cosine_similarity(&[0.0, 0.0], &[1.0, 2.0]).expect("zero vector valid"),
        0.0
    );

    let error = cosine_similarity(&[1.0], &[1.0, 2.0]).expect_err("dimension mismatch fails");
    assert_eq!(error.code, "dimension_mismatch");
    assert_eq!(error.category, "validation");

    let error =
        cosine_similarity(&[f32::NAN, 1.0], &[1.0, 1.0]).expect_err("non-finite vector fails");
    assert_eq!(error.code, "invalid_vector");
    assert_eq!(error.category, "validation");
}
