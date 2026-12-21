//! Coverage ledger construction, independent reconciliation, and candidate
//! recall disclosure.
//!
//! The ledger is derived from the prepared eligible unordered pairs, one
//! compact observed status per eligible pair, the prepared exclusion ledger,
//! and the recorded candidate policy. [`reconcile_coverage_ledger`] recomputes
//! the required invariants from those inputs without trusting the ledger
//! counts, including pair-status precedence, exclusion reason mapping, budget
//! accounting, approximation disclosure, and recall measurement.

use std::collections::{BTreeMap, BTreeSet};

use sha2::Sha256;

use crate::detection::DetectionError;
use crate::input::{
    CandidatePolicy, CandidateSignal, DetectionScope, ExclusionOwner, ExclusionReason,
};
use crate::pairs;
use crate::prepare::{PreparedRun, SnapshotSubmission};
use crate::{ComparisonMode, Id, NamedParameter, Sha256 as Sha256Hex};

/// Frozen v1 candidate blocking policy version.
const CANDIDATE_NOMINATION_POLICY_VERSION: &str = "candidate-nomination-v1";

/// Pair coverage status. Wire labels: `evaluated`, `partial`, `not_evaluated`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairStatus {
    Evaluated,
    Partial,
    NotEvaluated,
}

impl PairStatus {
    /// Stable wire label for this status.
    pub fn as_str(self) -> &'static str {
        match self {
            PairStatus::Evaluated => "evaluated",
            PairStatus::Partial => "partial",
            PairStatus::NotEvaluated => "not_evaluated",
        }
    }
}

/// Exact reasons a pair was not evaluated. Wire labels: `blocking`, `budget`,
/// `invalid_content`, `excluded_scope`, `unsupported_media`, `other`.
///
/// Declaration order is the frozen closed reason order used by reason-code
/// lists and per-reason coverage counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CoverageReason {
    Blocking,
    Budget,
    InvalidContent,
    ExcludedScope,
    UnsupportedMedia,
    Other,
}

impl CoverageReason {
    /// Closed reason set in canonical order.
    pub const ALL: [CoverageReason; 6] = [
        CoverageReason::Blocking,
        CoverageReason::Budget,
        CoverageReason::InvalidContent,
        CoverageReason::ExcludedScope,
        CoverageReason::UnsupportedMedia,
        CoverageReason::Other,
    ];

    /// Stable wire label for this reason.
    pub fn as_str(self) -> &'static str {
        match self {
            CoverageReason::Blocking => "blocking",
            CoverageReason::Budget => "budget",
            CoverageReason::InvalidContent => "invalid_content",
            CoverageReason::ExcludedScope => "excluded_scope",
            CoverageReason::UnsupportedMedia => "unsupported_media",
            CoverageReason::Other => "other",
        }
    }

    /// Canonical closed-set position. Declaration order is wire order.
    pub fn rank(self) -> usize {
        match self {
            CoverageReason::Blocking => 0,
            CoverageReason::Budget => 1,
            CoverageReason::InvalidContent => 2,
            CoverageReason::ExcludedScope => 3,
            CoverageReason::UnsupportedMedia => 4,
            CoverageReason::Other => 5,
        }
    }

    /// Frozen v1 mapping from an exclusion reason to its coverage reason.
    pub fn from_exclusion_reason(reason: ExclusionReason) -> Self {
        match reason {
            ExclusionReason::Unreadable
            | ExclusionReason::UnsafePath
            | ExclusionReason::Undecodable
            | ExclusionReason::HashMismatch
            | ExclusionReason::DuplicateSubmissionId
            | ExclusionReason::DuplicateFileId => CoverageReason::InvalidContent,
            ExclusionReason::UnsupportedMedia => CoverageReason::UnsupportedMedia,
            ExclusionReason::MissingScope | ExclusionReason::UnauthorizedCrossCohort => {
                CoverageReason::ExcludedScope
            }
            ExclusionReason::Oversized | ExclusionReason::Other => CoverageReason::Other,
        }
    }
}

/// Count of missing pairs for one reason code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonCount {
    pub reason: CoverageReason,
    pub count: u64,
}

/// Compact observed coverage result for one eligible unordered pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairCoverageObservation {
    pub pair_id: Id,
    pub status: PairStatus,
    /// Canonical reason codes: empty for `evaluated`, unique mapped exclusion
    /// reasons in closed order for `partial`, and the single precedence reason
    /// for `not_evaluated`.
    pub reason_codes: Vec<CoverageReason>,
}

impl PairCoverageObservation {
    /// Construct an observation with explicit observed reason codes.
    pub fn new(pair_id: Id, status: PairStatus, reason_codes: Vec<CoverageReason>) -> Self {
        Self {
            pair_id,
            status,
            reason_codes,
        }
    }

    /// Observed pair evaluated with no excluded files on either side.
    pub fn evaluated(pair_id: Id) -> Self {
        Self {
            pair_id,
            status: PairStatus::Evaluated,
            reason_codes: Vec::new(),
        }
    }

    /// Observed pair evaluated with partial file coverage.
    pub fn partial(pair_id: Id, reason_codes: Vec<CoverageReason>) -> Self {
        Self {
            pair_id,
            status: PairStatus::Partial,
            reason_codes,
        }
    }

