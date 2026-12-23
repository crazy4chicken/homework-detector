//! In-process embedded CPython model adapter via PyO3 (REQ-060, REQ-067).
//!
//! The adapter loads the real `homework_model` Python package and its pinned
//! encoder/scorer artifacts in-process, keeps the loaded Python objects for
//! reuse, and exchanges typed chunks and features in memory only. There is no
//! RPC, subprocess, pipe, JSONL, or serialized bridge; only local artifact file
//! reads through the Python loaders are allowed.
//!
//! Encoder selection is explicit and closed through [`EncoderSpec`]: the
//! historical synthetic hashing fixture loads through `load_encoder`, and the
//! offline pretrained snapshot encoder loads through `load_pretrained_encoder`
//! with its fixed model ID, revision, and expected artifact digest. There is no
//! implicit default and no fallback between loaders or artifacts. Pretrained
//! loading carries the device resolved by the shared Python policy as runtime
//! provenance; omitting the explicit selector delegates the Python default
//! `auto` unchanged.
//!
//! Encoder calls are sliced into batches of [`ENCODE_BATCH_SIZE`] chunks (the
//! final batch holds 1 through 16 chunks; zero chunks returns an empty ordered
//! result with loaded artifact provenance without calling Python). Returned
//! chunk IDs, order, vector dimension, and finite `f32` values are verified on
//! every batch. Python model errors preserve their stable `code` and category
//! with static messages; non-model exceptions become
//! `unexpected_python_exception` / `model_internal` with a fixed diagnostic.
//!
//! The currently available synthetic linear scorer is loaded and usable only
//! for adapter interface and numerical parity checks through the inherent
//! [`EmbeddedModel::score_features`] method; it is classified as not v1
//! compatible. [`ModelBoundary::score`] and [`EmbeddedModel::score_v1`] both
//! require a loaded scorer that verifies the frozen v1 feature contract, so the
//! synthetic scorer cannot emit a scored claim through the trait boundary.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use pyo3::exceptions::{PyKeyboardInterrupt, PySystemExit};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use crate::chunks::TextChunk;
use crate::lexical::{PreparedChunk, PreparedFile, PreparedSubmission};
use crate::model::{
    Chunk, Embedding, EncodingResult, ModelBoundary, ModelError, ModelIdentity,
    is_resolved_runtime_device,
};
use crate::views::NormalizedView;
use crate::{MediaType, Sha256};

/// Maximum number of chunks exchanged in one in-process Python encode call.
pub const ENCODE_BATCH_SIZE: usize = 16;
/// Minimum supported Python series for the embedded adapter.
pub const MINIMUM_PYTHON_VERSION: (u32, u32) = (3, 11);
/// Python series pinned for the integrated demo and parity fixtures.
pub const PARITY_PYTHON_VERSION: (u32, u32) = (3, 12);
/// Sorted names of the frozen v1 symmetric scoring features.
pub const V1_SCORING_FEATURE_NAMES: [&str; 5] = [
    "bilateral_min_coverage",
    "max_char5_jaccard",
    "max_cosine",
    "missingness_flag",
    "robust_cohort_anomaly",
];

const V1_FEATURE_SCHEMA_VERSION: &str = "v1";
const V1_MISSINGNESS_RULE: &str = "unavailable_anomaly_zero_flag_one_v1";

/// Local artifact file plus the manifest-declared identity and SHA-256 that
/// the loaded Python object must return.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactSpec {
    pub path: PathBuf,
    pub artifact_id: String,
    pub artifact_sha256: Sha256,
}

impl ArtifactSpec {
    /// Build a checked artifact specification. The expected SHA-256 must be a
    /// 64-character lowercase hexadecimal digest.
    pub fn new(
        path: impl Into<PathBuf>,
        artifact_id: impl Into<String>,
        artifact_sha256: impl Into<String>,
    ) -> Result<Self, ModelError> {
        let spec = Self {
            path: path.into(),
            artifact_id: artifact_id.into(),
            artifact_sha256: artifact_sha256.into(),
        };
        spec.validate()?;
        Ok(spec)
    }

    fn validate(&self) -> Result<(), ModelError> {
        if self.path.as_os_str().is_empty() {
            return Err(ModelError::new(
                "invalid_artifact_path",
                "artifact",
                "artifact path is required",
            ));
        }
        if self.artifact_id.is_empty() {
            return Err(ModelError::new(
                "invalid_artifact_id",
                "artifact",
                "artifact identifier is required",
            ));
        }
        if !is_lowercase_sha256(&self.artifact_sha256) {
            return Err(ModelError::new(
                "invalid_artifact_sha256",
                "artifact",
                "artifact sha256 must be 64 lowercase hexadecimal characters",
            ));
        }
        Ok(())
    }
}

/// Explicit typed encoder selection naming the loader and artifact kind.
///
/// Selection is declarative and closed: there is no implicit default encoder
/// and no fallback between the historical hashing fixture encoder and the
/// offline pretrained snapshot encoder when loading, verification, or encoding
/// fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncoderSpec {
    /// Historical synthetic hashing fixture loaded through
    /// `homework_model.load_encoder`.
    Hashing(ArtifactSpec),
    /// Offline pretrained snapshot loaded through
    /// `homework_model.load_pretrained_encoder` with the fixed model ID,
    /// revision, and expected artifact identity/digest.
    Pretrained {
        artifact: ArtifactSpec,
        model_id: String,
        revision: String,
        /// Explicit device selector (`auto`, `cpu`, `cuda`, or `mps`).
        /// `None` delegates to the Python loader default `auto`; validation
        /// and resolution stay owned by the Python device policy.
        device: Option<String>,
    },
}

