//! Explicitly invoked real pretrained encoder parity over all 26 input files
//! of the committed non-canonical `datasets/fixtures/real-samples-v1`
//! development fixture.
//!
//! This test is ignored by default. Explicit invocation runs genuine native
//! preparation and the explicit pretrained PyO3 selection against one direct
//! Python loader/`encode` reference reusing one loaded encoder in aligned
//! 16-chunk batches. It never skips silently: a missing pinned local snapshot,
//! missing runtime dependency, incompatible interpreter, or missing fixture
//! fails the test.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{input_with, manifest_for, raw_file, seal};
use homework_core::embedding::{
    ArtifactSpec, ENCODE_BATCH_SIZE, EmbeddedModel, EncoderSpec, chunks_for_prepared_submission,
};
use homework_core::lexical::PreparedSubmission;
use homework_core::pipeline::{
    PipelineOptions, PipelineOutput, compare_pipeline_outputs, run_pipeline,
};
use homework_core::replay::{LoadedArtifactRole, ReplayProvenance};
use homework_core::{
    Chunk, MediaType, ModelBoundary, ModelError, PreparedRun, RunManifest, Submission,
};
use pyo3::prelude::*;

const SNAPSHOT_MODEL_ID: &str = "Qwen/Qwen3-Embedding-0.6B";
const PINNED_REVISION: &str = "97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3";
const PINNED_ARTIFACT_ID: &str = "Qwen/Qwen3-Embedding-0.6B@97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3";
const PINNED_ARTIFACT_SHA256: &str =
    "52ad1fb98908b5665eef47c94d47b0aced99575c60fa7b60dd5ab8308750fe77";
const PINNED_WEIGHTS_SHA256: &str =
    "0437e45c94563b09e13cb7a64478fc406947a93cb34a7e05870fc8dcd48e23fd";
const PINNED_TOKENIZER_SHA256: &str =
    "def76fb086971c7867b829c23a26261e38d9d74e02139253b38aeb9df8b4b50a";
const EXPECTED_DIMENSION: usize = 1024;
const EXPECTED_MAX_TOKENS: usize = 32768;
const EXPECTED_PREPROCESSING: &str = "frozen-nfkc-casefold-whitespace-v1-no-instruction";
const EXPECTED_POOLING: &str = "l2-normalized-last-token-left-padding-v1";
const EXPECTED_SCHEMA: &str = "homework-model.pretrained-encoder-artifact/1";
const REQUIRED_SNAPSHOT_FILES: [&str; 9] = [
    "config.json",
    "config_sentence_transformers.json",
    "modules.json",
    "1_Pooling/config.json",
    "model.safetensors",
    "tokenizer.json",
    "tokenizer_config.json",
    "vocab.json",
    "merges.txt",
];
const FIXTURE_INPUT_COUNT: usize = 26;
const COHORT_ID: &str = "real-samples-v1";
const ATOL: f64 = 1e-6;
const RTOL: f64 = 1e-5;

struct FixtureEntry {
    file_id: String,
    submission_id: String,
    path: String,
    media_type: MediaType,
    language: String,
    content_sha256: String,
    byte_length: usize,
}

struct DirectProvenance {
    schema: String,
    model_id: String,
    model_revision: String,
    dimension: usize,
    max_tokens: usize,
    preprocessing: String,
    pooling: String,
    torch_dtype: String,
    file_count: usize,
    file_names: Vec<String>,
    model_weights_sha256: String,
    tokenizer_sha256: String,
}

struct DirectReference {
    encoder_id: String,
    encoder_sha256: String,
    device: String,
    dimension: usize,
    max_tokens: usize,
    provenance: DirectProvenance,
    batch_sizes: Vec<usize>,
    embeddings: Vec<(String, Vec<f64>)>,
    empty_artifact_id: String,
    empty_artifact_sha256: String,
    empty_embedding_count: usize,
}

const PYTHON_REFERENCE_SCRIPT: &str = r#"
import base64
import math
import os
import sys

_model_src = os.environ.get("HOMEWORK_MODEL_SRC")
if _model_src and _model_src not in sys.path:
    sys.path.insert(0, _model_src)

from homework_model import Chunk, MediaType, load_pretrained_encoder


def _decode(value):
    return base64.b64decode(value.encode("ascii")).decode("utf-8")


def _encode(value):
    return base64.b64encode(value.encode("utf-8")).decode("ascii")


def _emit(key, value):
    sys.stdout.write(key + " " + value + "\n")