    /// Observed pair that was not evaluated, with its single governing reason.
    pub fn not_evaluated(pair_id: Id, reason: CoverageReason) -> Self {
        Self {
            pair_id,
            status: PairStatus::NotEvaluated,
            reason_codes: vec![reason],
        }
    }
}

/// Authorized exhaustive reference used to validate candidate recall.
///
/// The reference matches a prepared run only when the verified snapshot digest
/// and resolved scope are equal, the reference label is non-empty, and
/// `reference_pair_ids` is non-empty with every entry distinct and eligible for
/// the prepared run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExhaustiveRecallReference {
    pub input_snapshot_sha256: Sha256Hex,
    pub scope: DetectionScope,
    /// Exhaustive reference pair identifiers. These may be all eligible pairs
    /// or the subset of reference-positive pairs supplied by an authorized
    /// evaluation artifact.
    pub reference_pair_ids: Vec<Id>,
    /// Non-empty reference label recorded on a validated recall estimate.
    pub reference: String,
}

impl ExhaustiveRecallReference {
    /// Build a reference bound to a prepared run's verified digest and scope.
    pub fn for_prepared(
        prepared: &PreparedRun,
        reference_pair_ids: Vec<Id>,
        reference: impl Into<String>,
    ) -> Self {
        Self {
            input_snapshot_sha256: prepared.versions().input_snapshot_sha256.clone(),
            scope: prepared.scope().clone(),
            reference_pair_ids,
            reference: reference.into(),
        }
    }
}

/// Explicit accounting of eligible, candidate, evaluated, and missing pairs.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageLedger {
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    pub eligible_pairs: u64,
    /// Pre-budget candidate union: evaluated/partial pairs plus budget-dropped
    /// candidate pairs in candidate mode; equals `eligible_pairs` in exhaustive
    /// mode. Recall is measured against evaluated/partial pairs only.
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

impl CoverageLedger {
    /// Construct a coverage ledger from prepared eligible pairs, compact
    /// observations, exclusions, candidate policy, and optional recall reference.
    pub fn build(
        prepared: &PreparedRun,
        candidate_policy: Option<&CandidatePolicy>,
        observations: &[PairCoverageObservation],
        recall_reference: Option<&ExhaustiveRecallReference>,
    ) -> Result<Self, DetectionError> {
        build_coverage_ledger(prepared, candidate_policy, observations, recall_reference)
    }

    /// Independently reconcile this ledger against prepared eligible pairs,
    /// compact observations, exclusions, candidate policy, and recall reference.
    pub fn reconcile(
        &self,
        prepared: &PreparedRun,
        candidate_policy: Option<&CandidatePolicy>,
        observations: &[PairCoverageObservation],
        recall_reference: Option<&ExhaustiveRecallReference>,
    ) -> Result<(), DetectionError> {
        reconcile_coverage_ledger(
            self,
            prepared,
            candidate_policy,
            observations,
            recall_reference,
        )
    }

    /// Count of not-evaluated pairs for one closed-set reason; absent reasons
    /// count as zero.
    pub fn reason_count(&self, reason: CoverageReason) -> u64 {
        self.not_evaluated_by_reason
            .iter()
            .filter(|entry| entry.reason == reason)
            .map(|entry| entry.count)
            .sum()
    }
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

/// Iterator over every eligible unordered pair identifier in canonical order.
///
/// Works for both exhaustive and candidate prepared runs and mirrors the
/// frozen unordered-pair identity derivation without materializing the pair set.
pub struct EligiblePairIds<'a> {
    scope_hasher: Sha256,
    submissions: &'a [SnapshotSubmission],
    left: usize,
    right: usize,
}

impl Iterator for EligiblePairIds<'_> {
    type Item = Id;

    fn next(&mut self) -> Option<Id> {
        let submission_count = self.submissions.len();
        if submission_count < 2 || self.left + 1 >= submission_count {
            return None;
        }

        let pair_id = pairs::pair_id(
            &self.scope_hasher,
            self.submissions[self.left].submission_id(),
            self.submissions[self.right].submission_id(),
        );

        self.right += 1;
        if self.right == submission_count {
            self.left += 1;
            self.right = self.left + 1;
        }

        Some(pair_id)
    }
}

/// Enumerate every eligible unordered pair identifier of a prepared run
/// lazily in ascending submission order. Valid in both comparison modes.
pub fn eligible_pair_ids(prepared: &PreparedRun) -> EligiblePairIds<'_> {
    EligiblePairIds {
        scope_hasher: pairs::scope_hash_state(prepared.scope()),
        submissions: prepared.submissions(),
        left: 0,
        right: 1,
    }
}