impl EncoderSpec {
    fn validate(&self) -> Result<(), ModelError> {
        match self {
            Self::Hashing(artifact) => artifact.validate(),
            Self::Pretrained {
                artifact,
                model_id,
                revision,
                device: _,
            } => {
                artifact.validate()?;
                if model_id.is_empty() {
                    return Err(ModelError::new(
                        "invalid_model_id",
                        "artifact",
                        "model identifier is required",
                    ));
                }
                if revision.is_empty() {
                    return Err(ModelError::new(
                        "invalid_revision",
                        "artifact",
                        "model revision is required",
                    ));
                }
                Ok(())
            }
        }
    }
}

/// Loaded and verified encoder artifact identity and parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderIdentity {
    pub artifact_id: String,
    pub artifact_sha256: Sha256,
    pub version: String,
    pub normalization: String,
    pub pooling: String,
    pub dimension: usize,
    /// Verified pretrained snapshot model revision when the tokenizer files
    /// are co-versioned with the snapshot; `None` for the historical hashing
    /// fixture encoder.
    pub model_revision: Option<String>,
    /// Resolved pretrained runtime device returned by Python
    /// (`cpu`, `cuda`, or `mps`); `None` for the historical hashing fixture
    /// encoder.
    pub device: Option<String>,
}

/// Whether a loaded scorer declares the frozen v1 feature contract.
///
/// Values are constructed only by the artifact loader from the verified loaded
/// scorer; callers outside this module cannot assert v1 compatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScorerCompatibility {
    v1_compatible: bool,
}

impl ScorerCompatibility {
    /// True only for a scorer declaring the frozen v1 feature contract.
    pub fn is_v1_compatible(self) -> bool {
        self.v1_compatible
    }

    fn v1_compatible() -> Self {
        Self {
            v1_compatible: true,
        }
    }

    fn synthetic_parity_only() -> Self {
        Self {
            v1_compatible: false,
        }
    }
}

/// Loaded and verified scorer artifact identity and feature declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScorerIdentity {
    pub artifact_id: String,
    pub artifact_sha256: Sha256,
    pub version: String,
    pub schema: String,
    pub feature_names: Vec<String>,
    pub feature_schema_version: Option<String>,
    pub missingness_rule: Option<String>,
    pub compatibility: ScorerCompatibility,
}

/// Embedded interpreter and model package runtime identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeIdentity {
    pub implementation: String,
    pub python_version: String,
    pub major: u32,
    pub minor: u32,
    pub micro: u32,
    pub model_package_version: String,
}

/// Complete loaded artifact and runtime identity provenance for one adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedModelIdentity {
    pub encoder: EncoderIdentity,
    pub scorer: Option<ScorerIdentity>,
    pub runtime: RuntimeIdentity,
}

/// In-process embedded CPython encoder and raw scorer implementing
/// [`ModelBoundary`]. Loaded Python objects are reused across calls and all
/// calls on one adapter are serialized while holding the GIL.
pub struct EmbeddedModel {
    module: Py<PyAny>,
    encoder: Py<PyAny>,
    scorer: Option<Py<PyAny>>,
    model_error_base: Py<PyAny>,
    identity: LoadedModelIdentity,
    call_lock: Mutex<()>,
}

impl fmt::Debug for EmbeddedModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmbeddedModel")
            .field("identity", &self.identity)
            .finish()
    }
}

impl EmbeddedModel {
    /// Load only the explicitly selected encoder through its declared
    /// `homework_model` loader, with expected digest and returned
    /// identity/provenance verification. No scorer is required.
    pub fn load_encoder(encoder: EncoderSpec) -> Result<Self, ModelError> {
        Self::load(encoder, None)
    }

    /// Load the explicitly selected encoder and, when supplied, a scorer
    /// through their concrete `homework_model` loaders. Interpreter
    /// initialization, import, artifact hash/id verification, returned
    /// identity/provenance checks, and revision binding happen before any
    /// model call is possible. There is no fallback between encoder kinds.
    pub fn load(encoder: EncoderSpec, scorer: Option<ArtifactSpec>) -> Result<Self, ModelError> {
        encoder.validate()?;
        if let Some(spec) = &scorer {
            spec.validate()?;
        }
        Python::initialize();
        Python::attach(|py| Self::load_attached(py, &encoder, scorer.as_ref()))
    }

    /// Complete loaded artifact and runtime identities.
    pub fn identity(&self) -> &LoadedModelIdentity {
        &self.identity
    }

    /// Loaded encoder identity and artifact parameters.
    pub fn encoder_identity(&self) -> &EncoderIdentity {
        &self.identity.encoder
    }

    /// Loaded scorer identity, when a scorer artifact is loaded.
    pub fn scorer_identity(&self) -> Option<&ScorerIdentity> {
        self.identity.scorer.as_ref()
    }

    /// Embedded interpreter and model package runtime identity.
    pub fn runtime_identity(&self) -> &RuntimeIdentity {
        &self.identity.runtime
    }

    /// Compatibility classification of the loaded scorer, if any.
    pub fn scorer_compatibility(&self) -> Option<ScorerCompatibility> {
        self.scorer_identity()
            .map(|identity| identity.compatibility)
    }

    /// True when the embedded interpreter is the pinned CPython 3.12 series.
    pub fn is_parity_python(&self) -> bool {
        self.identity.runtime.implementation == "cpython"
            && self.identity.runtime.major == PARITY_PYTHON_VERSION.0
            && self.identity.runtime.minor == PARITY_PYTHON_VERSION.1
    }

