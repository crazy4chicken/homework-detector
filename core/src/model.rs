use std::collections::BTreeMap;

use crate::{Id, MediaType, Sha256};

/// Chunk submitted to the shared encoder in a normalized matching view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub chunk_id: Id,
    pub text: String,
    pub media_type: MediaType,
}

/// Embedding for one input chunk, carrying the same chunk identifier.
#[derive(Clone, Debug, PartialEq)]
pub struct Embedding {
    pub chunk_id: Id,
    pub vector: Vec<f32>,
}

/// Ordered embeddings plus pinned encoder artifact provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodingResult {
    pub artifact_id: String,
    pub artifact_sha256: Sha256,
    /// Embeddings in the same order as the input chunks.
    pub embeddings: Vec<Embedding>,
}

/// Model-boundary failure with stable code, category, and redacted diagnostic.
///
/// Categories mirror the Python model boundary: `validation`, `artifact`,
/// `feature`, `split_leakage`, `training`, `calibration`, `evaluation`,
/// `package`, `model_error`, and `model_internal`. Host-side adapter failures
/// use additional stable categories such as `runtime` or `model_output`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelError {
    pub code: String,
    /// Stable error category; preserves the Python model error class category
    /// for mapped model errors and never carries content.
    pub category: String,
    /// Redacted diagnostic; must not contain submission content.
    pub message: String,
}

impl ModelError {
    /// Construct a typed model error with a stable code, category, and redacted message.
    pub fn new(
        code: impl Into<String>,
        category: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            category: category.into(),
            message: message.into(),
        }
    }
}

/// Deterministic model identity verified from the loaded encoder/scorer
/// artifacts and runtime at load time.
///
/// Pipeline and replay provenance derive artifact and runtime records from
/// this identity instead of trusting caller-supplied compatibility claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelIdentity {
    pub encoder_id: String,
    pub encoder_sha256: String,
    pub encoder_version: String,
    /// Loaded scorer `(artifact_id, artifact_sha256, version)` when present.
    pub scorer: Option<(String, String, String)>,
    /// True only when the loaded scorer is verified v1 compatible.
    pub scorer_v1: bool,
    /// Deterministic runtime identity derived from interpreter and model package.
    pub runtime: String,
}

/// Shared encoder and raw scorer boundary. One encoder version applies to all chunks.
pub trait ModelBoundary {
    /// Encode chunks using one shared encoder and return embeddings in input order.
    fn encode(&self, chunks: &[Chunk]) -> Result<EncodingResult, ModelError>;

    /// Return a raw model score for a unique, order-independent ordered map of
    /// content-derived feature names to finite values; never a calibrated probability.
    /// Identity, author keys, timestamps, filenames, submission order, opaque IDs,
    /// and reviewer identity are prohibited as features.
    fn score(&self, features: &BTreeMap<String, f64>) -> Result<f64, ModelError>;

    /// Return the deterministic identity verified from the loaded artifacts and
    /// runtime. Implementations must derive this from actual loaded state.
    fn verified_identity(&self) -> ModelIdentity;
}