/// Construct a coverage ledger from prepared eligible pairs and compact
/// observed pair statuses.
///
/// In exhaustive mode `candidate_policy` must be absent and every
/// content-bearing eligible pair must be observed as evaluated or partial; in
/// candidate mode the candidate policy is required, the candidate pair count
/// is the pre-budget union derived from evaluated/partial and budget-dropped
/// observations, and coverage is always incomplete. Recall is measured only
/// against evaluated/partial (post-budget) candidate pairs. Exhaustive mode
/// reports the complete enumeration recall of 1.0 unless a supplied reference
/// mismatches or is empty; candidate mode recall is `Validated` only when a
/// matching, non-empty exhaustive reference is supplied and is otherwise
/// `Unknown`.
pub fn build_coverage_ledger(
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
    observations: &[PairCoverageObservation],
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<CoverageLedger, DetectionError> {
    validate_mode_policy(prepared, candidate_policy)?;
    let summary =
        summarize_observations(prepared, candidate_policy, observations, recall_reference)?;
    let approximation = expected_approximation(candidate_policy);
    let mode = *prepared.mode();
    let complete = mode == ComparisonMode::Exhaustive
        && summary.not_evaluated_pairs == 0
        && summary.partial_pairs == 0
        && approximation.is_none();
    let not_evaluated_by_reason = CoverageReason::ALL
        .iter()
        .filter_map(|&reason| {
            let count = summary.reason_count(reason);
            (count > 0).then_some(ReasonCount { reason, count })
        })
        .collect();

    Ok(CoverageLedger {
        scope: prepared.scope().clone(),
        mode,
        eligible_pairs: summary.eligible_pairs,
        candidate_pairs: summary.candidate_pairs,
        evaluated_pairs: summary.evaluated_pairs,
        partial_pairs: summary.partial_pairs,
        not_evaluated_pairs: summary.not_evaluated_pairs,
        not_evaluated_by_reason,
        complete,
        inclusion_rules: expected_inclusion_rules(mode, candidate_policy),
        enumeration_rule: expected_enumeration_rule(mode, candidate_policy),
        recall: summary.recall,
        approximation,
    })
}

/// Independently reconcile an emitted coverage ledger against the prepared
/// eligible pairs, compact observed statuses, exclusions, candidate policy,
/// and optional recall reference.
///
/// Checks all required invariants: scope/mode identity, eligible pair count,
/// `eligible == evaluated + not_evaluated`, `partial <= evaluated`, closed-set
/// per-reason counts summing to `not_evaluated`, candidate count bounds and
/// exhaustive equality, budget ceiling consistency, mandatory exact-content
/// pair evaluation, status/reason precedence against exclusions, completeness,
/// approximation disclosure, inclusion/enumeration rules, and recall.
pub fn reconcile_coverage_ledger(
    ledger: &CoverageLedger,
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
    observations: &[PairCoverageObservation],
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<(), DetectionError> {
    validate_mode_policy(prepared, candidate_policy)?;
    validate_ledger_invariants(ledger, prepared, candidate_policy)?;

    let summary =
        summarize_observations(prepared, candidate_policy, observations, recall_reference)?;

    if ledger.eligible_pairs != summary.eligible_pairs
        || ledger.candidate_pairs != summary.candidate_pairs
        || ledger.evaluated_pairs != summary.evaluated_pairs
        || ledger.partial_pairs != summary.partial_pairs
        || ledger.not_evaluated_pairs != summary.not_evaluated_pairs
    {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "coverage ledger counts do not reconcile with prepared pairs and observations",
        ));
    }

    for reason in CoverageReason::ALL {
        if ledger.reason_count(reason) != summary.reason_count(reason) {
            return Err(coverage_error(
                "coverage_reason_count_mismatch",
                "coverage ledger per-reason counts do not reconcile with observations",
            ));
        }
    }

    if !recall_reconciles(&summary.recall, &ledger.recall) {
        return Err(coverage_error(
            "coverage_recall_mismatch",
            "coverage ledger recall does not reconcile with the supplied reference",
        ));
    }

    Ok(())
}

/// Measure candidate recall from an explicit post-budget candidate pair-id set
/// against an optional exhaustive reference.
///
/// Returns a `Validated` exact finite-population estimate (bounds equal the
/// estimate and confidence level 1.0) only when the reference matches the
/// prepared run's verified snapshot digest and scope, the reference pair list
/// is non-empty, every reference pair is an eligible pair, and every candidate
/// pair is eligible. Otherwise returns `Unknown` with the mode's method
/// version and blind spots.
pub fn measure_candidate_recall(
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
    candidate_pair_ids: &BTreeSet<Id>,
    reference: Option<&ExhaustiveRecallReference>,
) -> Result<CandidateRecall, DetectionError> {
    validate_mode_policy(prepared, candidate_policy)?;

    let mode = *prepared.mode();
    let Some(reference) = reference else {
        if mode == ComparisonMode::Candidate {
            return Ok(default_recall(mode, candidate_policy));
        }
        let scope_hasher = pairs::scope_hash_state(prepared.scope());
        let submissions = prepared.submissions();
        let submission_count = submissions.len();
        let mut remaining_candidates: BTreeSet<&str> =
            candidate_pair_ids.iter().map(String::as_str).collect();
        let mut eligible_pairs = 0u64;
        let mut matched_candidates = 0u64;
        let mut left = 0usize;
        let mut right = 1usize;
        while submission_count >= 2 && left + 1 < submission_count {
            let pair_id = pairs::pair_id(
                &scope_hasher,
                submissions[left].submission_id(),
                submissions[right].submission_id(),
            );
            eligible_pairs += 1;
            if remaining_candidates.remove(pair_id.as_str()) {
                matched_candidates += 1;
            }

            right += 1;
            if right == submission_count {
                left += 1;
                right = left + 1;
            }
        }
        if !remaining_candidates.is_empty() {
            return Ok(mismatched_reference_recall(mode, candidate_policy));
        }

        let estimate = if eligible_pairs == 0 {
            1.0
        } else {
            matched_candidates as f64 / eligible_pairs as f64
        };
        return Ok(CandidateRecall::Validated {
            estimate,
            lower: estimate,
            upper: estimate,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        });
    };
    let Some(mut reference_state) = start_reference_state(prepared, reference) else {
        return Ok(mismatched_reference_recall(mode, candidate_policy));
    };

    let mut remaining_candidates: BTreeSet<&str> =
        candidate_pair_ids.iter().map(String::as_str).collect();
    let scope_hasher = pairs::scope_hash_state(prepared.scope());
    let submissions = prepared.submissions();
    let submission_count = submissions.len();
    let mut left = 0usize;
    let mut right = 1usize;
    while submission_count >= 2 && left + 1 < submission_count {
        let pair_id = pairs::pair_id(
            &scope_hasher,
            submissions[left].submission_id(),
            submissions[right].submission_id(),
        );
        let is_reference = reference_state.remaining.remove(pair_id.as_str());
        let is_candidate = remaining_candidates.remove(pair_id.as_str());
        if is_reference && is_candidate {
            reference_state.intersection += 1;
        }

        right += 1;
        if right == submission_count {
            left += 1;
            right = left + 1;
        }
    }

    if !remaining_candidates.is_empty() || !reference_state.remaining.is_empty() {
        return Ok(mismatched_reference_recall(
            *prepared.mode(),
            candidate_policy,
        ));
    }

    Ok(validated_from_reference(reference_state))
}