    /// Encode ordered chunks in batches of 16 through the loaded Python
    /// encoder. Zero chunks returns an empty ordered result with loaded
    /// artifact provenance. Chunk IDs, order, dimension, and finite `f32`
    /// components are verified across every batch; any mismatch fails the
    /// whole call with a typed error.
    pub fn encode_chunks(&self, chunks: &[Chunk]) -> Result<EncodingResult, ModelError> {
        validate_chunk_sequence(chunks)?;
        if chunks.is_empty() {
            return Ok(EncodingResult {
                artifact_id: self.identity.encoder.artifact_id.clone(),
                artifact_sha256: self.identity.encoder.artifact_sha256.clone(),
                embeddings: Vec::new(),
            });
        }

        let _guard = self.acquire_call_lock();
        let embeddings = Python::attach(|py| -> Result<Vec<Embedding>, ModelError> {
            let mut embeddings = Vec::with_capacity(chunks.len());
            for batch in chunks.chunks(ENCODE_BATCH_SIZE) {
                let mut batch_embeddings = self.encode_batch(py, batch)?;
                embeddings.append(&mut batch_embeddings);
            }
            Ok(embeddings)
        })?;

        Ok(EncodingResult {
            artifact_id: self.identity.encoder.artifact_id.clone(),
            artifact_sha256: self.identity.encoder.artifact_sha256.clone(),
            embeddings,
        })
    }

    /// Return the raw Python scorer float for a unique named feature map.
    ///
    /// This raw boundary is usable for isolated synthetic scorer parity checks.
    /// A v1 scored claim must first pass [`Self::require_v1_scorer`] (or call
    /// [`Self::score_v1`]); no calibrated probability is returned here.
    pub fn score_features(&self, features: &BTreeMap<String, f64>) -> Result<f64, ModelError> {
        let Some(scorer) = &self.scorer else {
            return Err(scorer_unavailable());
        };
        let _guard = self.acquire_call_lock();
        Python::attach(|py| {
            let model_error_base = self.model_error_base.bind(py);
            let mapping = PyDict::new(py);
            for (name, value) in features {
                mapping
                    .set_item(name.as_str(), *value)
                    .map_err(|error| map_python_error(py, error, model_error_base))?;
            }
            let result = scorer
                .bind(py)
                .call_method1("score", (mapping,))
                .map_err(|error| map_python_error(py, error, model_error_base))?;
            let score: f64 = result
                .extract()
                .map_err(|error| map_python_error(py, error, model_error_base))?;
            if !score.is_finite() {
                return Err(non_finite_score());
            }
            Ok(score)
        })
    }

    /// Require a loaded scorer that declares the frozen v1 five-feature
    /// contract, v1 feature schema version, and v1 missingness rule. The
    /// currently delivered synthetic scorer is deliberately rejected.
    pub fn require_v1_scorer(&self) -> Result<(), ModelError> {
        match self.identity.scorer.as_ref() {
            None => Err(scorer_unavailable()),
            Some(identity) if identity.compatibility.is_v1_compatible() => Ok(()),
            Some(_) => Err(scorer_not_compatible()),
        }
    }

    /// Score only after verifying the loaded scorer declares the v1 contract.
    pub fn score_v1(&self, features: &BTreeMap<String, f64>) -> Result<f64, ModelError> {
        self.require_v1_scorer()?;
        self.score_features(features)
    }

    fn acquire_call_lock(&self) -> MutexGuard<'_, ()> {
        self.call_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn load_attached(
        py: Python<'_>,
        encoder_spec: &EncoderSpec,
        scorer_spec: Option<&ArtifactSpec>,
    ) -> Result<Self, ModelError> {
        let runtime = read_runtime_identity(py).map_err(|error| map_setup_error(py, error))?;
        if runtime.implementation != "cpython"
            || runtime.major != MINIMUM_PYTHON_VERSION.0
            || runtime.minor < MINIMUM_PYTHON_VERSION.1
        {
            return Err(ModelError::new(
                "python_incompatible",
                "runtime",
                "incompatible Python interpreter",
            ));
        }

        if matches!(encoder_spec, EncoderSpec::Pretrained { .. }) {
            configure_pretrained_tqdm_lock(py)?;
        }

        let module = import_model(py).map_err(|_| {
            ModelError::new(
                "model_import_failed",
                "runtime",
                "homework_model Python package could not be imported",
            )
        })?;
        let model_error_base = module.getattr("ModelError").map_err(|_| {
            ModelError::new(
                "model_import_failed",
                "runtime",
                "homework_model Python package is missing its boundary types",
            )
        })?;

        let (encoder, encoder_identity) = match encoder_spec {
            EncoderSpec::Hashing(spec) => {
                load_encoder_attached(py, &module, &model_error_base, spec)?
            }
            EncoderSpec::Pretrained {
                artifact,
                model_id,
                revision,
                device,
            } => load_pretrained_encoder_attached(
                py,
                &module,
                &model_error_base,
                artifact,
                model_id,
                revision,
                device.as_deref(),
            )?,
        };
        let (scorer, scorer_identity) = match scorer_spec {
            Some(spec) => {
                let (scorer, identity) =
                    load_scorer_attached(py, &module, &model_error_base, spec)?;
                (Some(scorer), Some(identity))
            }
            None => (None, None),
        };

        let module = module.into_any().unbind();
        let model_error_base = model_error_base.unbind();
        Ok(Self {
            module,
            encoder,
            scorer,
            model_error_base,
            identity: LoadedModelIdentity {
                encoder: encoder_identity,
                scorer: scorer_identity,
                runtime,
            },
            call_lock: Mutex::new(()),
        })
    }