def main():
    lines = sys.stdin.read().splitlines()
    if len(lines) < 7:
        raise ValueError("reference request is missing header lines")
    snapshot = _decode(lines[0])
    model_id = _decode(lines[1])
    revision = _decode(lines[2])
    expected_artifact_id = _decode(lines[3])
    expected_artifact_sha256 = _decode(lines[4])
    device = _decode(lines[5])
    chunk_count = int(lines[6])
    if len(lines) != 7 + chunk_count:
        raise ValueError("reference request line count mismatch")
    media_types = {
        "text": MediaType.TEXT,
        "code": MediaType.CODE,
        "mixed": MediaType.MIXED,
    }
    chunks = []
    for index in range(chunk_count):
        id_b64, text_b64, media_name = lines[7 + index].split(" ", 2)
        chunks.append(
            Chunk(
                _decode(id_b64),
                _decode(text_b64),
                media_types[media_name],
            )
        )

    encoder = load_pretrained_encoder(
        snapshot,
        model_id=model_id,
        revision=revision,
        expected_artifact_sha256=expected_artifact_sha256,
        device=device,
    )
    encoder_id = encoder.artifact_id
    encoder_sha256 = encoder.artifact_sha256
    if encoder_id != expected_artifact_id:
        raise AssertionError("direct Python encoder artifact id mismatch")
    if encoder_sha256 != expected_artifact_sha256:
        raise AssertionError("direct Python encoder artifact sha256 mismatch")
    if encoder.device != device:
        raise AssertionError("direct Python encoder resolved device mismatch")
    dimension = int(encoder.dimension)
    max_tokens = encoder.max_tokens
    if max_tokens is None:
        raise AssertionError("direct Python max_tokens is unavailable")
    _emit("artifact_id", _encode(encoder_id))
    _emit("artifact_sha256", _encode(encoder_sha256))
    _emit("device", _encode(encoder.device))
    _emit("dimension", str(dimension))
    _emit("max_tokens", str(int(max_tokens)))

    provenance = encoder.provenance
    for key in (
        "schema",
        "model_id",
        "model_revision",
        "preprocessing",
        "pooling",
        "torch_dtype",
    ):
        _emit(key, _encode(str(provenance[key])))
    _emit("provenance_dimension", str(int(provenance["dimension"])))
    _emit("provenance_max_tokens", str(int(provenance["max_tokens"])))
    file_hashes = provenance["file_sha256"]
    _emit("file_count", str(len(file_hashes)))
    for name in sorted(file_hashes):
        _emit("file_hash", _encode(name) + " " + _encode(file_hashes[name]))

    empty_result = encoder.encode([])
    if (
        empty_result.artifact_id != expected_artifact_id
        or empty_result.artifact_sha256 != expected_artifact_sha256
    ):
        raise AssertionError("direct Python empty provenance mismatch")
    if len(empty_result.embeddings) != 0:
        raise AssertionError("direct Python empty batch must have no embeddings")
    _emit("empty_artifact_id", _encode(empty_result.artifact_id))
    _emit("empty_artifact_sha256", _encode(empty_result.artifact_sha256))
    _emit("empty_embedding_count", str(len(empty_result.embeddings)))

    for start in range(0, len(chunks), 16):
        batch = chunks[start : start + 16]
        result = encoder.encode(batch)
        if (
            result.artifact_id != expected_artifact_id
            or result.artifact_sha256 != expected_artifact_sha256
        ):
            raise AssertionError("direct Python batch provenance mismatch")
        if len(result.embeddings) != len(batch):
            raise AssertionError("direct Python batch count mismatch")
        _emit("batch_size", str(len(batch)))
        for chunk, embedding in zip(batch, result.embeddings):
            if embedding.chunk_id != chunk.chunk_id:
                raise AssertionError("direct Python chunk order mismatch")
            vector = [float(value) for value in embedding.vector]
            if len(vector) != dimension:
                raise AssertionError("direct Python vector dimension mismatch")
            if any(not math.isfinite(value) for value in vector):
                raise AssertionError("direct Python vector must be finite")
            _emit(
                "embedding",
                _encode(embedding.chunk_id)
                + " "
                + " ".join(repr(value) for value in vector),
            )


if __name__ == "__main__":
    main()
"#;

fn model_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../model")
        .join(relative)
}

fn project_python_executable() -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core manifest directory must have a project parent")
        .join("model")
        .join(".venv")
        .join("bin")
        .join("python");
    assert!(
        path.is_file(),
        "project model/.venv CPython interpreter is missing"
    );
    path
}

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/fixtures/real-samples-v1")
}

fn snapshot_path() -> PathBuf {
    match std::env::var_os("HOMEWORK_MODEL_PRETRAINED_SNAPSHOT") {
        Some(path) => PathBuf::from(path),
        None => model_path("data/qwen3-embedding-0.6b"),
    }
}

fn require_real_snapshot() -> PathBuf {
    let snapshot = snapshot_path();
    assert!(
        snapshot.is_dir(),
        "pinned pretrained snapshot directory is missing: {}",
        snapshot.display()
    );
    for relative in REQUIRED_SNAPSHOT_FILES {
        let path = snapshot.join(relative);
        assert!(
            path.is_file() && !path.is_symlink(),
            "pinned pretrained snapshot file is missing: {relative}"
        );
    }
    snapshot
}

fn pretrained_spec_at(
    snapshot: PathBuf,
    artifact_id: &str,
    artifact_sha256: &str,
    model_id: &str,
    revision: &str,
) -> EncoderSpec {
    let artifact = ArtifactSpec::new(snapshot, artifact_id, artifact_sha256)
        .expect("artifact specification shape must be valid");
    EncoderSpec::Pretrained {
        artifact,
        model_id: model_id.to_owned(),
        revision: revision.to_owned(),
        device: None,
    }
}

fn pretrained_spec_on_device(device: &str) -> EncoderSpec {
    let artifact = ArtifactSpec::new(
        snapshot_path(),
        PINNED_ARTIFACT_ID,
        PINNED_ARTIFACT_SHA256,
    )
    .expect("artifact specification shape must be valid");
    EncoderSpec::Pretrained {
        artifact,
        model_id: SNAPSHOT_MODEL_ID.to_owned(),
        revision: PINNED_REVISION.to_owned(),
        device: Some(device.to_owned()),
    }
}

fn pretrained_spec(
    artifact_id: &str,
    artifact_sha256: &str,
    model_id: &str,
    revision: &str,
) -> EncoderSpec {
    pretrained_spec_at(
        snapshot_path(),
        artifact_id,
        artifact_sha256,
        model_id,
        revision,
    )
}

fn fixture_filename(relative: &str) -> String {
    Path::new(relative)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_else(|| panic!("fixture path must have a UTF-8 filename: {relative}"))
        .to_owned()
}