struct ObservationSummary {
    eligible_pairs: u64,
    candidate_pairs: u64,
    evaluated_pairs: u64,
    partial_pairs: u64,
    not_evaluated_pairs: u64,
    reason_counts: [u64; 6],
    recall: CandidateRecall,
}

impl ObservationSummary {
    fn reason_count(&self, reason: CoverageReason) -> u64 {
        self.reason_counts[reason.rank()]
    }
}

struct SubmissionCoverage<'a> {
    submission_id: &'a str,
    has_admitted_file: bool,
    exclusion_reasons: BTreeSet<CoverageReason>,
    content_hashes: Vec<&'a str>,
}

struct ReferenceState<'a> {
    reference: &'a ExhaustiveRecallReference,
    remaining: BTreeSet<&'a str>,
    intersection: u64,
}

fn summarize_observations(
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
    observations: &[PairCoverageObservation],
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<ObservationSummary, DetectionError> {
    let coverage = submission_coverage(prepared);

    let mut observations_by_pair: BTreeMap<&str, &PairCoverageObservation> = BTreeMap::new();
    for observation in observations {
        if observations_by_pair
            .insert(observation.pair_id.as_str(), observation)
            .is_some()
        {
            return Err(coverage_error(
                "duplicate_coverage_observation",
                "coverage observations must contain exactly one status per eligible pair",
            ));
        }
    }

    let mode = *prepared.mode();
    let reference_supplied = recall_reference.is_some();
    let mut reference_state =
        recall_reference.and_then(|reference| start_reference_state(prepared, reference));
    let scope_hasher = pairs::scope_hash_state(prepared.scope());
    let mut counts = [0u64; 6];
    let mut eligible_pairs = 0u64;
    let mut candidate_pairs = 0u64;
    let mut evaluated_pairs = 0u64;
    let mut partial_pairs = 0u64;
    let mut not_evaluated_pairs = 0u64;
    let mut budget_dropped_pairs = 0u64;

    let submission_count = coverage.len();
    let mut left = 0usize;
    let mut right = 1usize;
    while submission_count >= 2 && left + 1 < submission_count {
        let left_submission = &coverage[left];
        let right_submission = &coverage[right];
        let pair_id = pairs::pair_id(
            &scope_hasher,
            left_submission.submission_id,
            right_submission.submission_id,
        );
        let Some(observation) = observations_by_pair.remove(pair_id.as_str()) else {
            return Err(coverage_error(
                "missing_coverage_observation",
                "every eligible pair requires a compact coverage observation",
            ));
        };

        let mandatory_exact = mode == ComparisonMode::Candidate
            && shares_content_hash(
                &left_submission.content_hashes,
                &right_submission.content_hashes,
            );
        validate_pair_observation(
            mode,
            candidate_policy,
            left_submission,
            right_submission,
            observation,
            mandatory_exact,
        )?;

        eligible_pairs += 1;
        let is_evaluated = observation.status != PairStatus::NotEvaluated;
        let in_candidate_union = match mode {
            ComparisonMode::Exhaustive => true,
            ComparisonMode::Candidate => {
                is_evaluated || observation.reason_codes[0] == CoverageReason::Budget
            }
        };
        if in_candidate_union {
            candidate_pairs += 1;
        }

        match observation.status {
            PairStatus::Evaluated => evaluated_pairs += 1,
            PairStatus::Partial => {
                evaluated_pairs += 1;
                partial_pairs += 1;
            }
            PairStatus::NotEvaluated => {
                let reason = observation.reason_codes[0];
                not_evaluated_pairs += 1;
                counts[reason.rank()] += 1;
                if reason == CoverageReason::Budget {
                    budget_dropped_pairs += 1;
                }
            }
        }

        if let Some(state) = reference_state.as_mut() {
            let is_reference = state.remaining.remove(pair_id.as_str());
            let is_post_budget_hit = match mode {
                ComparisonMode::Exhaustive => in_candidate_union,
                ComparisonMode::Candidate => is_evaluated,
            };
            if is_reference && is_post_budget_hit {
                state.intersection += 1;
            }
        }

        right += 1;
        if right == submission_count {
            left += 1;
            right = left + 1;
        }
    }

    if !observations_by_pair.is_empty() {
        return Err(coverage_error(
            "unknown_coverage_observation",
            "coverage observations may only reference eligible prepared pairs",
        ));
    }
    if eligible_pairs != eligible_pair_count(prepared) {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "eligible pair count does not match the prepared scope",
        ));
    }

    validate_budget_accounting(
        mode,
        candidate_policy,
        budget_dropped_pairs,
        candidate_pairs,
        evaluated_pairs,
    )?;

    let recall = match reference_state {
        Some(state) if state.remaining.is_empty() => validated_from_reference(state),
        _ if reference_supplied => mismatched_reference_recall(mode, candidate_policy),
        _ => default_recall(mode, candidate_policy),
    };

    Ok(ObservationSummary {
        eligible_pairs,
        candidate_pairs,
        evaluated_pairs,
        partial_pairs,
        not_evaluated_pairs,
        reason_counts: counts,
        recall,
    })
}