    fn encode_batch(&self, py: Python<'_>, batch: &[Chunk]) -> Result<Vec<Embedding>, ModelError> {
        let model_error_base = self.model_error_base.bind(py);
        let module = self.module.bind(py);
        let chunk_class = module
            .getattr("Chunk")
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let media_class = module
            .getattr("MediaType")
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let media_text = media_class
            .getattr("TEXT")
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let media_code = media_class
            .getattr("CODE")
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let media_mixed = media_class
            .getattr("MIXED")
            .map_err(|error| map_python_error(py, error, model_error_base))?;

        let py_batch = PyList::empty(py);
        for chunk in batch {
            let media = match chunk.media_type {
                MediaType::Text => media_text.clone(),
                MediaType::Code => media_code.clone(),
                MediaType::Mixed => media_mixed.clone(),
            };
            let py_chunk = chunk_class
                .call1((chunk.chunk_id.as_str(), chunk.text.as_str(), media))
                .map_err(|error| map_python_error(py, error, model_error_base))?;
            py_batch
                .append(py_chunk)
                .map_err(|error| map_python_error(py, error, model_error_base))?;
        }

        let result = self
            .encoder
            .bind(py)
            .call_method1("encode", (py_batch,))
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let artifact_id: String = result
            .getattr("artifact_id")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let artifact_sha256: String = result
            .getattr("artifact_sha256")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        if artifact_id != self.identity.encoder.artifact_id {
            return Err(encoder_artifact_id_mismatch());
        }
        if artifact_sha256 != self.identity.encoder.artifact_sha256 {
            return Err(encoder_artifact_hash_mismatch());
        }

        let embeddings = result
            .getattr("embeddings")
            .map_err(|error| map_python_error(py, error, model_error_base))?;
        let mut returned = Vec::with_capacity(batch.len());
        for item in embeddings
            .try_iter()
            .map_err(|error| map_python_error(py, error, model_error_base))?
        {
            let item = item.map_err(|error| map_python_error(py, error, model_error_base))?;
            let Some(expected) = batch.get(returned.len()) else {
                return Err(embedding_count_mismatch());
            };
            let chunk_id: String = item
                .getattr("chunk_id")
                .and_then(|value| value.extract())
                .map_err(|error| map_python_error(py, error, model_error_base))?;
            if chunk_id != expected.chunk_id {
                return Err(chunk_order_mismatch());
            }
            let vector_object = item
                .getattr("vector")
                .map_err(|error| map_python_error(py, error, model_error_base))?;
            let mut raw_vector = Vec::new();
            for component in vector_object
                .try_iter()
                .map_err(|error| map_python_error(py, error, model_error_base))?
            {
                let component =
                    component.map_err(|error| map_python_error(py, error, model_error_base))?;
                raw_vector.push(
                    component
                        .extract::<f64>()
                        .map_err(|error| map_python_error(py, error, model_error_base))?,
                );
            }
            if raw_vector.len() != self.identity.encoder.dimension {
                return Err(invalid_vector_dimension());
            }
            let mut vector = Vec::with_capacity(raw_vector.len());
            for value in raw_vector {
                if !value.is_finite() {
                    return Err(non_finite_vector());
                }
                let component = value as f32;
                if !component.is_finite() {
                    return Err(non_finite_vector());
                }
                vector.push(component);
            }
            returned.push(Embedding { chunk_id, vector });
        }
        if returned.len() != batch.len() {
            return Err(embedding_count_mismatch());
        }
        Ok(returned)
    }
}

impl ModelBoundary for EmbeddedModel {
    fn encode(&self, chunks: &[Chunk]) -> Result<EncodingResult, ModelError> {
        self.encode_chunks(chunks)
    }

    fn score(&self, features: &BTreeMap<String, f64>) -> Result<f64, ModelError> {
        self.score_v1(features)
    }

    fn verified_identity(&self) -> ModelIdentity {
        let encoder = &self.identity.encoder;
        let scorer = self.identity.scorer.as_ref();
        let scorer_v1 = scorer
            .map(|identity| identity.compatibility.is_v1_compatible())
            .unwrap_or(false);
        let runtime = &self.identity.runtime;
        let pretrained = encoder.model_revision.is_some();
        ModelIdentity {
            encoder_id: encoder.artifact_id.clone(),
            encoder_sha256: encoder.artifact_sha256.clone(),
            encoder_version: encoder.version.clone(),
            model_revision: encoder.model_revision.clone(),
            preprocessing: pretrained.then(|| encoder.normalization.clone()),
            pooling: pretrained.then(|| encoder.pooling.clone()),
            device: encoder.device.clone(),
            scorer: scorer.map(|identity| {
                (
                    identity.artifact_id.clone(),
                    identity.artifact_sha256.clone(),
                    identity.version.clone(),
                )
            }),
            scorer_v1,
            runtime: deterministic_runtime_identity(runtime),
        }
    }
}

fn deterministic_runtime_identity(runtime: &RuntimeIdentity) -> String {
    format!(
        "{}-{}-homework-model-{}",
        runtime.implementation, runtime.python_version, runtime.model_package_version
    )
}

