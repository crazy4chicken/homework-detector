use crate::input::DetectionScope;
use crate::{ComparisonMode, NamedParameter};

/// Pair coverage status. Wire labels: `evaluated`, `partial`, `not_evaluated`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairStatus {
    Evaluated,
    Partial,
    NotEvaluated,
}

/// Exact reasons a pair was not evaluated. Wire labels: `blocking`, `budget`,
/// `invalid_content`, `excluded_scope`, `unsupported_media`, `other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverageReason {
    Blocking,
    Budget,
    InvalidContent,
    ExcludedScope,
    UnsupportedMedia,
    Other,
}

/// Count of missing pairs for one reason code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonCount {
    pub reason: CoverageReason,
    pub count: u64,
}

/// Explicit accounting of eligible, candidate, evaluated, and missing pairs.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageLedger {
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    pub eligible_pairs: u64,
    pub candidate_pairs: u64,
    /// Includes `partial_pairs`.
    pub evaluated_pairs: u64,
    /// Evaluated pairs with partial file coverage; included in `evaluated_pairs`.
    pub partial_pairs: u64,
    /// Equals `eligible_pairs - evaluated_pairs`.
    pub not_evaluated_pairs: u64,
    /// Sums to `not_evaluated_pairs`.
    pub not_evaluated_by_reason: Vec<ReasonCount>,
    /// True only when every eligible pair was evaluated without partial coverage.
    pub complete: bool,
    /// Exact inclusion rules for pairs that may be enumerated.
    pub inclusion_rules: String,
    /// Authorized enumeration rule when missing pairs cannot be listed exhaustively.
    pub enumeration_rule: Option<String>,
    pub recall: CandidateRecall,
    pub approximation: Option<Approximation>,
}

/// Candidate-mode recall disclosure: a validated estimate or `unknown`.
#[derive(Clone, Debug, PartialEq)]
pub enum CandidateRecall {
    Validated {
        estimate: f64,
        lower: f64,
        upper: f64,
        confidence_level: f64,
        reference: String,
    },
    Unknown {
        method_version: String,
        blind_spots: Vec<String>,
    },
}

/// Versioned approximate index and parameters used inside pair or candidate search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approximation {
    pub index_version: String,
    pub parameters: Vec<NamedParameter>,
}