fn load_fixture_entries() -> Vec<FixtureEntry> {
    let root = fixture_root();
    let manifest_path = root.join("content_manifest.json");
    let manifest_text = std::fs::read_to_string(&manifest_path).unwrap_or_else(|error| {
        panic!(
            "real-samples-v1 content manifest must be readable at {}: {error}",
            manifest_path.display()
        )
    });
    Python::initialize();
    let entries = Python::attach(|py| -> PyResult<Vec<FixtureEntry>> {
        let json = PyModule::import(py, "json")?;
        let value = json.getattr("loads")?.call1((manifest_text.as_str(),))?;
        let files = value.get_item("files")?;
        let mut entries = Vec::new();
        for item in files.try_iter()? {
            let item = item?;
            let file_id: String = item.get_item("file_id")?.extract()?;
            let submission_id: String = item.get_item("submission_id")?.extract()?;
            let path: String = item.get_item("path")?.extract()?;
            let media_type_name: String = item.get_item("media_type")?.extract()?;
            let media_type = match media_type_name.as_str() {
                "text" => MediaType::Text,
                "code" => MediaType::Code,
                "mixed" => MediaType::Mixed,
                other => panic!("unsupported fixture media type: {other}"),
            };
            let language: String = item.get_item("language")?.extract()?;
            let content_sha256: String = item.get_item("content_sha256")?.extract()?;
            let byte_length: usize = item.get_item("byte_length")?.extract()?;
            let synthetic: bool = item.get_item("synthetic")?.extract()?;
            assert!(
                !synthetic,
                "real-samples-v1 must contain only non-synthetic inputs"
            );
            entries.push(FixtureEntry {
                file_id,
                submission_id,
                path,
                media_type,
                language,
                content_sha256,
                byte_length,
            });
        }
        Ok(entries)
    })
    .expect("real-samples-v1 content manifest must parse");
    assert_eq!(
        entries.len(),
        FIXTURE_INPUT_COUNT,
        "real-samples-v1 must provide all 26 inputs"
    );
    entries
}

fn prepare_fixture_entries(entries: &[FixtureEntry]) -> (PreparedRun, RunManifest, Vec<Chunk>) {
    assert!(
        !entries.is_empty(),
        "real-samples-v1 subset must contain at least one input"
    );
    let root = fixture_root();
    let mut grouped: BTreeMap<&str, Vec<&FixtureEntry>> = BTreeMap::new();
    for entry in entries {
        grouped
            .entry(entry.submission_id.as_str())
            .or_default()
            .push(entry);
    }
    assert_eq!(
        grouped.len(),
        entries.len(),
        "each real-samples-v1 input must be a distinct submission"
    );
    let mut submission_ids = BTreeSet::new();
    let mut file_ids = BTreeSet::new();
    let mut submissions = Vec::with_capacity(grouped.len());
    for (submission_id, files) in &grouped {
        assert_eq!(
            files.len(),
            1,
            "real-samples-v1 submission {submission_id} must contain one input"
        );
        let entry = files[0];
        assert!(
            file_ids.insert(entry.file_id.clone()),
            "duplicate fixture file_id: {}",
            entry.file_id
        );
        assert!(
            submission_ids.insert(submission_id.to_string()),
            "duplicate fixture submission_id: {submission_id}"
        );
        let path = root.join(entry.path.as_str());
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|error| panic!("fixture input must be readable at {}: {error}", path.display()));
        assert_eq!(
            bytes.len(),
            entry.byte_length,
            "fixture byte length must match content manifest for {}",
            entry.file_id
        );
        assert_eq!(
            common::sha256_hex(&bytes),
            entry.content_sha256,
            "fixture content digest must match content manifest for {}",
            entry.file_id
        );
        let filename = fixture_filename(&entry.path);
        submissions.push(Submission {
            submission_id: (*submission_id).to_owned(),
            author_key: None,
            language: Some(entry.language.clone()),
            files: vec![raw_file(
                &entry.file_id,
                &filename,
                entry.media_type,
                &bytes,
            )],
        });
    }

    let entries_by_submission: Vec<(&str, &str)> = grouped
        .keys()
        .map(|submission_id| (*submission_id, COHORT_ID))
        .collect();
    let mut manifest = manifest_for(&[COHORT_ID]);
    manifest.run_id = "run-real-samples-v1-pretrained-parity".to_owned();
    manifest.cohort_id = COHORT_ID.to_owned();
    manifest.assignment_id = "assignment-real-samples-v1".to_owned();
    manifest.versions.pipeline_version = "pipeline-real-pretrained-parity-v1".to_owned();
    manifest.versions.normalization_versions = vec!["nfkc-casefold-whitespace-v1".to_owned()];
    manifest.versions.chunking_version = "unicode-scalar-fixed-256-64-v1".to_owned();
    manifest.versions.candidate_index_version = None;
    manifest.versions.candidate_index_parameters = Vec::new();
    manifest.versions.encoder_artifact_id = PINNED_ARTIFACT_ID.to_owned();
    manifest.versions.encoder_artifact_sha256 = PINNED_ARTIFACT_SHA256.to_owned();
    manifest.versions.tokenizer_revision = PINNED_REVISION.to_owned();
    manifest.versions.calibration_version = None;
    manifest.versions.threshold_policy_version = "threshold-policy-v1".to_owned();
    manifest.versions.configuration_version = "configuration-v1".to_owned();
    manifest.versions.random_seed = 0;
    manifest.versions.runtime_version = "runtime-v1".to_owned();
    manifest.versions.handoff_version = "handoff-v1".to_owned();

    let run = seal(input_with(
        submissions,
        common::memberships(&entries_by_submission),
        manifest,
    ));
    let manifest = run.manifest.clone();
    let prepared = run.prepare().expect("real-samples-v1 native preparation fails");
    let digest = prepared
        .verify_input_snapshot_sha256()
        .expect("prepared fixture digest must verify");
    assert_eq!(digest, manifest.versions.input_snapshot_sha256);
    assert_eq!(prepared.submissions().len(), entries.len());
    assert!(
        prepared.exclusions().is_empty(),
        "all fixture inputs must be admitted without exclusions"
    );

    let mut chunks = Vec::new();
    let mut seen_chunk_ids = HashSet::new();
    for submission in prepared.submissions() {
        assert_eq!(
            submission.files().len(),
            1,
            "real-samples-v1 submission {} must retain one admitted file",
            submission.submission_id()
        );
        let prepared_submission = PreparedSubmission::new(submission);
        assert_eq!(prepared_submission.files().len(), 1);
        assert!(
            !prepared_submission.files()[0].chunks().is_empty(),
            "real-samples-v1 submission {} must produce native chunks",
            submission.submission_id()
        );
        let submission_chunks = chunks_for_prepared_submission(&prepared_submission);
        for chunk in &submission_chunks {
            assert!(
                seen_chunk_ids.insert(chunk.chunk_id.clone()),
                "native chunk IDs must be unique: {}",
                chunk.chunk_id
            );
        }
        chunks.extend(submission_chunks);
    }
    (prepared, manifest, chunks)
}