/// Reusable cosine similarity between two equal-length finite embedding
/// vectors, matching the model boundary semantics: a zero vector has
/// similarity `0.0`, and the result is symmetric. Dimension mismatch and
/// non-finite components return typed validation errors.
pub fn cosine_similarity(left: &[f32], right: &[f32]) -> Result<f64, ModelError> {
    if left.len() != right.len() {
        return Err(ModelError::new(
            "dimension_mismatch",
            "validation",
            "vectors must have the same dimension",
        ));
    }
    if left.iter().any(|value| !value.is_finite()) || right.iter().any(|value| !value.is_finite()) {
        return Err(ModelError::new(
            "invalid_vector",
            "validation",
            "vectors must contain finite numbers",
        ));
    }
    let left_norm_sq = compensated_sum(
        left.iter()
            .map(|&value| f64::from(value) * f64::from(value)),
    );
    let right_norm_sq = compensated_sum(
        right
            .iter()
            .map(|&value| f64::from(value) * f64::from(value)),
    );
    if left_norm_sq == 0.0 || right_norm_sq == 0.0 {
        return Ok(0.0);
    }
    let dot = compensated_sum(
        left.iter()
            .zip(right)
            .map(|(&a, &b)| f64::from(a) * f64::from(b)),
    );
    Ok(dot / (left_norm_sq * right_norm_sq).sqrt())
}

/// Build one model-boundary chunk from a normalized view and a chunk produced
/// for that view. Returns `None` when the chunk's view range is not a valid
/// UTF-8 slice of the view.
pub fn model_chunk(view: &NormalizedView, chunk: &TextChunk) -> Option<Chunk> {
    let text = view.text().get(chunk.view_range.clone())?;
    Some(Chunk {
        chunk_id: chunk.id.clone(),
        text: text.to_owned(),
        media_type: chunk.media_type,
    })
}

/// Build one model-boundary chunk from a prepared lexical chunk and its file.
pub fn prepared_model_chunk(file: &PreparedFile<'_>, chunk: &PreparedChunk) -> Chunk {
    model_chunk(file.view(), chunk.text_chunk())
        .expect("prepared chunk range must lie within its file's normalized view")
}

/// Build ordered model-boundary chunks for one prepared file in chunk ordinal
/// order.
pub fn chunks_for_prepared_file(file: &PreparedFile<'_>) -> Vec<Chunk> {
    file.chunks()
        .iter()
        .map(|chunk| prepared_model_chunk(file, chunk))
        .collect()
}

/// Build ordered model-boundary chunks for one prepared submission across its
/// files in prepared file order and chunk ordinal order.
pub fn chunks_for_prepared_submission(submission: &PreparedSubmission<'_>) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    for file in submission.files() {
        chunks.extend(chunks_for_prepared_file(file));
    }
    chunks
}

/// Encode all chunks of one prepared file through any [`ModelBoundary`],
/// preserving prepared chunk order and IDs.
pub fn encode_prepared_file(
    boundary: &dyn ModelBoundary,
    file: &PreparedFile<'_>,
) -> Result<EncodingResult, ModelError> {
    let chunks = chunks_for_prepared_file(file);
    boundary.encode(&chunks)
}

/// Encode all chunks of one prepared submission through any [`ModelBoundary`],
/// preserving prepared file and chunk order and IDs.
pub fn encode_prepared_submission(
    boundary: &dyn ModelBoundary,
    submission: &PreparedSubmission<'_>,
) -> Result<EncodingResult, ModelError> {
    let chunks = chunks_for_prepared_submission(submission);
    boundary.encode(&chunks)
}

fn validate_chunk_sequence(chunks: &[Chunk]) -> Result<(), ModelError> {
    let mut seen = HashSet::with_capacity(chunks.len());
    for chunk in chunks {
        if chunk.chunk_id.is_empty() {
            return Err(ModelError::new(
                "invalid_chunk_id",
                "validation",
                "chunk_id must be a non-empty string",
            ));
        }
        if !seen.insert(chunk.chunk_id.as_str()) {
            return Err(ModelError::new(
                "duplicate_chunk_id",
                "validation",
                "chunk_id values must be unique",
            ));
        }
    }
    Ok(())
}

fn load_encoder_attached(
    py: Python<'_>,
    module: &Bound<'_, PyModule>,
    model_error_base: &Bound<'_, PyAny>,
    spec: &ArtifactSpec,
) -> Result<(Py<PyAny>, EncoderIdentity), ModelError> {
    let path = artifact_path_str(spec)?;
    let kwargs = PyDict::new(py);
    kwargs
        .set_item("expected_sha256", spec.artifact_sha256.as_str())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let loader = module
        .getattr("load_encoder")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let result = loader
        .call((path,), Some(&kwargs))
        .map_err(|error| map_python_error(py, error, model_error_base))?;

    let artifact_id: String = result
        .getattr("artifact_id")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let artifact_sha256: String = result
        .getattr("artifact_sha256")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    if artifact_id != spec.artifact_id {
        return Err(ModelError::new(
            "artifact_id_mismatch",
            "artifact",
            "loaded encoder artifact identifier does not match the manifest",
        ));
    }
    if artifact_sha256 != spec.artifact_sha256 {
        return Err(encoder_artifact_hash_mismatch());
    }

    let artifact = result
        .getattr("artifact")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let version: String = artifact
        .getattr("version")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let normalization: String = artifact
        .getattr("normalization")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let pooling: String = artifact
        .getattr("pooling")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let dimension: usize = artifact
        .getattr("dimension")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    if dimension == 0 {
        return Err(ModelError::new(
            "invalid_artifact",
            "artifact",
            "encoder artifact dimension must be positive",
        ));
    }

    Ok((
        result.unbind(),
        EncoderIdentity {
            artifact_id,
            artifact_sha256,
            version,
            normalization,
            pooling,
            dimension,
            model_revision: None,
            device: None,
        },
    ))
}