fn validate_pair_observation(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
    left: &SubmissionCoverage<'_>,
    right: &SubmissionCoverage<'_>,
    observation: &PairCoverageObservation,
    mandatory_exact: bool,
) -> Result<(), DetectionError> {
    let mut union = BTreeSet::new();
    union.extend(left.exclusion_reasons.iter().copied());
    union.extend(right.exclusion_reasons.iter().copied());
    let union: Vec<CoverageReason> = union.into_iter().collect();

    if !left.has_admitted_file || !right.has_admitted_file {
        let expected_reason = highest_priority_reason(&union);
        if observation.status != PairStatus::NotEvaluated
            || observation.reason_codes.len() != 1
            || observation.reason_codes[0] != expected_reason
        {
            return Err(coverage_error(
                "invalid_pair_status",
                "a pair without an admitted file on a side must be not_evaluated with the highest-priority exclusion reason",
            ));
        }
        return Ok(());
    }

    if mode == ComparisonMode::Candidate
        && mandatory_exact
        && !matches!(
            observation.status,
            PairStatus::Evaluated | PairStatus::Partial
        )
    {
        return Err(coverage_error(
            "mandatory_pair_not_evaluated",
            "mandatory exact-content candidate pairs must be evaluated",
        ));
    }

    match observation.status {
        PairStatus::Evaluated => {
            if !observation.reason_codes.is_empty() || !union.is_empty() {
                return Err(coverage_error(
                    "invalid_pair_status",
                    "an evaluated pair must have no reason codes and no exclusions on either submission",
                ));
            }
        }
        PairStatus::Partial => {
            if union.is_empty() {
                return Err(coverage_error(
                    "partial_without_exclusion",
                    "a partial pair requires at least one excluded file on either submission",
                ));
            }
            if observation.reason_codes != union {
                return Err(coverage_error(
                    "partial_reason_mismatch",
                    "partial pair reason codes must equal the canonical unique mapped exclusion reasons",
                ));
            }
        }
        PairStatus::NotEvaluated => {
            if observation.reason_codes.len() != 1 {
                return Err(coverage_error(
                    "invalid_pair_reason",
                    "a not_evaluated pair requires exactly one reason code",
                ));
            }
            if mode == ComparisonMode::Exhaustive {
                return Err(coverage_error(
                    "invalid_pair_status",
                    "exhaustive mode must evaluate every pair with admitted content on both sides",
                ));
            }
            let reason = observation.reason_codes[0];
            if reason != CoverageReason::Blocking && reason != CoverageReason::Budget {
                return Err(coverage_error(
                    "invalid_pair_reason",
                    "a content-bearing not_evaluated pair requires blocking or budget reason",
                ));
            }
            if reason == CoverageReason::Budget
                && candidate_policy
                    .and_then(|policy| policy.budget_pair_ceiling)
                    .is_none()
            {
                return Err(coverage_error(
                    "budget_reason_without_ceiling",
                    "a budget coverage reason requires a declared candidate pair ceiling",
                ));
            }
        }
    }

    Ok(())
}

fn validate_budget_accounting(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
    budget_dropped_pairs: u64,
    candidate_pairs: u64,
    evaluated_pairs: u64,
) -> Result<(), DetectionError> {
    if mode == ComparisonMode::Exhaustive {
        return Ok(());
    }

    let Some(policy) = candidate_policy else {
        return Err(coverage_error(
            "incoherent_candidate_mode",
            "candidate mode requires a candidate policy",
        ));
    };

    match policy.budget_pair_ceiling {
        Some(ceiling) => {
            if budget_dropped_pairs == 0 {
                if candidate_pairs > ceiling {
                    return Err(coverage_error(
                        "budget_ceiling_inconsistent",
                        "candidate union exceeds the ceiling but no nominated pair was dropped as budget",
                    ));
                }
            } else if candidate_pairs <= ceiling || evaluated_pairs > ceiling {
                return Err(coverage_error(
                    "budget_ceiling_inconsistent",
                    "budget-dropped pairs require a candidate union above the ceiling and evaluated pairs within it",
                ));
            }
        }
        None => {
            if budget_dropped_pairs > 0 {
                return Err(coverage_error(
                    "budget_reason_without_ceiling",
                    "a budget coverage reason requires a declared candidate pair ceiling",
                ));
            }
        }
    }

    Ok(())
}

