use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{ComparisonMode, Id, MediaType, NamedParameter, Sha256, Timestamp};

/// Complete authorized run input: declared manifest, raw submissions, and
/// server-resolved trusted scope context.
#[derive(Clone, Debug, PartialEq)]
pub struct RunInput {
    pub manifest: RunManifest,
    pub submissions: Vec<Submission>,
    /// Server-resolved cohort membership and cross-cohort approval context.
    pub trusted_context: TrustedRunContext,
}

/// Run configuration and declared scope, fixed before scoring.
#[derive(Clone, Debug, PartialEq)]
pub struct RunManifest {
    pub schema_version: String,
    pub policy_version: String,
    pub run_id: Id,
    pub cohort_id: Id,
    pub assignment_id: Id,
    pub comparison_scope: ComparisonScope,
    pub mode: ComparisonMode,
    /// Required in candidate mode; absent in exhaustive mode.
    pub candidate_policy: Option<CandidatePolicy>,
    pub shared_sources: Vec<SharedSource>,
    pub collaboration_groups: Vec<CollaborationGroup>,
    pub versions: VersionManifest,
}

/// Content-based candidate generation signals. Wire labels: `exact_hash`,
/// `lexical_fingerprint`, `encoder_retrieval`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateSignal {
    ExactHash,
    LexicalFingerprint,
    EncoderRetrieval,
}

/// Versioned approximate index and parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateIndexSpec {
    pub version: String,
    pub parameters: Vec<NamedParameter>,
}

/// Candidate-generation policy recorded with the run manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidatePolicy {
    pub signals: Vec<CandidateSignal>,
    pub budget_pair_ceiling: Option<u64>,
    pub blocking_policy_version: String,
    pub approximate_index: Option<CandidateIndexSpec>,
}

/// Authorized comparison boundary. Multiple cohorts require explicit authorization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonScope {
    pub cohort_ids: Vec<Id>,
    /// Request declaration only; never proof of authorization.
    pub cross_cohort_authorized: bool,
}

/// Resolved scope carried by coverage summaries and pair records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectionScope {
    pub cohort_id: Id,
    pub assignment_id: Id,
    pub included_cohort_ids: Vec<Id>,
    pub cross_cohort_authorization_id: Option<Id>,
}

/// Recorded approval for explicitly authorized cross-cohort comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossCohortAuthorization {
    pub authorization_id: Id,
    pub assignment_id: Id,
    pub cohort_ids: Vec<Id>,
    pub authorized_by: Id,
    pub recorded_at: Timestamp,
}

/// Server-resolved trusted scope context. Request flags are never authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedRunContext {
    /// Trusted cohort membership keyed by submission ID.
    pub submission_cohorts: BTreeMap<Id, Id>,
    /// Trusted cross-cohort approval, when multiple cohorts are compared.
    pub cross_cohort_authorization: Option<CrossCohortAuthorization>,
}

/// One submission within the declared scope.
#[derive(Clone, Debug, PartialEq)]
pub struct Submission {
    pub submission_id: Id,
    /// Pseudonymous author key, never a real identity.
    pub author_key: Option<String>,
    pub language: Option<String>,
    pub files: Vec<RawFile>,
}

/// Raw file content as base64. Stored bytes are immutable for the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFile {
    pub file_id: Id,
    pub filename: String,
    pub media_type: MediaType,
    pub content_base64: String,
    /// SHA-256 of the immutable raw file bytes.
    pub content_sha256: Sha256,
}

/// Authorized known shared source used only as an alternative explanation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedSource {
    pub registry_id: Id,
    pub provenance: String,
    pub cohort_id: Id,
    pub assignment_id: Id,
    pub files: Vec<RawFile>,
}

/// Declared permitted-collaboration membership.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollaborationGroup {
    pub collaboration_id: Id,
    pub submission_ids: Vec<Id>,
}

/// Typed owner of an exclusion: either a declared submission or a declared
/// shared-source registry entry. An owner always has a stable identifier.
/// Owner identifiers are shared so repeated file exclusions do not copy IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExclusionOwner {
    Submission(Arc<str>),
    SharedSource(Arc<str>),
}

/// Isolated validation defect. A defective file must not abort the cohort.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    pub owner: ExclusionOwner,
    pub file_id: Option<Id>,
    pub reason: ExclusionReason,
    /// Redacted diagnostic; must not contain submission content.
    pub message: String,
}

/// Validation and isolation reason codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExclusionReason {
    Unreadable,
    UnsafePath,
    UnsupportedMedia,
    Undecodable,
    HashMismatch,
    Oversized,
    DuplicateSubmissionId,
    DuplicateFileId,
    MissingScope,
    UnauthorizedCrossCohort,
    Other,
}

/// Versioned provenance required by every run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionManifest {
    pub input_snapshot_sha256: Sha256,
    pub pipeline_version: String,
    pub normalization_versions: Vec<String>,
    pub chunking_version: String,
    pub candidate_index_version: Option<String>,
    pub candidate_index_parameters: Vec<NamedParameter>,
    pub encoder_artifact_id: String,
    pub encoder_artifact_sha256: Sha256,
    pub tokenizer_revision: String,
    pub calibration_version: Option<String>,
    pub threshold_policy_version: String,
    pub configuration_version: String,
    pub random_seed: u64,
    pub runtime_version: String,
    pub handoff_version: String,
}