fn native_fixture_preparation() -> (PreparedRun, RunManifest, Vec<Chunk>) {
    let entries = load_fixture_entries();
    assert_eq!(entries.len(), FIXTURE_INPUT_COUNT);
    let (prepared, manifest, chunks) = prepare_fixture_entries(&entries);
    assert!(
        chunks.len() > ENCODE_BATCH_SIZE,
        "all 26 fixture inputs must cross aligned 16-chunk batch boundaries"
    );
    (prepared, manifest, chunks)
}

fn native_subset_preparation() -> (PreparedRun, RunManifest, Vec<Chunk>) {
    let entries = load_fixture_entries();
    let subset: Vec<FixtureEntry> = entries.into_iter().take(3).collect();
    assert_eq!(subset.len(), 3, "real pipeline subset must contain 3 inputs");
    prepare_fixture_entries(&subset)
}

fn assert_model_error(result: Result<EmbeddedModel, ModelError>, code: &str, context: &str) {
    let error = match result {
        Ok(_) => panic!("{context}: expected typed error {code}"),
        Err(error) => error,
    };
    assert_eq!(error.code, code, "{context}: error code");
    assert_eq!(error.category, "artifact", "{context}: error category");
    assert!(!error.message.is_empty(), "{context}: diagnostic is required");
}

fn assert_pretrained_selection_errors() {
    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            PINNED_ARTIFACT_ID,
            PINNED_ARTIFACT_SHA256,
            "",
            PINNED_REVISION,
        )),
        "invalid_model_id",
        "empty model id",
    );
    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            PINNED_ARTIFACT_ID,
            PINNED_ARTIFACT_SHA256,
            SNAPSHOT_MODEL_ID,
            "",
        )),
        "invalid_revision",
        "empty revision",
    );

    let wrong_artifact_id = format!("{SNAPSHOT_MODEL_ID}@wrong-revision");
    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            &wrong_artifact_id,
            PINNED_ARTIFACT_SHA256,
            SNAPSHOT_MODEL_ID,
            PINNED_REVISION,
        )),
        "artifact_id_mismatch",
        "wrong expected artifact id",
    );

    let wrong_sha = "0".repeat(64);
    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            PINNED_ARTIFACT_ID,
            &wrong_sha,
            SNAPSHOT_MODEL_ID,
            PINNED_REVISION,
        )),
        "artifact_hash_mismatch",
        "wrong expected artifact digest",
    );

    let wrong_revision = "0".repeat(40);
    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            PINNED_ARTIFACT_ID,
            PINNED_ARTIFACT_SHA256,
            SNAPSHOT_MODEL_ID,
            &wrong_revision,
        )),
        "artifact_hash_mismatch",
        "wrong model revision bound into identity",
    );

    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec(
            PINNED_ARTIFACT_ID,
            PINNED_ARTIFACT_SHA256,
            "Qwen/Qwen3-Embedding-0.3B",
            PINNED_REVISION,
        )),
        "artifact_hash_mismatch",
        "wrong model id bound into identity",
    );

    assert_model_error(
        EmbeddedModel::load_encoder(pretrained_spec_at(
            snapshot_path().join("absent-pretrained-snapshot"),
            PINNED_ARTIFACT_ID,
            PINNED_ARTIFACT_SHA256,
            SNAPSHOT_MODEL_ID,
            PINNED_REVISION,
        )),
        "missing_pretrained_file",
        "missing local snapshot",
    );
}

fn decode_reference_string(value: &str) -> String {
    let bytes = STANDARD
        .decode(value.as_bytes())
        .unwrap_or_else(|_| panic!("standalone reference field must be valid base64"));
    String::from_utf8(bytes).expect("standalone reference field must be UTF-8")
}

fn required_reference<T>(value: Option<T>, field: &str) -> T {
    value.unwrap_or_else(|| panic!("standalone reference is missing field: {field}"))
}