fn validate_ledger_invariants(
    ledger: &CoverageLedger,
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
) -> Result<(), DetectionError> {
    if ledger.scope != *prepared.scope() || ledger.mode != *prepared.mode() {
        return Err(coverage_error(
            "coverage_scope_mismatch",
            "coverage ledger scope or mode does not match the prepared run",
        ));
    }

    if ledger.eligible_pairs != eligible_pair_count(prepared) {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "eligible pair count does not match the prepared scope",
        ));
    }
    if ledger.evaluated_pairs > ledger.eligible_pairs
        || ledger.partial_pairs > ledger.evaluated_pairs
        || ledger.not_evaluated_pairs != ledger.eligible_pairs - ledger.evaluated_pairs
    {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "coverage ledger evaluated, partial, and not-evaluated counts do not reconcile",
        ));
    }
    if ledger.candidate_pairs > ledger.eligible_pairs {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "candidate pair count cannot exceed eligible pairs",
        ));
    }
    if ledger.mode == ComparisonMode::Exhaustive && ledger.candidate_pairs != ledger.eligible_pairs
    {
        return Err(coverage_error(
            "coverage_count_mismatch",
            "exhaustive mode requires candidate_pairs to equal eligible_pairs",
        ));
    }

    let mut seen = BTreeSet::new();
    let mut previous_rank: Option<usize> = None;
    let mut total_reasons = 0u64;
    for entry in &ledger.not_evaluated_by_reason {
        if !seen.insert(entry.reason) {
            return Err(coverage_error(
                "coverage_reason_count_mismatch",
                "coverage ledger reason counts must list each reason at most once",
            ));
        }
        let rank = entry.reason.rank();
        if previous_rank.is_some_and(|previous| rank <= previous) {
            return Err(coverage_error(
                "coverage_reason_count_mismatch",
                "coverage ledger reason counts must be in canonical closed order",
            ));
        }
        previous_rank = Some(rank);
        total_reasons = total_reasons.checked_add(entry.count).ok_or_else(|| {
            coverage_error(
                "coverage_reason_count_mismatch",
                "coverage ledger reason counts overflow",
            )
        })?;
    }
    if total_reasons != ledger.not_evaluated_pairs {
        return Err(coverage_error(
            "coverage_reason_count_mismatch",
            "coverage ledger per-reason counts must sum to not_evaluated_pairs",
        ));
    }

    let expected_approximation = expected_approximation(candidate_policy);
    if ledger.approximation != expected_approximation {
        return Err(coverage_error(
            "coverage_approximation_mismatch",
            "coverage ledger approximation metadata does not match the candidate policy",
        ));
    }

    let expected_complete = ledger.mode == ComparisonMode::Exhaustive
        && ledger.not_evaluated_pairs == 0
        && ledger.partial_pairs == 0
        && expected_approximation.is_none();
    if ledger.complete != expected_complete {
        return Err(coverage_error(
            "coverage_complete_mismatch",
            "coverage completeness does not match the required invariants",
        ));
    }

    if ledger.inclusion_rules != expected_inclusion_rules(ledger.mode, candidate_policy)
        || ledger.enumeration_rule != expected_enumeration_rule(ledger.mode, candidate_policy)
    {
        return Err(coverage_error(
            "coverage_rule_mismatch",
            "coverage ledger inclusion and enumeration rules must match the prepared mode and candidate policy",
        ));
    }

    validate_recall_shape(&ledger.recall, ledger.mode)?;

    Ok(())
}

fn validate_recall_shape(
    recall: &CandidateRecall,
    mode: ComparisonMode,
) -> Result<(), DetectionError> {
    match recall {
        CandidateRecall::Validated {
            estimate,
            lower,
            upper,
            confidence_level,
            reference,
        } => {
            let values_finite = estimate.is_finite()
                && lower.is_finite()
                && upper.is_finite()
                && confidence_level.is_finite();
            let bounds_valid = values_finite
                && *lower >= 0.0
                && *upper <= 1.0
                && *lower <= *estimate
                && *estimate <= *upper
                && *confidence_level > 0.0
                && *confidence_level <= 1.0
                && !reference.trim().is_empty();
            if !bounds_valid {
                return Err(coverage_error(
                    "coverage_recall_mismatch",
                    "validated recall requires finite estimate and bounds covering it, a confidence level in (0, 1], and a non-empty reference",
                ));
            }
        }
        CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            if method_version.trim().is_empty()
                || blind_spots.iter().any(|spot| spot.trim().is_empty())
                || (mode == ComparisonMode::Candidate && blind_spots.is_empty())
            {
                return Err(coverage_error(
                    "coverage_recall_mismatch",
                    "unknown recall requires a non-empty method version and explicit blind spots for candidate mode",
                ));
            }
        }
    }
    Ok(())
}

