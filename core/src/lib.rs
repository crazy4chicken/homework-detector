//! Standalone typed domain contracts, immutable run preparation, and the
//! offline detection pipeline for the homework copying-risk detection engine.
//!
//! This crate contains public domain types, input validation helpers, immutable
//! content snapshots, exhaustive pair enumeration, the deterministic offline
//! detection pipeline, and the in-process embedded CPython model adapter. It
//! does not implement HTTP serving or persistence.

mod digest;
mod pairs;
mod prepare;
mod snapshot;
mod validation;

/// Pinned per-run hard limits enforced before acceptance.
pub(crate) const MAX_SUBMISSIONS: usize = 500;
pub(crate) const MAX_FILE_DECODED_BYTES: usize = 1_048_576;
pub(crate) const MAX_TOTAL_DECODED_BYTES: usize = 33_554_432;

pub mod baseline;
pub mod cache;
pub mod chunks;
pub mod coverage;
pub mod detection;
#[cfg(feature = "python")]
pub mod embedding;
#[cfg(feature = "evaluation")]
pub mod evaluation;
pub mod evidence;
pub mod groups;
pub mod input;
pub mod lexical;
pub mod model;
pub mod pipeline;
pub mod policy;
pub mod replay;
pub mod retrieval;
pub mod review;
pub mod risk;
pub mod views;

pub use coverage::*;
pub use detection::*;
#[cfg(feature = "evaluation")]
pub use evaluation::*;
pub use evidence::*;
pub use input::*;
pub use model::*;
pub use pairs::ExhaustivePair;
pub use prepare::{PreparedRun, SnapshotSource, SnapshotSubmission};
pub use review::*;
pub use risk::*;
pub use snapshot::SnapshotFile;

/// Opaque string identifier. No ordering or meaning is implied.
pub type Id = String;

/// SHA-256 digest as lowercase hexadecimal text.
pub type Sha256 = String;

/// RFC 3339 timestamp in UTC.
pub type Timestamp = String;

/// Media type of a submission file or chunk. Wire labels: `text`, `code`, `mixed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaType {
    Text,
    Code,
    Mixed,
}

/// Pair comparison mode. Wire labels: `exhaustive`, `candidate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparisonMode {
    Exhaustive,
    Candidate,
}

/// Name/value parameter recorded for a versioned configuration or index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedParameter {
    pub name: String,
    pub value: String,
}

/// Identifies a versioned component contributing to an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionedComponent {
    Pipeline,
    Encoder,
    Normalization,
    Chunking,
    CandidateIndex,
    Calibration,
    ThresholdPolicy,
}

/// Version reference preserved on pair records for end-to-end provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRef {
    pub component: VersionedComponent,
    pub version: String,
    pub artifact_id: Option<String>,
    pub artifact_sha256: Option<Sha256>,
}