fn python_reference(project_python: &Path, chunks: &[Chunk], device: &str) -> DirectReference {
    let snapshot = snapshot_path();
    let snapshot_str = snapshot
        .to_str()
        .expect("pretrained snapshot path must be valid UTF-8");
    let mut request = String::new();
    for value in [
        snapshot_str,
        SNAPSHOT_MODEL_ID,
        PINNED_REVISION,
        PINNED_ARTIFACT_ID,
        PINNED_ARTIFACT_SHA256,
        device,
    ] {
        request.push_str(&STANDARD.encode(value.as_bytes()));
        request.push('\n');
    }
    request.push_str(&chunks.len().to_string());
    request.push('\n');
    for chunk in chunks {
        let media = match chunk.media_type {
            MediaType::Text => "text",
            MediaType::Code => "code",
            MediaType::Mixed => "mixed",
        };
        request.push_str(&STANDARD.encode(chunk.chunk_id.as_bytes()));
        request.push(' ');
        request.push_str(&STANDARD.encode(chunk.text.as_bytes()));
        request.push(' ');
        request.push_str(media);
        request.push('\n');
    }

    let model_src = model_path("src")
        .canonicalize()
        .unwrap_or_else(|_| model_path("src"));
    let mut child = Command::new(project_python)
        .arg("-c")
        .arg(PYTHON_REFERENCE_SCRIPT)
        .env("HOMEWORK_MODEL_SRC", model_src)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| {
            panic!("standalone project model/.venv CPython reference could not start: {error}")
        });
    {
        let mut stdin = child
            .stdin
            .take()
            .expect("standalone reference stdin must be piped");
        stdin
            .write_all(request.as_bytes())
            .expect("standalone reference request write failed");
    }
    let output = child
        .wait_with_output()
        .expect("standalone reference process must finish");
    assert!(
        output.status.success(),
        "standalone project model/.venv CPython reference failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)
        .expect("standalone reference stdout must be UTF-8");

    let mut artifact_id = None;
    let mut artifact_sha256 = None;
    let mut resolved_device = None;
    let mut dimension = None;
    let mut max_tokens = None;
    let mut schema = None;
    let mut model_id = None;
    let mut model_revision = None;
    let mut preprocessing = None;
    let mut pooling = None;
    let mut torch_dtype = None;
    let mut provenance_dimension = None;
    let mut provenance_max_tokens = None;
    let mut file_count = None;
    let mut file_hashes: Vec<(String, String)> = Vec::new();
    let mut empty_artifact_id = None;
    let mut empty_artifact_sha256 = None;
    let mut empty_embedding_count = None;
    let mut batch_sizes = Vec::new();
    let mut embeddings: Vec<(String, Vec<f64>)> = Vec::new();

    for line in stdout.lines() {
        let (key, value) = line
            .split_once(' ')
            .unwrap_or_else(|| panic!("malformed standalone reference output line"));
        match key {
            "artifact_id" => artifact_id = Some(decode_reference_string(value)),
            "artifact_sha256" => artifact_sha256 = Some(decode_reference_string(value)),
            "device" => resolved_device = Some(decode_reference_string(value)),
            "dimension" => {
                dimension = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference dimension must be an integer"),
                )
            }
            "max_tokens" => {
                max_tokens = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference max_tokens must be an integer"),
                )
            }
            "schema" => schema = Some(decode_reference_string(value)),
            "model_id" => model_id = Some(decode_reference_string(value)),
            "model_revision" => model_revision = Some(decode_reference_string(value)),
            "preprocessing" => preprocessing = Some(decode_reference_string(value)),
            "pooling" => pooling = Some(decode_reference_string(value)),
            "torch_dtype" => torch_dtype = Some(decode_reference_string(value)),
            "provenance_dimension" => {
                provenance_dimension = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference provenance dimension must be an integer"),
                )
            }
            "provenance_max_tokens" => {
                provenance_max_tokens = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference provenance max_tokens must be an integer"),
                )
            }
            "file_count" => {
                file_count = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference file_count must be an integer"),
                )
            }
            "file_hash" => {
                let (name, hash) = value
                    .split_once(' ')
                    .expect("standalone reference file hash line must have two fields");
                file_hashes.push((
                    decode_reference_string(name),
                    decode_reference_string(hash),
                ));
            }
            "empty_artifact_id" => empty_artifact_id = Some(decode_reference_string(value)),
            "empty_artifact_sha256" => {
                empty_artifact_sha256 = Some(decode_reference_string(value))
            }
            "empty_embedding_count" => {
                empty_embedding_count = Some(
                    value
                        .parse::<usize>()
                        .expect("standalone reference empty_embedding_count must be an integer"),
                )
            }
            "batch_size" => {
                batch_sizes.push(
                    value
                        .parse::<usize>()
                        .expect("standalone reference batch_size must be an integer"),
                )
            }
            "embedding" => {
                let (chunk_id, vector_text) = value
                    .split_once(' ')
                    .expect("standalone reference embedding line must have id and vector");
                let vector = vector_text
                    .split_whitespace()
                    .map(|component| {
                        component.parse::<f64>().unwrap_or_else(|_| {
                            panic!("standalone reference vector component must be f64")
                        })
                    })
                    .collect::<Vec<f64>>();
                embeddings.push((decode_reference_string(chunk_id), vector));
            }
            other => panic!("unexpected standalone reference output field: {other}"),
        }
    }

    let file_count = required_reference(file_count, "file_count");
    assert_eq!(
        file_count,
        file_hashes.len(),
        "standalone reference file hash count must match file_count"
    );
    let file_names: Vec<String> = file_hashes
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let find_file_hash = |name: &str| {
        file_hashes
            .iter()
            .find(|(file_name, _)| file_name == name)
            .map(|(_, hash)| hash.clone())
            .unwrap_or_else(|| panic!("standalone reference is missing file hash for {name}"))
    };
    DirectReference {
        encoder_id: required_reference(artifact_id, "artifact_id"),
        encoder_sha256: required_reference(artifact_sha256, "artifact_sha256"),
        device: required_reference(resolved_device, "device"),
        dimension: required_reference(dimension, "dimension"),
        max_tokens: required_reference(max_tokens, "max_tokens"),
        provenance: DirectProvenance {
            schema: required_reference(schema, "schema"),
            model_id: required_reference(model_id, "model_id"),
            model_revision: required_reference(model_revision, "model_revision"),
            dimension: required_reference(provenance_dimension, "provenance_dimension"),
            max_tokens: required_reference(provenance_max_tokens, "provenance_max_tokens"),
            preprocessing: required_reference(preprocessing, "preprocessing"),
            pooling: required_reference(pooling, "pooling"),
            torch_dtype: required_reference(torch_dtype, "torch_dtype"),
            file_count,
            file_names,
            model_weights_sha256: find_file_hash("model.safetensors"),
            tokenizer_sha256: find_file_hash("tokenizer.json"),
        },
        batch_sizes,
        embeddings,
        empty_artifact_id: required_reference(empty_artifact_id, "empty_artifact_id"),
        empty_artifact_sha256: required_reference(
            empty_artifact_sha256,
            "empty_artifact_sha256",
        ),
        empty_embedding_count: required_reference(
            empty_embedding_count,
            "empty_embedding_count",
        ),
    }
}