/// Supply tqdm's public `set_lock` with a standard thread `RLock` before the
/// first implicit default multiprocessing lock is constructed. Embedded
/// single-process pretrained loading never needs a multiprocessing lock, and
/// creating one would start a resource tracker backed by this native host
/// executable.
///
/// Runs only for the embedded pretrained path, only when the embedded
/// executable is this native host binary, and only when tqdm is importable
/// and has no existing lock, preserving standalone Python and custom locks.
/// Optional runtime failures remain owned by the subsequent loader call.
fn configure_pretrained_tqdm_lock(py: Python<'_>) -> Result<(), ModelError> {
    if !embedded_executable_matches_native(py)? {
        return Ok(());
    }
    let Ok(tqdm_module) = PyModule::import(py, "tqdm") else {
        return Ok(());
    };
    let Ok(tqdm_class) = tqdm_module.getattr("tqdm") else {
        return Ok(());
    };
    let builtins =
        PyModule::import(py, "builtins").map_err(|error| map_setup_error(py, error))?;
    let has_existing_lock = builtins
        .getattr("hasattr")
        .and_then(|function| function.call1((&tqdm_class, "_lock")))
        .and_then(|value| value.extract::<bool>())
        .map_err(|error| map_setup_error(py, error))?;
    if has_existing_lock {
        return Ok(());
    }
    let Ok(threading) = PyModule::import(py, "threading") else {
        return Ok(());
    };
    let Ok(set_lock) = tqdm_class.getattr("set_lock") else {
        return Ok(());
    };
    let lock = threading
        .getattr("RLock")
        .and_then(|class| class.call0())
        .map_err(|error| map_setup_error(py, error))?;
    set_lock
        .call1((lock,))
        .map_err(|error| map_setup_error(py, error))?;
    Ok(())
}

fn embedded_executable_matches_native(py: Python<'_>) -> Result<bool, ModelError> {
    let Ok(current_exe) = std::env::current_exe() else {
        return Ok(false);
    };
    let sys = PyModule::import(py, "sys").map_err(|error| map_setup_error(py, error))?;
    let executable = sys
        .getattr("executable")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|value| !value.is_empty());
    let Some(executable) = executable else {
        return Ok(false);
    };
    let current = std::fs::canonicalize(&current_exe).unwrap_or(current_exe);
    let embedded =
        std::fs::canonicalize(&executable).unwrap_or_else(|_| PathBuf::from(&executable));
    if cfg!(windows) {
        Ok(embedded
            .to_string_lossy()
            .eq_ignore_ascii_case(&current.to_string_lossy()))
    } else {
        Ok(embedded == current)
    }
}

fn load_pretrained_encoder_attached(
    py: Python<'_>,
    module: &Bound<'_, PyModule>,
    model_error_base: &Bound<'_, PyAny>,
    spec: &ArtifactSpec,
    model_id: &str,
    revision: &str,
    requested_device: Option<&str>,
) -> Result<(Py<PyAny>, EncoderIdentity), ModelError> {
    let path = artifact_path_str(spec)?;
    let expected_schema: String = module
        .getattr("PRETRAINED_ENCODER_SCHEMA")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let kwargs = PyDict::new(py);
    kwargs
        .set_item("model_id", model_id)
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    kwargs
        .set_item("revision", revision)
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    kwargs
        .set_item(
            "expected_artifact_sha256",
            spec.artifact_sha256.as_str(),
        )
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    if let Some(device) = requested_device {
        kwargs
            .set_item("device", device)
            .map_err(|error| map_python_error(py, error, model_error_base))?;
    }
    let loader = module
        .getattr("load_pretrained_encoder")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let result = loader
        .call((path,), Some(&kwargs))
        .map_err(|error| map_python_error(py, error, model_error_base))?;

    let artifact_id = required_pretrained_string_attr(&result, "artifact_id")?;
    let artifact_sha256 = required_pretrained_string_attr(&result, "artifact_sha256")?;
    if artifact_id != spec.artifact_id {
        return Err(encoder_artifact_id_mismatch());
    }
    if artifact_sha256 != spec.artifact_sha256 {
        return Err(encoder_artifact_hash_mismatch());
    }

    let returned_dimension = result
        .getattr("dimension")
        .ok()
        .and_then(|value| value.extract::<usize>().ok())
        .filter(|dimension| *dimension > 0)
        .ok_or_else(invalid_pretrained_provenance)?;
    let provenance = result
        .getattr("provenance")
        .map_err(|_| invalid_pretrained_provenance())?;
    let schema = required_provenance_string(&provenance, "schema")?;
    if schema != expected_schema {
        return Err(invalid_pretrained_provenance());
    }
    let provenance_model_id = required_provenance_string(&provenance, "model_id")?;
    if provenance_model_id != model_id {
        return Err(pretrained_model_id_mismatch());
    }
    let model_revision = required_provenance_string(&provenance, "model_revision")?;
    if model_revision != revision {
        return Err(pretrained_revision_mismatch());
    }
    let provenance_dimension = provenance
        .call_method1("get", ("dimension",))
        .ok()
        .and_then(|value| value.extract::<Option<usize>>().ok())
        .flatten()
        .filter(|dimension| *dimension > 0)
        .ok_or_else(invalid_pretrained_provenance)?;
    if provenance_dimension != returned_dimension {
        return Err(invalid_pretrained_provenance());
    }
    let normalization = required_provenance_string(&provenance, "preprocessing")?;
    let pooling = required_provenance_string(&provenance, "pooling")?;
    let device = required_pretrained_string_attr(&result, "device")?;
    if !is_resolved_runtime_device(&device) {
        return Err(invalid_pretrained_provenance());
    }
    if let Some(requested) = requested_device {
        if requested != "auto" && requested != device {
            return Err(pretrained_device_mismatch());
        }
    }

    Ok((
        result.unbind(),
        EncoderIdentity {
            artifact_id,
            artifact_sha256,
            version: model_revision.clone(),
            normalization,
            pooling,
            dimension: returned_dimension,
            model_revision: Some(model_revision),
            device: Some(device),
        },
    ))
}