fn recall_reconciles(expected: &CandidateRecall, actual: &CandidateRecall) -> bool {
    match (expected, actual) {
        (
            CandidateRecall::Validated {
                estimate: expected_estimate,
                lower: expected_lower,
                upper: expected_upper,
                confidence_level: expected_confidence,
                reference: expected_reference,
            },
            CandidateRecall::Validated {
                estimate,
                lower,
                upper,
                confidence_level,
                reference,
            },
        ) => {
            estimate == expected_estimate
                && lower == expected_lower
                && upper == expected_upper
                && confidence_level == expected_confidence
                && reference == expected_reference
        }
        (
            CandidateRecall::Unknown {
                method_version: expected_method_version,
                blind_spots: expected_blind_spots,
            },
            CandidateRecall::Unknown {
                method_version,
                blind_spots,
            },
        ) => method_version == expected_method_version && blind_spots == expected_blind_spots,
        _ => false,
    }
}

fn submission_coverage(prepared: &PreparedRun) -> Vec<SubmissionCoverage<'_>> {
    let mut by_id: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, submission) in prepared.submissions().iter().enumerate() {
        by_id.insert(submission.submission_id(), index);
    }

    let mut exclusion_reasons: Vec<BTreeSet<CoverageReason>> =
        vec![BTreeSet::new(); prepared.submissions().len()];
    for exclusion in prepared.exclusions() {
        if let ExclusionOwner::Submission(owner_id) = &exclusion.owner {
            if let Some(&index) = by_id.get(&**owner_id) {
                exclusion_reasons[index]
                    .insert(CoverageReason::from_exclusion_reason(exclusion.reason));
            }
        }
    }

    prepared
        .submissions()
        .iter()
        .enumerate()
        .map(|(index, submission)| {
            let mut content_hashes: Vec<&str> = submission
                .files()
                .iter()
                .map(|file| file.content_sha256())
                .collect();
            content_hashes.sort_unstable();
            content_hashes.dedup();
            SubmissionCoverage {
                submission_id: submission.submission_id(),
                has_admitted_file: !submission.files().is_empty(),
                exclusion_reasons: std::mem::take(&mut exclusion_reasons[index]),
                content_hashes,
            }
        })
        .collect()
}

fn highest_priority_reason(reasons: &[CoverageReason]) -> CoverageReason {
    for reason in [
        CoverageReason::InvalidContent,
        CoverageReason::UnsupportedMedia,
        CoverageReason::ExcludedScope,
        CoverageReason::Other,
    ] {
        if reasons.contains(&reason) {
            return reason;
        }
    }
    CoverageReason::Other
}

fn shares_content_hash(left: &[&str], right: &[&str]) -> bool {
    let mut left_index = 0usize;
    let mut right_index = 0usize;
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(right[right_index]) {
            std::cmp::Ordering::Less => left_index += 1,
            std::cmp::Ordering::Greater => right_index += 1,
            std::cmp::Ordering::Equal => return true,
        }
    }
    false
}

fn validate_mode_policy(
    prepared: &PreparedRun,
    candidate_policy: Option<&CandidatePolicy>,
) -> Result<(), DetectionError> {
    match (*prepared.mode(), candidate_policy) {
        (ComparisonMode::Exhaustive, None) => {
            if prepared.candidate_policy().is_some() {
                return Err(coverage_error(
                    "incoherent_candidate_mode",
                    "prepared exhaustive run must not retain a candidate policy",
                ));
            }
            Ok(())
        }
        (ComparisonMode::Exhaustive, Some(_)) => Err(coverage_error(
            "incoherent_candidate_mode",
            "candidate configuration must be absent in exhaustive mode",
        )),
        (ComparisonMode::Candidate, None) => Err(coverage_error(
            "incoherent_candidate_mode",
            "candidate mode requires a candidate policy",
        )),
        (ComparisonMode::Candidate, Some(policy)) => {
            match prepared.candidate_policy() {
                Some(recorded) if recorded == policy => {}
                Some(_) => {
                    return Err(coverage_error(
                        "candidate_policy_mismatch",
                        "candidate policy must match the prepared run's recorded policy",
                    ));
                }
                None => {
                    return Err(coverage_error(
                        "incoherent_candidate_mode",
                        "candidate mode requires a candidate policy",
                    ));
                }
            }
            if policy.signals.len() < 2 || has_duplicate_signals(&policy.signals) {
                return Err(coverage_error(
                    "incoherent_candidate_mode",
                    "candidate policy requires at least two distinct signals",
                ));
            }
            if policy.blocking_policy_version.is_empty() {
                return Err(coverage_error(
                    "missing_version",
                    "candidate blocking policy version must be non-empty",
                ));
            }
            if policy.blocking_policy_version != CANDIDATE_NOMINATION_POLICY_VERSION {
                return Err(coverage_error(
                    "incoherent_candidate_mode",
                    "candidate blocking policy version must be candidate-nomination-v1",
                ));
            }
            if let Some(index) = &policy.approximate_index {
                if index.version.is_empty() {
                    return Err(coverage_error(
                        "missing_version",
                        "approximate index version must be non-empty",
                    ));
                }
            }
            if prepared
                .versions()
                .candidate_index_version
                .as_deref()
                .is_none_or(|version| version.is_empty())
            {
                return Err(coverage_error(
                    "missing_version",
                    "candidate mode requires a candidate index version",
                ));
            }
            Ok(())
        }
    }
}

fn has_duplicate_signals(signals: &[CandidateSignal]) -> bool {
    signals
        .iter()
        .enumerate()
        .any(|(index, signal)| signals[..index].contains(signal))
}