fn assert_encoder_only_real_pipeline(
    adapter: &EmbeddedModel,
    manifest: &RunManifest,
    output: &PipelineOutput,
) {
    let encoder = adapter.encoder_identity();
    assert_eq!(output.loaded_artifacts.len(), 1);
    let artifact = &output.loaded_artifacts[0];
    assert_eq!(artifact.role, LoadedArtifactRole::Encoder);
    assert_eq!(artifact.artifact_id, PINNED_ARTIFACT_ID);
    assert_eq!(artifact.artifact_sha256, PINNED_ARTIFACT_SHA256);
    assert_eq!(artifact.version, encoder.version);
    assert_eq!(
        artifact.preprocessing.as_deref(),
        Some(EXPECTED_PREPROCESSING)
    );
    assert_eq!(artifact.pooling.as_deref(), Some(EXPECTED_POOLING));
    assert_eq!(artifact.device, encoder.device);
    assert!(artifact.device.is_some());
    assert_eq!(output.handoff.loaded_artifacts, output.loaded_artifacts);
    assert_eq!(
        output.provenance.input_snapshot_sha256,
        manifest.versions.input_snapshot_sha256
    );
    assert_eq!(
        output.handoff.input_snapshot_sha256,
        manifest.versions.input_snapshot_sha256
    );

    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("encoder-only real pipeline must bind replay provenance");
    assert_eq!(replay.artifacts, output.loaded_artifacts);
    assert!(
        replay
            .runtime
            .as_deref()
            .is_some_and(|runtime| !runtime.is_empty()),
        "encoder-only real pipeline must bind runtime provenance"
    );
    assert_eq!(output.handoff.replay_provenance.as_ref(), Some(replay));

    assert!(!output.artifact.pairs.is_empty());
    assert_eq!(output.handoff.pairs, output.artifact.pairs);
    assert_eq!(
        output.handoff.pair_handoffs.len(),
        output.artifact.pairs.len()
    );
    let mut cosine_pairs = 0usize;
    for (record, handoff) in output
        .artifact
        .pairs
        .iter()
        .zip(&output.handoff.pair_handoffs)
    {
        assert_eq!(record.pair_id, handoff.pair_id);
        assert!(
            handoff.raw_score.is_none(),
            "encoder-only pipeline must not claim a raw score"
        );
        assert!(
            record.risk.is_none(),
            "encoder-only pipeline must not claim a risk estimate"
        );
        assert!(handoff.feature_evaluation.features.is_none());
        assert!(!handoff.feature_evaluation.scorer_compatible);
        if let Some(cosine) = handoff.feature_observations.max_cosine {
            assert!(cosine.is_finite() && (-1.0..=1.0).contains(&cosine));
            cosine_pairs += 1;
        }
    }
    assert_eq!(
        cosine_pairs,
        output.artifact.pairs.len(),
        "every admitted real subset pair must receive a real encoder cosine without a scorer"
    );
}

fn replay_with_changed_encoder_metadata(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    base: &PipelineOutput,
    device: Option<&str>,
    preprocessing: Option<&str>,
    pooling: Option<&str>,
) -> PipelineOutput {
    let mut changed = base.clone();
    if let Some(value) = device {
        changed.loaded_artifacts[0].device = Some(value.to_owned());
    }
    if let Some(value) = preprocessing {
        changed.loaded_artifacts[0].preprocessing = Some(value.to_owned());
    }
    if let Some(value) = pooling {
        changed.loaded_artifacts[0].pooling = Some(value.to_owned());
    }
    changed.handoff.loaded_artifacts = changed.loaded_artifacts.clone();
    let mut provenance =
        ReplayProvenance::from_prepared(prepared, manifest, &changed.loaded_artifacts)
            .expect("changed encoder metadata replay provenance must build");
    if let Some(runtime) = base
        .provenance
        .replay_provenance
        .as_ref()
        .and_then(|provenance| provenance.runtime.as_deref())
    {
        provenance
            .bind_runtime(runtime)
            .expect("changed metadata provenance runtime binding must succeed");
    }
    changed.provenance.replay_provenance = Some(provenance.clone());
    changed.handoff.replay_provenance = Some(provenance);
    changed
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    let tolerance = ATOL + RTOL * actual.abs().max(expected.abs());
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: actual {actual} expected {expected} tolerance {tolerance}"
    );
}

fn assert_reference_provenance(reference: &DirectReference) {
    let provenance = &reference.provenance;
    assert_eq!(reference.encoder_id, PINNED_ARTIFACT_ID);
    assert_eq!(reference.encoder_sha256, PINNED_ARTIFACT_SHA256);
    assert!(
        matches!(reference.device.as_str(), "cpu" | "cuda" | "mps"),
        "direct reference must record a concrete resolved device"
    );
    assert_eq!(reference.dimension, EXPECTED_DIMENSION);
    assert_eq!(reference.max_tokens, EXPECTED_MAX_TOKENS);
    assert_eq!(provenance.schema, EXPECTED_SCHEMA);
    assert_eq!(provenance.model_id, SNAPSHOT_MODEL_ID);
    assert_eq!(provenance.model_revision, PINNED_REVISION);
    assert_eq!(provenance.dimension, EXPECTED_DIMENSION);
    assert_eq!(provenance.max_tokens, EXPECTED_MAX_TOKENS);
    assert_eq!(provenance.preprocessing, EXPECTED_PREPROCESSING);
    assert_eq!(provenance.pooling, EXPECTED_POOLING);
    assert_eq!(provenance.torch_dtype, "float32");
    assert_eq!(provenance.file_count, REQUIRED_SNAPSHOT_FILES.len());
    let mut actual_files = provenance.file_names.clone();
    actual_files.sort();
    let mut expected_files: Vec<String> = REQUIRED_SNAPSHOT_FILES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    expected_files.sort();
    assert_eq!(actual_files, expected_files);
    assert_eq!(provenance.model_weights_sha256, PINNED_WEIGHTS_SHA256);
    assert_eq!(provenance.tokenizer_sha256, PINNED_TOKENIZER_SHA256);
}