fn required_pretrained_string_attr(
    object: &Bound<'_, PyAny>,
    name: &str,
) -> Result<String, ModelError> {
    object
        .getattr(name)
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|value| !value.is_empty())
        .ok_or_else(invalid_pretrained_provenance)
}

fn required_provenance_string(
    provenance: &Bound<'_, PyAny>,
    key: &str,
) -> Result<String, ModelError> {
    provenance
        .call_method1("get", (key,))
        .ok()
        .and_then(|value| value.extract::<Option<String>>().ok())
        .flatten()
        .filter(|value| !value.is_empty())
        .ok_or_else(invalid_pretrained_provenance)
}

fn load_scorer_attached(
    py: Python<'_>,
    module: &Bound<'_, PyModule>,
    model_error_base: &Bound<'_, PyAny>,
    spec: &ArtifactSpec,
) -> Result<(Py<PyAny>, ScorerIdentity), ModelError> {
    let path = artifact_path_str(spec)?;
    let kwargs = PyDict::new(py);
    kwargs
        .set_item("expected_sha256", spec.artifact_sha256.as_str())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let class = module
        .getattr("LinearScorer")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let loader = class
        .getattr("load")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let result = loader
        .call((path,), Some(&kwargs))
        .map_err(|error| map_python_error(py, error, model_error_base))?;

    let artifact_id: String = result
        .getattr("artifact_id")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let artifact_sha256: String = result
        .getattr("artifact_sha256")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    if artifact_id != spec.artifact_id {
        return Err(ModelError::new(
            "artifact_id_mismatch",
            "artifact",
            "loaded scorer artifact identifier does not match the manifest",
        ));
    }
    if artifact_sha256 != spec.artifact_sha256 {
        return Err(ModelError::new(
            "artifact_hash_mismatch",
            "artifact",
            "loaded scorer artifact hash does not match the manifest",
        ));
    }

    let feature_names: Vec<String> = result
        .getattr("feature_names")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let artifact = result
        .getattr("artifact")
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let version: String = artifact
        .getattr("version")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let schema: String = artifact
        .getattr("schema")
        .and_then(|value| value.extract())
        .map_err(|error| map_python_error(py, error, model_error_base))?;
    let feature_schema_version = optional_string_attr(&artifact, "feature_schema_version");
    let missingness_rule = optional_string_attr(&artifact, "missingness_rule");

    let mut declared_names = feature_names.clone();
    declared_names.sort();
    let mut expected_names = V1_SCORING_FEATURE_NAMES.to_vec();
    expected_names.sort();
    if declared_names != expected_names {
        return Err(ModelError::new(
            "scorer_feature_schema_mismatch",
            "artifact",
            "scorer artifact feature names do not match the v1 schema",
        ));
    }
    let compatibility = if feature_schema_version.as_deref() == Some(V1_FEATURE_SCHEMA_VERSION)
        && missingness_rule.as_deref() == Some(V1_MISSINGNESS_RULE)
    {
        ScorerCompatibility::v1_compatible()
    } else {
        ScorerCompatibility::synthetic_parity_only()
    };

    Ok((
        result.unbind(),
        ScorerIdentity {
            artifact_id,
            artifact_sha256,
            version,
            schema,
            feature_names,
            feature_schema_version,
            missingness_rule,
            compatibility,
        },
    ))
}

fn read_runtime_identity(py: Python<'_>) -> PyResult<RuntimeIdentity> {
    let sys = PyModule::import(py, "sys")?;
    let implementation = sys
        .getattr("implementation")?
        .getattr("name")?
        .extract::<String>()?;
    let version_info = sys.getattr("version_info")?;
    let major: u32 = version_info.getattr("major")?.extract()?;
    let minor: u32 = version_info.getattr("minor")?.extract()?;
    let micro: u32 = version_info.getattr("micro")?.extract()?;
    Ok(RuntimeIdentity {
        implementation,
        python_version: format!("{major}.{minor}.{micro}"),
        major,
        minor,
        micro,
        model_package_version: model_package_version(py),
    })
}

fn model_package_version(py: Python<'_>) -> String {
    if let Ok(metadata) = PyModule::import(py, "importlib.metadata") {
        if let Ok(version_function) = metadata.getattr("version") {
            if let Ok(value) = version_function.call1(("homework-model",)) {
                if let Ok(version) = value.extract::<String>() {
                    if !version.is_empty() {
                        return version;
                    }
                }
            }
        }
    }
    declared_model_version_from_pyproject().unwrap_or_else(|| "unavailable".to_owned())
}

