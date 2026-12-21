use crate::coverage::PairStatus;
use crate::evidence::EvidenceSpanPair;
use crate::risk::{AlternativeExplanation, RiskBand};
use crate::{Id, Timestamp};

/// Human label ontology. Wire labels: `copying_positive`,
/// `shared_source_negative`, `permitted_collaboration_negative`,
/// `unrelated_negative`, `uncertain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    CopyingPositive,
    SharedSourceNegative,
    PermittedCollaborationNegative,
    UnrelatedNegative,
    Uncertain,
}

/// Pair or group targeted by a human disposition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewTarget {
    Pair { pair_id: Id },
    Group { group_id: Id },
}

/// Reviewer-submitted disposition before server-assigned identity and timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRequest {
    pub target: ReviewTarget,
    pub label: Label,
    pub rationale: String,
    pub definition_version: String,
    pub supporting_evidence_ids: Vec<Id>,
    /// Prior disposition corrected by this request, when applicable.
    pub supersedes_disposition_id: Option<Id>,
}

/// Recorded human disposition. It never follows automatically from a score.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewDisposition {
    pub disposition_id: Id,
    pub target: ReviewTarget,
    pub label: Label,
    pub rationale: String,
    pub reviewer_id: Id,
    pub adjudicator_id: Option<Id>,
    pub definition_version: String,
    pub recorded_at: Timestamp,
    pub supporting_evidence_ids: Vec<Id>,
    /// Prior disposition corrected by this disposition, when applicable.
    pub supersedes_disposition_id: Option<Id>,
}

/// Feedback must be adjudicated before use; one case cannot trigger online updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackAdjudication {
    Pending,
    Accepted,
    Rejected,
}

/// Versioned, authorized feedback record derived from a disposition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFeedback {
    pub feedback_id: Id,
    pub disposition_id: Id,
    pub version: String,
    pub authorized: bool,
    pub adjudication: FeedbackAdjudication,
}

/// Priority-ordered review queue within reviewer capacity.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewQueue {
    pub run_id: Id,
    pub threshold_policy_version: String,
    pub capacity: u32,
    pub coverage_incomplete: bool,
    pub coverage_caveat: Option<String>,
    pub items: Vec<ReviewQueueItem>,
}

/// Review queue entry with coverage, explanations, and evidence context.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewQueueItem {
    pub rank: u32,
    pub pair_id: Id,
    pub status: PairStatus,
    pub risk_band: Option<RiskBand>,
    pub coverage_caveat: Option<String>,
    pub explanations: Vec<AlternativeExplanation>,
    pub evidence: Vec<EvidenceSpanPair>,
    pub disposition: Option<ReviewDisposition>,
}