fn expected_approximation(candidate_policy: Option<&CandidatePolicy>) -> Option<Approximation> {
    candidate_policy
        .and_then(|policy| policy.approximate_index.as_ref())
        .map(|index| Approximation {
            index_version: index.version.clone(),
            parameters: index.parameters.clone(),
        })
}

fn signal_label(signal: CandidateSignal) -> &'static str {
    match signal {
        CandidateSignal::ExactHash => "exact_hash",
        CandidateSignal::LexicalFingerprint => "lexical_fingerprint",
        CandidateSignal::EncoderRetrieval => "encoder_retrieval",
    }
}

fn candidate_signals_text(candidate_policy: Option<&CandidatePolicy>) -> String {
    let mut labels: Vec<&str> = candidate_policy
        .map(|policy| {
            policy
                .signals
                .iter()
                .map(|signal| signal_label(*signal))
                .collect()
        })
        .unwrap_or_default();
    labels.sort_unstable();
    labels.dedup();
    format!("[{}]", labels.join(", "))
}

fn candidate_budget_text(candidate_policy: Option<&CandidatePolicy>) -> String {
    match candidate_policy.and_then(|policy| policy.budget_pair_ceiling) {
        Some(ceiling) => ceiling.to_string(),
        None => "unbounded".to_owned(),
    }
}

fn candidate_blocking_policy_name(candidate_policy: Option<&CandidatePolicy>) -> &str {
    candidate_policy
        .map(|policy| policy.blocking_policy_version.as_str())
        .unwrap_or(CANDIDATE_NOMINATION_POLICY_VERSION)
}

fn expected_inclusion_rules(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
) -> String {
    match mode {
        ComparisonMode::Exhaustive => "exhaustive: all unordered pairs of distinct in-scope submissions, canonically oriented by ascending submission identifier".to_owned(),
        ComparisonMode::Candidate => format!(
            "candidate mode ({}): deterministic union of per-submission per-enabled-signal nominations {} plus all mandatory exact-content pairs, with whole tie groups admitted or dropped under budget_pair_ceiling {}",
            candidate_blocking_policy_name(candidate_policy),
            candidate_signals_text(candidate_policy),
            candidate_budget_text(candidate_policy),
        ),
    }
}

fn expected_enumeration_rule(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
) -> Option<String> {
    match mode {
        ComparisonMode::Exhaustive => None,
        ComparisonMode::Candidate => Some(format!(
            "enumerate all eligible unordered pairs and recompute the deterministic candidate union under {} for signals {} with budget_pair_ceiling {}: content-bearing pairs outside the union are not_evaluated:blocking; union pairs dropped whole by the ceiling are not_evaluated:budget",
            candidate_blocking_policy_name(candidate_policy),
            candidate_signals_text(candidate_policy),
            candidate_budget_text(candidate_policy),
        )),
    }
}

fn default_recall(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
) -> CandidateRecall {
    match mode {
        ComparisonMode::Exhaustive => CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        },
        ComparisonMode::Candidate => unknown_candidate_recall(candidate_policy),
    }
}

fn mismatched_reference_recall(
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
) -> CandidateRecall {
    match mode {
        ComparisonMode::Exhaustive => CandidateRecall::Unknown {
            method_version: "exhaustive-mode".to_owned(),
            blind_spots: Vec::new(),
        },
        ComparisonMode::Candidate => unknown_candidate_recall(candidate_policy),
    }
}

fn unknown_candidate_recall(candidate_policy: Option<&CandidatePolicy>) -> CandidateRecall {
    let mut blind_spots = vec![
        "non-nominated pairs".to_owned(),
        "budget-dropped pairs".to_owned(),
    ];
    if let Some(index) = candidate_policy.and_then(|policy| policy.approximate_index.as_ref()) {
        blind_spots.push(format!("approximate index: {}", index.version));
    }
    CandidateRecall::Unknown {
        method_version: candidate_blocking_policy_name(candidate_policy).to_owned(),
        blind_spots,
    }
}

fn start_reference_state<'a>(
    prepared: &PreparedRun,
    reference: &'a ExhaustiveRecallReference,
) -> Option<ReferenceState<'a>> {
    let verified_digest = prepared.verify_input_snapshot_sha256().ok()?;
    if reference.input_snapshot_sha256 != verified_digest
        || reference.scope != *prepared.scope()
        || reference.reference.trim().is_empty()
        || reference.reference_pair_ids.is_empty()
    {
        return None;
    }

    let mut remaining = BTreeSet::new();
    for pair_id in &reference.reference_pair_ids {
        if !remaining.insert(pair_id.as_str()) {
            return None;
        }
    }

    Some(ReferenceState {
        reference,
        remaining,
        intersection: 0,
    })
}

fn validated_from_reference(state: ReferenceState<'_>) -> CandidateRecall {
    let reference_total = state.reference.reference_pair_ids.len() as u64;
    let estimate = state.intersection as f64 / reference_total as f64;
    CandidateRecall::Validated {
        estimate,
        lower: estimate,
        upper: estimate,
        confidence_level: 1.0,
        reference: state.reference.reference.clone(),
    }
}

fn eligible_pair_count(prepared: &PreparedRun) -> u64 {
    let count = prepared.submissions().len() as u64;
    count.saturating_mul(count.saturating_sub(1)) / 2
}

fn coverage_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}