fn declared_model_version_from_pyproject() -> Option<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/pyproject.toml");
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_project = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_project = trimmed == "[project]";
            continue;
        }
        if !in_project {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("version") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim();
        if let Some(value) = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
        {
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn import_model<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    match PyModule::import(py, "homework_model") {
        Ok(module) => Ok(module),
        Err(original) => {
            if add_default_model_path(py)? {
                PyModule::import(py, "homework_model").map_err(|_| original)
            } else {
                Err(original)
            }
        }
    }
}

fn add_default_model_path(py: Python<'_>) -> PyResult<bool> {
    let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/src");
    if !candidate.is_dir() {
        return Ok(false);
    }
    let rendered = candidate
        .canonicalize()
        .unwrap_or(candidate)
        .to_string_lossy()
        .into_owned();
    let sys = PyModule::import(py, "sys")?;
    let path = sys.getattr("path")?;
    let present = path
        .call_method1("__contains__", (rendered.as_str(),))?
        .extract::<bool>()?;
    if !present {
        path.call_method1("insert", (0usize, rendered.as_str()))?;
    }
    Ok(true)
}

fn artifact_path_str(spec: &ArtifactSpec) -> Result<&str, ModelError> {
    spec.path.to_str().ok_or_else(|| {
        ModelError::new(
            "invalid_artifact_path",
            "artifact",
            "artifact path must be valid UTF-8",
        )
    })
}

fn optional_string_attr(object: &Bound<'_, PyAny>, name: &str) -> Option<String> {
    object
        .getattr(name)
        .ok()
        .and_then(|value| value.extract::<String>().ok())
}

fn map_setup_error(py: Python<'_>, error: PyErr) -> ModelError {
    interrupt_error(py, &error).unwrap_or_else(|| {
        ModelError::new(
            "unexpected_python_exception",
            "model_internal",
            "unexpected Python exception",
        )
    })
}

fn map_python_error(
    py: Python<'_>,
    error: PyErr,
    model_error_base: &Bound<'_, PyAny>,
) -> ModelError {
    if let Some(interrupt) = interrupt_error(py, &error) {
        return interrupt;
    }
    let value = error.value(py).as_any();
    let is_model_error = value.is_instance(model_error_base).unwrap_or(false);
    if !is_model_error {
        return ModelError::new(
            "unexpected_python_exception",
            "model_internal",
            "unexpected Python exception",
        );
    }
    let code = value
        .getattr("code")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| "model_error".to_owned());
    let category = python_error_category(py, &error);
    let message = value
        .getattr("message")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| "model operation failed".to_owned());
    ModelError::new(code, category, message)
}

fn interrupt_error(py: Python<'_>, error: &PyErr) -> Option<ModelError> {
    if error.is_instance_of::<PyKeyboardInterrupt>(py) {
        return Some(ModelError::new(
            "python_interrupted",
            "interrupt",
            "Python interpreter interrupted",
        ));
    }
    if error.is_instance_of::<PySystemExit>(py) {
        return Some(ModelError::new(
            "python_exit_requested",
            "interrupt",
            "Python interpreter requested exit",
        ));
    }
    None
}

fn python_error_category(py: Python<'_>, error: &PyErr) -> &'static str {
    let exception_type = error.get_type(py);
    let Ok(mro) = exception_type.as_any().getattr("__mro__") else {
        return "model_error";
    };
    let Ok(classes) = mro.try_iter() else {
        return "model_error";
    };
    for class in classes {
        let Ok(class) = class else {
            break;
        };
        let Ok(name) = class
            .getattr("__name__")
            .and_then(|value| value.extract::<String>())
        else {
            continue;
        };
        match name.as_str() {
            "ValidationError" => return "validation",
            "ArtifactError" => return "artifact",
            "FeatureError" => return "feature",
            "SplitLeakageError" => return "split_leakage",
            "TrainingError" => return "training",
            "CalibrationError" => return "calibration",
            "EvaluationError" => return "evaluation",
            "PackageError" => return "package",
            "ModelError" => return "model_error",
            _ => {}
        }
    }
    "model_error"
}

fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    for value in values {
        let next = sum + value;
        if sum.abs() >= value.abs() {
            compensation += (sum - next) + value;
        } else {
            compensation += (value - next) + sum;
        }
        sum = next;
    }
    sum + compensation
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn encoder_artifact_id_mismatch() -> ModelError {
    ModelError::new(
        "artifact_id_mismatch",
        "artifact",
        "encoder returned a different artifact identifier",
    )
}

fn encoder_artifact_hash_mismatch() -> ModelError {
    ModelError::new(
        "artifact_hash_mismatch",
        "artifact",
        "encoder returned a different artifact hash",
    )
}

fn invalid_pretrained_provenance() -> ModelError {
    ModelError::new(
        "invalid_pretrained_provenance",
        "artifact",
        "pretrained encoder provenance is missing or malformed",
    )
}

fn pretrained_model_id_mismatch() -> ModelError {
    ModelError::new(
        "pretrained_model_id_mismatch",
        "artifact",
        "pretrained encoder returned a different model identifier",
    )
}

fn pretrained_revision_mismatch() -> ModelError {
    ModelError::new(
        "pretrained_revision_mismatch",
        "artifact",
        "pretrained encoder returned a different model revision",
    )
}

fn pretrained_device_mismatch() -> ModelError {
    ModelError::new(
        "pretrained_device_mismatch",
        "artifact",
        "pretrained encoder resolved a different runtime device",
    )
}

fn chunk_order_mismatch() -> ModelError {
    ModelError::new(
        "chunk_order_mismatch",
        "model_output",
        "encoder returned embeddings out of order",
    )
}

fn embedding_count_mismatch() -> ModelError {
    ModelError::new(
        "embedding_count_mismatch",
        "model_output",
        "encoder returned an unexpected number of embeddings",
    )
}

fn invalid_vector_dimension() -> ModelError {
    ModelError::new(
        "invalid_vector_dimension",
        "model_output",
        "embedding vector dimension does not match the encoder artifact",
    )
}

fn non_finite_vector() -> ModelError {
    ModelError::new(
        "non_finite_vector",
        "model_output",
        "embedding vector contains a non-finite component",
    )
}

fn non_finite_score() -> ModelError {
    ModelError::new(
        "non_finite_score",
        "model_output",
        "scorer returned a non-finite result",
    )
}

fn scorer_unavailable() -> ModelError {
    ModelError::new(
        "scorer_unavailable",
        "artifact",
        "no scorer artifact is loaded",
    )
}

fn scorer_not_compatible() -> ModelError {
    ModelError::new(
        "scorer_not_compatible",
        "artifact",
        "loaded scorer does not declare the v1 feature contract",
    )
}