fn assert_adapter_identity(
    encoder_identity: &homework_core::embedding::EncoderIdentity,
    runtime_identity: &homework_core::embedding::RuntimeIdentity,
    verified_identity: &homework_core::ModelIdentity,
) {
    assert_eq!(encoder_identity.artifact_id, PINNED_ARTIFACT_ID);
    assert_eq!(encoder_identity.artifact_sha256, PINNED_ARTIFACT_SHA256);
    assert_eq!(encoder_identity.version, PINNED_REVISION);
    assert_eq!(encoder_identity.normalization, EXPECTED_PREPROCESSING);
    assert_eq!(encoder_identity.pooling, EXPECTED_POOLING);
    assert_eq!(encoder_identity.dimension, EXPECTED_DIMENSION);
    assert_eq!(
        encoder_identity.model_revision.as_deref(),
        Some(PINNED_REVISION)
    );
    let device = encoder_identity
        .device
        .as_deref()
        .expect("pretrained encoder identity must carry its resolved device");
    assert!(
        matches!(device, "cpu" | "cuda" | "mps"),
        "resolved device must be a concrete device"
    );
    assert_eq!(verified_identity.device.as_deref(), Some(device));

    assert_eq!(runtime_identity.implementation, "cpython");
    assert_eq!(
        (runtime_identity.major, runtime_identity.minor),
        (3, 12),
        "pretrained parity requires pinned compatible CPython 3.12"
    );
    assert!(!runtime_identity.model_package_version.is_empty());

    assert_eq!(verified_identity.encoder_id, PINNED_ARTIFACT_ID);
    assert_eq!(verified_identity.encoder_sha256, PINNED_ARTIFACT_SHA256);
    assert_eq!(verified_identity.encoder_version, PINNED_REVISION);
    assert_eq!(
        verified_identity.model_revision.as_deref(),
        Some(PINNED_REVISION)
    );
    assert_eq!(
        verified_identity.preprocessing.as_deref(),
        Some(EXPECTED_PREPROCESSING)
    );
    assert_eq!(
        verified_identity.pooling.as_deref(),
        Some(EXPECTED_POOLING)
    );
    assert_eq!(verified_identity.scorer, None);
    assert!(!verified_identity.scorer_v1);
    assert_eq!(
        verified_identity.runtime,
        format!(
            "{}-{}-homework-model-{}",
            runtime_identity.implementation,
            runtime_identity.python_version,
            runtime_identity.model_package_version
        )
    );
}

fn assert_parity(
    chunks: &[Chunk],
    adapter_result: &homework_core::EncodingResult,
    adapter_empty: &homework_core::EncodingResult,
    reference: &DirectReference,
) {
    assert_eq!(adapter_result.embeddings.len(), chunks.len());
    assert_eq!(adapter_result.artifact_id, reference.encoder_id);
    assert_eq!(adapter_result.artifact_sha256, reference.encoder_sha256);

    let expected_batch_sizes: Vec<usize> = chunks
        .chunks(ENCODE_BATCH_SIZE)
        .map(|batch| batch.len())
        .collect();
    assert_eq!(reference.batch_sizes, expected_batch_sizes);
    assert_eq!(
        reference.batch_sizes.len(),
        chunks.len().div_ceil(ENCODE_BATCH_SIZE)
    );
    assert!(
        reference
            .batch_sizes
            .iter()
            .all(|&size| (1..=ENCODE_BATCH_SIZE).contains(&size)),
        "every aligned batch must hold 1 through 16 chunks"
    );
    assert_eq!(reference.embeddings.len(), chunks.len());

    let mut offset = 0usize;
    for (batch_index, &batch_size) in reference.batch_sizes.iter().enumerate() {
        let adapter_batch = &adapter_result.embeddings[offset..offset + batch_size];
        let reference_batch = &reference.embeddings[offset..offset + batch_size];
        let chunk_batch = &chunks[offset..offset + batch_size];
        for ((chunk, adapter_embedding), (reference_id, reference_vector)) in
            chunk_batch.iter().zip(adapter_batch).zip(reference_batch)
        {
            assert_eq!(
                adapter_embedding.chunk_id, chunk.chunk_id,
                "adapter chunk id/order failed in batch {batch_index}"
            );
            assert_eq!(
                reference_id, &chunk.chunk_id,
                "direct Python chunk id/order failed in batch {batch_index}"
            );
            assert_eq!(
                adapter_embedding.vector.len(),
                reference.dimension,
                "adapter vector dimension failed in batch {batch_index}"
            );
            assert_eq!(
                reference_vector.len(),
                reference.dimension,
                "direct Python vector dimension failed in batch {batch_index}"
            );
            assert_eq!(reference.dimension, EXPECTED_DIMENSION);
            assert!(
                adapter_embedding.vector.iter().all(|value| value.is_finite()),
                "adapter vector must contain finite f32 values"
            );
            for (position, (actual, expected)) in adapter_embedding
                .vector
                .iter()
                .zip(reference_vector)
                .enumerate()
            {
                assert_close(
                    f64::from(*actual),
                    *expected,
                    &format!(
                        "batch {batch_index} chunk {} component {position}",
                        chunk.chunk_id
                    ),
                );
            }
        }
        offset += batch_size;
    }
    assert_eq!(offset, chunks.len());

    assert!(adapter_empty.embeddings.is_empty());
    assert_eq!(adapter_empty.artifact_id, reference.empty_artifact_id);
    assert_eq!(
        adapter_empty.artifact_sha256,
        reference.empty_artifact_sha256
    );
    assert_eq!(reference.empty_artifact_id, PINNED_ARTIFACT_ID);
    assert_eq!(reference.empty_artifact_sha256, PINNED_ARTIFACT_SHA256);
    assert_eq!(reference.empty_embedding_count, 0);
}

