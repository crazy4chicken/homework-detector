use crate::{Id, MediaType};

/// Whole-file and localized similarity observations, never calibrated risk.
#[derive(Clone, Debug, PartialEq)]
pub struct RawSimilarity {
    pub localized_match_strength: f64,
    /// Matched raw-byte coverage per side; unavailable (`None`) when either
    /// side has zero eligible raw bytes.
    pub left_matched_coverage: Option<f64>,
    pub right_matched_coverage: Option<f64>,
    pub spatial_distribution: f64,
    pub matched_chunk_pairs: u64,
    pub exact_match: bool,
}

/// Cohort baseline source. Empirical percentiles require sufficient peer pairs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaselineKind {
    Empirical,
    PooledPrior,
    TemplateAware,
}

/// Cohort baseline metadata, including contamination and small-cohort caveats.
#[derive(Clone, Debug, PartialEq)]
pub struct CohortBaseline {
    pub kind: BaselineKind,
    pub version: String,
    pub independent_peer_pairs: u64,
    /// Robust summary method, such as median/MAD or trimmed quantiles.
    pub estimator: String,
    pub contaminated: bool,
    pub fallback: Option<String>,
    pub small_cohort_caveat: bool,
}

/// Peer-relative measure. Focal pair and its submissions are excluded by contract.
#[derive(Clone, Debug, PartialEq)]
pub struct CohortRelative {
    pub anomaly_score: Option<f64>,
    pub percentile: Option<f64>,
    pub baseline: CohortBaseline,
    pub leave_cluster_out: bool,
}

/// Alternative explanations evaluated before copying-positive risk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplanationKind {
    SharedSource,
    PermittedCollaboration,
    CommonBoilerplate,
    RepeatedAcrossCohort,
}

/// Explanation with confidence and, for named sources, registry provenance only.
#[derive(Clone, Debug, PartialEq)]
pub struct AlternativeExplanation {
    pub kind: ExplanationKind,
    pub confidence: f64,
    /// Present only when a shared-source registry entry matches.
    pub registry_id: Option<Id>,
    /// Present only when permitted collaboration explains the evidence.
    pub collaboration_id: Option<Id>,
    pub evidence_ids: Vec<Id>,
    pub summary: String,
}

/// Whether alternative explanations account for the matched evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplanationStatus {
    Unexplained,
    PartiallyExplained,
    FullyExplained,
}

/// Calibration applicability and support counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupportScope {
    pub modality: Vec<MediaType>,
    pub languages: Vec<String>,
    pub length_regime: Option<String>,
    pub cohort_size_regime: Option<String>,
    pub assignment_family: Option<String>,
    pub support_count: u64,
}

/// Calibrated risk is only emitted inside its calibration support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplicabilityDomain {
    InDomain,
    OutOfDomain,
}

/// Uncertainty expressed as an interval, band, or explicit undefined state.
#[derive(Clone, Debug, PartialEq)]
pub enum Uncertainty {
    Interval {
        lower: f64,
        upper: f64,
        confidence_level: f64,
    },
    Band {
        label: String,
    },
    Undefined {
        reason: String,
    },
}

/// Calibrated risk target, reference population, and base-rate assumption.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibratedRisk {
    pub target: String,
    pub reference_population: String,
    pub base_rate: f64,
    pub value: f64,
    pub uncertainty: Uncertainty,
    pub applicability: ApplicabilityDomain,
    pub support: SupportScope,
}

/// Out-of-support output: ordinal score only, with no numeric probability.
#[derive(Clone, Debug, PartialEq)]
pub struct UncalibratedRisk {
    pub ordinal_score: f64,
    pub caveat: String,
    pub small_cohort_caveat: bool,
}

/// Model risk output: calibrated or explicitly uncalibrated.
#[derive(Clone, Debug, PartialEq)]
pub enum RiskEstimate {
    Calibrated(CalibratedRisk),
    Uncalibrated(UncalibratedRisk),
}

/// Versioned review-priority band label from the active threshold policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskBand {
    pub label: String,
}

/// Risk output with its threshold, calibration, and caveat context.
#[derive(Clone, Debug, PartialEq)]
pub struct RiskAssessment {
    pub estimate: RiskEstimate,
    pub band: Option<RiskBand>,
    pub calibration_version: Option<String>,
    pub threshold_policy_version: String,
    pub small_cohort_caveat: bool,
}
