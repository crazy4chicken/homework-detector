use crate::coverage::{CoverageLedger, CoverageReason, PairStatus};
use crate::evidence::EvidenceSpanPair;
use crate::input::{DetectionScope, Exclusion, RunInput, RunManifest};
use crate::risk::{
    AlternativeExplanation, CohortRelative, ExplanationStatus, RawSimilarity, RiskAssessment,
};
use crate::{ComparisonMode, Id, Timestamp, VersionRef};

/// Pair-level record covering evaluated, partial, and not-evaluated outcomes.
#[derive(Clone, Debug, PartialEq)]
pub struct PairRecord {
    pub pair_id: Id,
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    pub left_submission_id: Id,
    pub right_submission_id: Id,
    pub status: PairStatus,
    pub rank: Option<u64>,
    pub tie_breaker: String,
    pub raw_similarity: Option<RawSimilarity>,
    pub cohort_relative: Option<CohortRelative>,
    pub risk: Option<RiskAssessment>,
    pub explanations: Vec<AlternativeExplanation>,
    pub explanation_status: ExplanationStatus,
    pub evidence: Vec<EvidenceSpanPair>,
    pub reason_codes: Vec<CoverageReason>,
    pub versions: Vec<VersionRef>,
}

/// Navigational group summary; edges are evaluated pairs and never transitive inferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupSummary {
    pub group_id: Id,
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    pub submission_ids: Vec<Id>,
    pub evaluated_pair_ids: Vec<Id>,
    pub common_source_warning: bool,
    pub explanation_summary: Option<String>,
    pub threshold_policy_version: String,
}

/// Audited action classes; records must not include raw submission content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditAction {
    RunCreated,
    ValidationCompleted,
    DetectionCompleted,
    EvidenceEmitted,
    EvidenceRejected,
    ReviewRecorded,
    ReviewCorrected,
    FeedbackAdjudicated,
    AccessDenied,
    SubmissionWithdrawn,
    Other,
}

/// Deterministic audit-log entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRecord {
    pub sequence: u64,
    pub actor_id: Id,
    pub action: AuditAction,
    pub target_id: Option<Id>,
    pub recorded_at: Timestamp,
}

/// Complete deterministic run output along with its coverage, pairs, and audit trail.
#[derive(Clone, Debug, PartialEq)]
pub struct RunArtifact {
    pub manifest: RunManifest,
    pub coverage: CoverageLedger,
    pub pairs: Vec<PairRecord>,
    pub groups: Vec<GroupSummary>,
    pub exclusions: Vec<Exclusion>,
    pub audit_log: Vec<AuditRecord>,
}

/// Run-level failure with a redacted diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectionError {
    pub code: String,
    /// Redacted diagnostic; must not contain submission content.
    pub message: String,
}

/// Detection orchestration boundary. Implementations live outside this crate.
pub trait DetectionEngine {
    fn detect(&self, input: RunInput) -> Result<RunArtifact, DetectionError>;
}