#[test]
#[ignore = "explicit optional real pretrained parity; requires pinned local snapshot, model/.venv runtime, and real-samples-v1 fixture"]
fn real_pretrained_snapshot_matches_direct_python_on_all_real_samples() {
    let project_python = project_python_executable();
    require_real_snapshot();
    let (prepared, manifest, chunks) = native_fixture_preparation();

    assert_pretrained_selection_errors();

    let invalid_device = EmbeddedModel::load_encoder(pretrained_spec_on_device("tpu"))
        .expect_err("invalid explicit device selector must be rejected");
    assert_eq!(invalid_device.code, "invalid_device");
    assert_eq!(invalid_device.category, "validation");
    assert!(!invalid_device.message.is_empty());

    let spec = pretrained_spec(
        PINNED_ARTIFACT_ID,
        PINNED_ARTIFACT_SHA256,
        SNAPSHOT_MODEL_ID,
        PINNED_REVISION,
    );
    let adapter = EmbeddedModel::load_encoder(spec).expect("pinned pretrained snapshot must load");
    assert!(adapter.is_parity_python(), "pretrained parity requires CPython 3.12");
    let encoder_identity = adapter.encoder_identity().clone();
    let runtime_identity = adapter.runtime_identity().clone();
    let verified_identity = adapter.verified_identity();
    assert_adapter_identity(&encoder_identity, &runtime_identity, &verified_identity);
    let resolved_device = encoder_identity
        .device
        .clone()
        .expect("pretrained adapter must record its resolved device");
    assert!(adapter.scorer_identity().is_none());
    assert!(adapter.identity().scorer.is_none());

    let score_error = adapter
        .score_features(&BTreeMap::new())
        .expect_err("encoder-only pretrained adapter must have no scorer");
    assert_eq!(score_error.code, "scorer_unavailable");
    assert_eq!(score_error.category, "artifact");

    let adapter_result = adapter
        .encode(&chunks)
        .expect("pretrained adapter must encode all native fixture chunks");
    let adapter_empty = adapter
        .encode(&[])
        .expect("empty batch must return empty ordered provenance");

    let mut wrong_revision_manifest = manifest.clone();
    wrong_revision_manifest.versions.tokenizer_revision = "0".repeat(40);
    let error = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&wrong_revision_manifest).with_encoder_only(&adapter),
    )
    .expect_err("manifest tokenizer revision mismatch must be refused before encoding");
    assert_eq!(error.code, "tokenizer_revision_mismatch");

    let mut wrong_encoder_manifest = manifest.clone();
    wrong_encoder_manifest.versions.encoder_artifact_id = format!("{SNAPSHOT_MODEL_ID}@other");
    let error = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&wrong_encoder_manifest).with_encoder_only(&adapter),
    )
    .expect_err("manifest encoder artifact mismatch must be refused before encoding");
    assert_eq!(error.code, "encoder_artifact_mismatch");

    let (subset_prepared, subset_manifest, subset_chunks) = native_subset_preparation();
    let default_subset_result = adapter
        .encode(&subset_chunks)
        .expect("default adapter must encode fixture subset");
    let real_pipeline = run_pipeline(
        &subset_prepared,
        PipelineOptions::lexical_only(&subset_manifest).with_encoder_only(&adapter),
    )
    .expect("encoder-only real pipeline must succeed");
    assert_encoder_only_real_pipeline(&adapter, &subset_manifest, &real_pipeline);
    let repeated_pipeline = run_pipeline(
        &subset_prepared,
        PipelineOptions::lexical_only(&subset_manifest).with_encoder_only(&adapter),
    )
    .expect("repeated encoder-only real pipeline must succeed");
    let comparison = compare_pipeline_outputs(
        &subset_prepared,
        &real_pipeline,
        &subset_prepared,
        &repeated_pipeline,
    )
    .expect("encoder-only real replay comparison must succeed");
    assert!(
        comparison.matched,
        "encoder-only real replay mismatches: {:?}",
        comparison.mismatches
    );
    let other_device = if resolved_device == "cuda" { "mps" } else { "cuda" };
    for (device, preprocessing, pooling) in [
        (Some(other_device), None, None),
        (None, Some("tampered-preprocessing"), None),
        (None, None, Some("tampered-pooling")),
    ] {
        let changed = replay_with_changed_encoder_metadata(
            &subset_prepared,
            &subset_manifest,
            &real_pipeline,
            device,
            preprocessing,
            pooling,
        );
        let error = compare_pipeline_outputs(
            &subset_prepared,
            &real_pipeline,
            &subset_prepared,
            &changed,
        )
        .expect_err(
            "changed encoder resolved device/preprocessing/pooling must fail replay provenance gate",
        );
        assert_eq!(error.code, "replay_provenance_mismatch");
    }

    drop(adapter);

    let cpu_adapter = EmbeddedModel::load_encoder(pretrained_spec_on_device("cpu"))
        .expect("explicit cpu device must load the pinned snapshot");
    let cpu_identity = cpu_adapter.verified_identity();
    assert_eq!(cpu_identity.device.as_deref(), Some("cpu"));
    assert_eq!(cpu_identity.encoder_id, PINNED_ARTIFACT_ID);
    assert_eq!(cpu_identity.encoder_sha256, PINNED_ARTIFACT_SHA256);
    assert_eq!(cpu_identity.encoder_version, verified_identity.encoder_version);
    assert_eq!(cpu_identity.preprocessing, verified_identity.preprocessing);
    assert_eq!(cpu_identity.pooling, verified_identity.pooling);
    assert_eq!(cpu_identity.runtime, verified_identity.runtime);
    let cpu_result = cpu_adapter
        .encode(&subset_chunks)
        .expect("explicit cpu adapter must encode fixture subset");
    let cpu_empty = cpu_adapter
        .encode(&[])
        .expect("explicit cpu empty batch must return empty ordered provenance");
    drop(cpu_adapter);
    let cpu_reference = python_reference(&project_python, &subset_chunks, "cpu");
    assert_eq!(cpu_reference.device, "cpu");
    assert_parity(&subset_chunks, &cpu_result, &cpu_empty, &cpu_reference);
    if resolved_device == "cpu" {
        assert_eq!(
            cpu_result.embeddings, default_subset_result.embeddings,
            "explicit cpu must preserve the default cpu path"
        );
    }

    let reference = python_reference(&project_python, &chunks, &resolved_device);
    assert_reference_provenance(&reference);
    assert_eq!(reference.device, resolved_device);
    assert_eq!(encoder_identity.artifact_id, reference.encoder_id);
    assert_eq!(encoder_identity.artifact_sha256, reference.encoder_sha256);
    assert_eq!(encoder_identity.device.as_deref(), Some(reference.device.as_str()));
    assert_eq!(encoder_identity.dimension, reference.dimension);
    assert_eq!(encoder_identity.version, reference.provenance.model_revision);
    assert_eq!(
        encoder_identity.normalization,
        reference.provenance.preprocessing
    );
    assert_eq!(encoder_identity.pooling, reference.provenance.pooling);
    assert_parity(&chunks, &adapter_result, &adapter_empty, &reference);
}
