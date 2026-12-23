//! Version-keyed, scoped, per-run preprocessing and embedding caches
//! (REQ-021, REQ-052).
//!
//! Cache keys are typed records over the resolved scope, effective analysis
//! context, content hash, and preprocessing versions; embedding keys extend
//! preprocessing keys with the actual loaded encoder identity, tokenizer
//! revision, and resolved pretrained runtime device. Caches are per-run
//! in-memory maps with no global or persisted state. Shared entries are
//! returned as reference-counted handles so a cache
//! hit does not copy chunk text or embedding vectors.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use sha2::{Digest, Sha256 as Hasher};

use crate::chunks::{CHUNKING_VERSION, FILTERING_VERSION};
use crate::model::ModelIdentity;
use crate::replay::AnalysisContextProvenance;
use crate::views::{VIEW_ID, VIEW_VERSION};
use crate::{DetectionScope, Sha256};

const SCOPE_DOMAIN: &[u8] = b"homework-detector/cache-scope/v1";

fn update_framed(hash: &mut Hasher, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn lowercase_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rendered = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}

fn scope_sha256(scope: &DetectionScope) -> Sha256 {
    let mut hash = Hasher::new();
    update_framed(&mut hash, SCOPE_DOMAIN);
    update_framed(&mut hash, scope.cohort_id.as_bytes());
    update_framed(&mut hash, scope.assignment_id.as_bytes());
    let mut included_cohort_ids: Vec<&str> = scope
        .included_cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    included_cohort_ids.sort_unstable();
    included_cohort_ids.dedup();
    hash.update((included_cohort_ids.len() as u64).to_be_bytes());
    for cohort_id in included_cohort_ids {
        update_framed(&mut hash, cohort_id.as_bytes());
    }
    match &scope.cross_cohort_authorization_id {
        Some(authorization_id) => {
            hash.update(1u64.to_be_bytes());
            update_framed(&mut hash, authorization_id.as_bytes());
        }
        None => hash.update(0u64.to_be_bytes()),
    }
    lowercase_hex(hash.finalize().as_slice())
}

/// Version-keyed preprocessing/chunking cache identity for one content file.
///
/// The key includes scope, effective analysis context, content hash, and the
/// preprocessing/chunking/filtering versions. Owner and file-specific chunk
/// provenance and identifiers are attached after cache lookup.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreprocessingCacheKey {
    pub scope_sha256: Sha256,
    pub analysis_context_sha256: Sha256,
    pub content_sha256: Sha256,
    pub view_id: String,
    pub view_version: String,
    pub chunking_version: String,
    pub filtering_version: String,
}

/// Per-run scope and analysis-context identity shared by cache keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheIdentity {
    pub scope_sha256: Sha256,
    pub analysis_context_sha256: Sha256,
}

impl CacheIdentity {
    /// Bind cache keys to the validated run scope and already verified
    /// effective analysis-context provenance.
    pub fn new(scope: &DetectionScope, analysis_context: &AnalysisContextProvenance) -> Self {
        Self {
            scope_sha256: scope_sha256(scope),
            analysis_context_sha256: analysis_context.sha256.clone(),
        }
    }

    /// Derive the preprocessing/chunking key for one content hash.
    pub fn preprocessing_key(&self, content_sha256: impl Into<Sha256>) -> PreprocessingCacheKey {
        PreprocessingCacheKey {
            scope_sha256: self.scope_sha256.clone(),
            analysis_context_sha256: self.analysis_context_sha256.clone(),
            content_sha256: content_sha256.into(),
            view_id: VIEW_ID.to_owned(),
            view_version: VIEW_VERSION.to_owned(),
            chunking_version: CHUNKING_VERSION.to_owned(),
            filtering_version: FILTERING_VERSION.to_owned(),
        }
    }
}

/// Version-keyed embedding cache identity extending a preprocessing key with
/// the actual loaded encoder identity, tokenizer revision, and resolved
/// pretrained runtime device.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EmbeddingCacheKey {
    pub preprocessing: PreprocessingCacheKey,
    pub encoder_artifact_id: String,
    pub encoder_artifact_sha256: Sha256,
    pub encoder_version: String,
    pub encoder_runtime: String,
    pub tokenizer_revision: String,
    /// Resolved pretrained runtime device carried as runtime provenance; a
    /// change invalidates affected embedding entries without changing
    /// preprocessing, content snapshot, or analysis-context identity.
    pub resolved_device: Option<String>,
}

impl EmbeddingCacheKey {
    /// Derive the embedding key from a preprocessing key, the actual verified
    /// model identity loaded for the run, and the declared tokenizer revision.
    pub fn new(
        preprocessing: &PreprocessingCacheKey,
        model: &ModelIdentity,
        tokenizer_revision: &str,
    ) -> Self {
        Self {
            preprocessing: preprocessing.clone(),
            encoder_artifact_id: model.encoder_id.clone(),
            encoder_artifact_sha256: model.encoder_sha256.clone(),
            encoder_version: model.encoder_version.clone(),
            encoder_runtime: model.runtime.clone(),
            tokenizer_revision: tokenizer_revision.to_owned(),
            resolved_device: model.device.clone(),
        }
    }
}

/// Content-derived preprocessing for one file: chunk text without owner or
/// file-specific identifiers.
pub struct PreprocessedFile {
    chunk_texts: Vec<String>,
}

impl PreprocessedFile {
    pub fn new(chunk_texts: Vec<String>) -> Self {
        Self { chunk_texts }
    }

    pub fn chunk_texts(&self) -> &[String] {
        &self.chunk_texts
    }
}

impl fmt::Debug for PreprocessedFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreprocessedFile")
            .field("chunk_count", &self.chunk_texts.len())
            .finish()
    }
}

/// Embedding vectors for one prepared file, sharing each vector allocation.
pub struct EmbeddedVectors {
    vectors: Vec<Rc<Vec<f32>>>,
}

impl EmbeddedVectors {
    pub fn new(vectors: Vec<Rc<Vec<f32>>>) -> Self {
        Self { vectors }
    }

    pub fn vectors(&self) -> &[Rc<Vec<f32>>] {
        &self.vectors
    }
}

impl fmt::Debug for EmbeddedVectors {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmbeddedVectors")
            .field("vector_count", &self.vectors.len())
            .finish()
    }
}

/// Per-run preprocessing/chunking cache keyed by content and versions.
pub struct PreprocessingCache {
    entries: HashMap<PreprocessingCacheKey, Rc<PreprocessedFile>>,
}

impl PreprocessingCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn get(&self, key: &PreprocessingCacheKey) -> Option<Rc<PreprocessedFile>> {
        self.entries.get(key).cloned()
    }

    pub fn insert(&mut self, key: PreprocessingCacheKey, value: Rc<PreprocessedFile>) {
        self.entries.insert(key, value);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for PreprocessingCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-run embedding cache keyed by preprocessing identity and actual model.
pub struct EmbeddingCache {
    entries: HashMap<EmbeddingCacheKey, Rc<EmbeddedVectors>>,
}

impl EmbeddingCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn get(&self, key: &EmbeddingCacheKey) -> Option<Rc<EmbeddedVectors>> {
        self.entries.get(key).cloned()
    }

    pub fn insert(&mut self, key: EmbeddingCacheKey, value: Rc<EmbeddedVectors>) {
        self.entries.insert(key, value);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for EmbeddingCache {
    fn default() -> Self {
        Self::new()
    }
}
