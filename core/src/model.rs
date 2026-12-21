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

/// Model-boundary failure with a redacted diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelError {
    pub code: String,
    /// Redacted diagnostic; must not contain submission content.
    pub message: String,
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
}
