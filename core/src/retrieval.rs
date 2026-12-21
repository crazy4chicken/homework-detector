//! Frozen v1 retrieval planning: exhaustive pair decisions and candidate
//! generation.
//!
//! [`PreparedRun::exhaustive_plan`] and [`PreparedRun::candidate_plan`] turn a
//! prepared run into a deterministic [`RetrievalPlan`] containing one
//! [`PlannedPair`] for every eligible unordered pair, in ascending canonical
//! `pair_id` order, plus a reconciled [`CoverageLedger`].
//!
//! Candidate generation follows the frozen v1 `candidate-nomination-v1`
//! policy:
//!
//! * All mandatory exact-content pairs (any admitted file with equal verified
//!   `content_sha256` on both sides) are included regardless of content size,
//!   including empty and tiny files with no 5-grams.
//! * The lexical fingerprint signal is the maximum chunk-pair distinct
//!   character 5-gram Jaccard above zero. It is computed from a chunk-gram
//!   inverted index over unique chunk gram profiles without constructing
//!   lexical evidence or runs.
//! * The encoder retrieval signal consumes actual precomputed pair cosine
//!   scores keyed by canonical `pair_id`; no encoder score is synthesized.
//! * For each enabled signal and each submission, pairs are ranked by signal
//!   score descending, then by the pair's sorted content fingerprints, then by
//!   the matched content signature. The top 20 nomination cutoff admits every
//!   pair tied with the twentieth pair on that complete priority key.
//! * The candidate union (`candidate_pairs`) is the union of nominated pairs
//!   and mandatory exact pairs before budget trimming. If a hard budget is
//!   present, mandatory pairs are always evaluated and remaining slots admit
//!   whole non-mandatory tie groups in priority order; allocation stops at the
//!   first group that does not fit, leaving that group and every lower-priority
//!   group `not_evaluated` with reason `budget`.
//!
//! Candidate recall is reported as `unknown` with the v1 method version and
//! explicit blind spots; no recall estimate is guessed.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use sha2::{Digest, Sha256 as Hasher};

use crate::chunks;
use crate::coverage::{
    CoverageLedger, CoverageReason, PairCoverageObservation, PairStatus, build_coverage_ledger,
};
use crate::input::{CandidatePolicy, CandidateSignal, DetectionScope, ExclusionOwner};
use crate::pairs;
use crate::views::NormalizedView;
use crate::{
    ComparisonMode, DetectionError, Id, PreparedRun, Sha256, SnapshotFile, SnapshotSubmission,
};

/// Frozen v1 candidate blocking/nomination policy version.
pub const CANDIDATE_NOMINATION_POLICY_VERSION: &str = "candidate-nomination-v1";
/// Frozen v1 top nominations per submission per enabled signal.
pub const NOMINATIONS_PER_SUBMISSION: usize = 20;

const SUBMISSION_FINGERPRINT_DOMAIN: &[u8] = b"homework-detector/submission-content-fingerprint/v1";
const CONTENT_SIGNATURE_DOMAIN: &[u8] = b"homework-detector/candidate-content-signature/v1";
const CHUNK_GRAM_PROFILE_DOMAIN: &[u8] = b"homework-detector/chunk-gram-profile/v1";
const GRAM_SCALARS: usize = 5;

const EXACT_BIT: u8 = 0b001;
const LEXICAL_BIT: u8 = 0b010;
const ENCODER_BIT: u8 = 0b100;

/// Highest-priority mapped reason precedence when a pair side has no admitted
/// file at all.
const NO_FILES_REASON_ORDER: [CoverageReason; 4] = [
    CoverageReason::InvalidContent,
    CoverageReason::UnsupportedMedia,
    CoverageReason::ExcludedScope,
    CoverageReason::Other,
];

/// Concrete retrieval plan for a prepared run.
#[derive(Clone, Debug, PartialEq)]
pub struct RetrievalPlan {
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    /// Every eligible unordered pair in ascending canonical `pair_id` order.
    pub pairs: Vec<PlannedPair>,
    /// Reconciled coverage ledger for the plan.
    pub coverage: CoverageLedger,
    /// Candidate signals enabled in the recorded policy; empty in exhaustive
    /// mode.
    pub enabled_signals: Vec<CandidateSignal>,
}

/// One eligible unordered pair with its retrieval decision and diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedPair {
    pub pair_id: Id,
    pub left_submission_id: Id,
    pub right_submission_id: Id,
    pub status: PairStatus,
    pub reason_codes: Vec<CoverageReason>,
    pub diagnostics: PairRetrievalDiagnostics,
}

/// Per-pair content-signal diagnostics. In exhaustive mode all fields are
/// neutral defaults; candidate mode populates them from the enabled signals
/// and the frozen v1 nomination/budget stages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PairRetrievalDiagnostics {
    /// True when any admitted file hash matches across the two submissions.
    pub mandatory_exact: bool,
    /// Maximum chunk-pair char 5-gram Jaccard above zero, when the lexical
    /// fingerprint signal is enabled and produces a positive score.
    pub lexical_fingerprint: Option<f64>,
    /// Precomputed maximum chunk-pair cosine above zero, when the encoder
    /// retrieval signal is enabled and a positive score was supplied.
    pub encoder_retrieval: Option<f64>,
    /// Enabled signals that nominated this pair in the top-20-per-submission
    /// stage, or `exact_hash` for mandatory exact pairs when that signal is
    /// enabled. Ordered `exact_hash`, `lexical_fingerprint`,
    /// `encoder_retrieval`.
    pub nominated_by: Vec<CandidateSignal>,
    /// True when the pair belongs to the candidate union before budget
    /// trimming (mandatory exact or nominated).
    pub in_candidate_union: bool,
    /// True when the pair was admitted by the candidate union/budget stage.
    /// Mandatory exact pairs are always admitted. In exhaustive mode this is
    /// false and carries no meaning.
    pub admitted_by_budget: bool,
    /// Priority key used for nomination and budget tie groups, when the pair
    /// has a positive lexical or encoder score.
    pub priority: Option<CandidatePriorityKey>,
}

/// Content-derived deterministic priority key for candidate nomination and
/// budget tie groups.
///
/// Higher `signal_score` sorts first; then `fingerprint_low`,
/// `fingerprint_high`, and `content_signature` sort ascending. Fingerprints are
/// the two submission content fingerprints sorted as a pair, independent of
/// submission identity or side order.
#[derive(Clone, Debug, PartialEq)]
pub struct CandidatePriorityKey {
    pub signal_score: f64,
    pub fingerprint_low: Sha256,
    pub fingerprint_high: Sha256,
    pub content_signature: Sha256,
}

impl PreparedRun {
    /// Build the exhaustive-mode plan over every eligible unordered pair.
    ///
    /// `candidate_pairs` equals `eligible_pairs`, `approximation` is always
    /// absent, and completeness is true only when every eligible pair is
    /// evaluated with no partial coverage. Pairs whose side has no admitted
    /// file are `not_evaluated` with the highest-priority mapped exclusion
    /// reason; pairs with an excluded file on either side are `partial` and
    /// carry the unique mapped exclusion reasons in closed order.
    pub fn exhaustive_plan(&self) -> Result<RetrievalPlan, DetectionError> {
        if *self.mode() != ComparisonMode::Exhaustive {
            return Err(static_error(
                "unsupported_mode",
                "exhaustive retrieval planning requires exhaustive mode",
            ));
        }

        let submissions = self.submissions();
        let index_by_id: HashMap<&str, usize> = submissions
            .iter()
            .enumerate()
            .map(|(index, submission)| (submission.submission_id(), index))
            .collect();
        let submission_reasons = submission_exclusion_reasons(self);

        let mut planned = Vec::new();
        for pair in self.exhaustive_pairs()? {
            let Some(&left_index) = index_by_id.get(pair.left.submission_id()) else {
                return Err(retrieval_invariant_error());
            };
            let Some(&right_index) = index_by_id.get(pair.right.submission_id()) else {
                return Err(retrieval_invariant_error());
            };
            let (status, reason_codes) = pair_evaluated_or_no_files_status(
                self,
                &submission_reasons,
                left_index,
                right_index,
            );
            planned.push(PlannedPair {
                pair_id: pair.pair_id,
                left_submission_id: pair.left.submission_id().to_owned(),
                right_submission_id: pair.right.submission_id().to_owned(),
                status,
                reason_codes,
                diagnostics: PairRetrievalDiagnostics::default(),
            });
        }
        planned.sort_by(|left, right| left.pair_id.cmp(&right.pair_id));
        let observations = coverage_observations(&planned);
        let coverage = build_coverage_ledger(self, None, &observations, None)?;

        Ok(RetrievalPlan {
            scope: self.scope().clone(),
            mode: *self.mode(),
            pairs: planned,
            coverage,
            enabled_signals: Vec::new(),
        })
    }

    /// Build the frozen v1 candidate-mode plan using the recorded policy and
    /// optional actual precomputed cosine scores keyed by canonical `pair_id`.
    ///
    /// The supplied policy must equal the policy recorded by the prepared run
    /// (see [`PreparedRun::candidate_policy`]); a mismatch fails with a static
    /// redacted error. When `encoder_retrieval` is enabled,
    /// `encoder_cosine_by_pair_id` must be present; each supplied score must be
    /// finite and within `[-1, 1]`. Supplied scores at or below zero do not
    /// nominate pairs. When the signal is not enabled, the argument is ignored.
    pub fn candidate_plan(
        &self,
        policy: &CandidatePolicy,
        encoder_cosine_by_pair_id: Option<&BTreeMap<Id, f64>>,
    ) -> Result<RetrievalPlan, DetectionError> {
        if *self.mode() != ComparisonMode::Candidate {
            return Err(static_error(
                "unsupported_mode",
                "candidate retrieval planning requires candidate mode",
            ));
        }
        match self.candidate_policy() {
            Some(recorded) if recorded == policy => {}
            Some(_) => {
                return Err(static_error(
                    "candidate_policy_mismatch",
                    "candidate policy must match the prepared run's recorded policy",
                ));
            }
            None => {
                return Err(static_error(
                    "incoherent_candidate_mode",
                    "candidate mode requires a candidate policy",
                ));
            }
        }
        if policy.approximate_index.is_some() {
            return Err(static_error(
                "unsupported_approximation",
                "approximate candidate indexes are not supported on the exact candidate path",
            ));
        }

        let submissions = self.submissions();
        let submission_count = submissions.len();
        let bases = candidate_pair_bases(self);
        let pair_count = bases.len();

        let mut slot_to_pair = vec![u32::MAX; submission_count * submission_count];
        for (pair_index, base) in bases.iter().enumerate() {
            slot_to_pair[base.left_index * submission_count + base.right_index] = pair_index as u32;
        }

        let fingerprints = submission_content_fingerprints(self);
        let submission_reasons = submission_exclusion_reasons(self);

        let mut mandatory_exact = vec![false; pair_count];
        self.visit_mandatory_exact_pairs(|left, right| {
            if let Some(&pair_index) = slot_to_pair.get(left * submission_count + right) {
                if pair_index != u32::MAX {
                    mandatory_exact[pair_index as usize] = true;
                }
            }
        });

        let lexical_enabled = policy
            .signals
            .contains(&CandidateSignal::LexicalFingerprint);
        let encoder_enabled = policy.signals.contains(&CandidateSignal::EncoderRetrieval);
        let exact_enabled = policy.signals.contains(&CandidateSignal::ExactHash);

        if let Some(ceiling) = policy.budget_pair_ceiling {
            let mandatory_count = mandatory_exact
                .iter()
                .filter(|mandatory| **mandatory)
                .count() as u64;
            if ceiling < mandatory_count {
                return Err(static_error(
                    "candidate_budget_below_mandatory",
                    "candidate pair budget cannot contain all mandatory exact-content pairs",
                ));
            }
        }

        let encoder_observations = compute_encoder_scores(
            self,
            &bases,
            &fingerprints,
            encoder_enabled,
            encoder_cosine_by_pair_id,
        )?;
        let lexical_observations = if lexical_enabled {
            compute_lexical_scores(self, &bases, &slot_to_pair, submission_count)
        } else {
            vec![None; pair_count]
        };

        let mut nomination_bits = vec![0u8; pair_count];
        if exact_enabled {
            for (pair_index, mandatory) in mandatory_exact.iter().enumerate() {
                if *mandatory {
                    nomination_bits[pair_index] |= EXACT_BIT;
                }
            }
        }
        if lexical_enabled {
            select_top_nominations(
                &lexical_observations,
                &bases,
                &fingerprints,
                submission_count,
                LEXICAL_BIT,
                &mut nomination_bits,
            );
        }
        if encoder_enabled {
            select_top_nominations(
                &encoder_observations,
                &bases,
                &fingerprints,
                submission_count,
                ENCODER_BIT,
                &mut nomination_bits,
            );
        }

        let in_candidate_union: Vec<bool> = (0..pair_count)
            .map(|pair_index| mandatory_exact[pair_index] || nomination_bits[pair_index] != 0)
            .collect();

        // Build one priority key per nominated pair from its best nominating
        // numeric signal.
        let mut pair_priorities: Vec<Option<CandidatePriorityKey>> = Vec::with_capacity(pair_count);
        for (pair_index, base) in bases.iter().enumerate() {
            let bits = nomination_bits[pair_index];
            let mut best: Option<CandidatePriorityKey> = None;
            if bits & LEXICAL_BIT != 0 {
                if let Some(observation) = &lexical_observations[pair_index] {
                    let key = priority_key(observation, base, &fingerprints);
                    best = pick_priority_key(best, key);
                }
            }
            if bits & ENCODER_BIT != 0 {
                if let Some(observation) = &encoder_observations[pair_index] {
                    let key = priority_key(observation, base, &fingerprints);
                    best = pick_priority_key(best, key);
                }
            }
            pair_priorities.push(best);
        }

        let admitted_by_budget = apply_candidate_budget(
            policy.budget_pair_ceiling,
            &mandatory_exact,
            &in_candidate_union,
            &pair_priorities,
        )?;

        let mut planned = Vec::with_capacity(pair_count);
        for (pair_index, base) in bases.iter().enumerate() {
            let left_index = base.left_index;
            let right_index = base.right_index;
            let left_has_files = !submissions[left_index].files().is_empty();
            let right_has_files = !submissions[right_index].files().is_empty();

            let (status, reason_codes) = if !left_has_files || !right_has_files {
                let reason = no_files_reason(&submission_reasons, left_index, right_index);
                (PairStatus::NotEvaluated, vec![reason])
            } else if !in_candidate_union[pair_index] {
                (PairStatus::NotEvaluated, vec![CoverageReason::Blocking])
            } else if !admitted_by_budget[pair_index] {
                (PairStatus::NotEvaluated, vec![CoverageReason::Budget])
            } else {
                pair_evaluated_or_no_files_status(
                    self,
                    &submission_reasons,
                    left_index,
                    right_index,
                )
            };

            let bits = nomination_bits[pair_index];
            let mut nominated_by = Vec::new();
            if bits & EXACT_BIT != 0 {
                nominated_by.push(CandidateSignal::ExactHash);
            }
            if bits & LEXICAL_BIT != 0 {
                nominated_by.push(CandidateSignal::LexicalFingerprint);
            }
            if bits & ENCODER_BIT != 0 {
                nominated_by.push(CandidateSignal::EncoderRetrieval);
            }

            planned.push(PlannedPair {
                pair_id: base.pair_id.clone(),
                left_submission_id: submissions[left_index].submission_id().to_owned(),
                right_submission_id: submissions[right_index].submission_id().to_owned(),
                status,
                reason_codes,
                diagnostics: PairRetrievalDiagnostics {
                    mandatory_exact: mandatory_exact[pair_index],
                    lexical_fingerprint: lexical_observations[pair_index]
                        .as_ref()
                        .map(|observation| observation.value),
                    encoder_retrieval: encoder_observations[pair_index]
                        .as_ref()
                        .map(|observation| observation.value),
                    nominated_by,
                    in_candidate_union: in_candidate_union[pair_index],
                    admitted_by_budget: admitted_by_budget[pair_index],
                    priority: pair_priorities[pair_index].take(),
                },
            });
        }
        planned.sort_by(|left, right| left.pair_id.cmp(&right.pair_id));
        let observations = coverage_observations(&planned);
        let coverage = build_coverage_ledger(self, Some(policy), &observations, None)?;

        Ok(RetrievalPlan {
            scope: self.scope().clone(),
            mode: *self.mode(),
            pairs: planned,
            coverage,
            enabled_signals: policy.signals.clone(),
        })
    }

    /// Dispatch to the exhaustive or candidate plan according to the prepared
    /// run mode. Exhaustive mode requires `policy` to be absent; candidate
    /// mode requires it.
    pub fn retrieval_plan(
        &self,
        policy: Option<&CandidatePolicy>,
        encoder_cosine_by_pair_id: Option<&BTreeMap<Id, f64>>,
    ) -> Result<RetrievalPlan, DetectionError> {
        match *self.mode() {
            ComparisonMode::Exhaustive => {
                if policy.is_some() {
                    return Err(static_error(
                        "incoherent_candidate_mode",
                        "candidate configuration must be absent in exhaustive mode",
                    ));
                }
                self.exhaustive_plan()
            }
            ComparisonMode::Candidate => {
                let Some(policy) = policy else {
                    return Err(static_error(
                        "incoherent_candidate_mode",
                        "candidate mode requires a candidate policy",
                    ));
                };
                self.candidate_plan(policy, encoder_cosine_by_pair_id)
            }
        }
    }
}

fn coverage_observations(planned: &[PlannedPair]) -> Vec<PairCoverageObservation> {
    planned
        .iter()
        .map(|pair| {
            PairCoverageObservation::new(
                pair.pair_id.clone(),
                pair.status,
                pair.reason_codes.clone(),
            )
        })
        .collect()
}

fn static_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn retrieval_invariant_error() -> DetectionError {
    static_error(
        "retrieval_invariant",
        "prepared retrieval state failed an internal consistency check",
    )
}

fn signal_label(signal: CandidateSignal) -> &'static str {
    match signal {
        CandidateSignal::ExactHash => "exact_hash",
        CandidateSignal::LexicalFingerprint => "lexical_fingerprint",
        CandidateSignal::EncoderRetrieval => "encoder_retrieval",
    }
}

fn submission_exclusion_reasons(run: &PreparedRun) -> Vec<[bool; 6]> {
    let submissions = run.submissions();
    let index_by_id: HashMap<&str, usize> = submissions
        .iter()
        .enumerate()
        .map(|(index, submission)| (submission.submission_id(), index))
        .collect();
    let mut reasons = vec![[false; 6]; submissions.len()];
    for exclusion in run.exclusions() {
        let ExclusionOwner::Submission(owner_id) = &exclusion.owner else {
            continue;
        };
        let Some(&index) = index_by_id.get(&**owner_id) else {
            continue;
        };
        let mapped = CoverageReason::from_exclusion_reason(exclusion.reason);
        reasons[index][mapped.rank()] = true;
    }
    reasons
}

fn no_files_reason(
    submission_reasons: &[[bool; 6]],
    left_index: usize,
    right_index: usize,
) -> CoverageReason {
    for reason in NO_FILES_REASON_ORDER {
        let rank = reason.rank();
        if submission_reasons[left_index][rank] || submission_reasons[right_index][rank] {
            return reason;
        }
    }
    CoverageReason::Other
}

fn pair_evaluated_or_no_files_status(
    run: &PreparedRun,
    submission_reasons: &[[bool; 6]],
    left_index: usize,
    right_index: usize,
) -> (PairStatus, Vec<CoverageReason>) {
    let submissions = run.submissions();
    if submissions[left_index].files().is_empty() || submissions[right_index].files().is_empty() {
        let reason = no_files_reason(submission_reasons, left_index, right_index);
        return (PairStatus::NotEvaluated, vec![reason]);
    }

    let mut reasons = Vec::new();
    for reason in CoverageReason::ALL {
        let rank = reason.rank();
        if submission_reasons[left_index][rank] || submission_reasons[right_index][rank] {
            reasons.push(reason);
        }
    }
    if reasons.is_empty() {
        (PairStatus::Evaluated, reasons)
    } else {
        (PairStatus::Partial, reasons)
    }
}

struct PairBase {
    pair_id: Id,
    left_index: usize,
    right_index: usize,
}

fn candidate_pair_bases(run: &PreparedRun) -> Vec<PairBase> {
    let submissions = run.submissions();
    let scope_hasher = pairs::scope_hash_state(run.scope());
    let count = submissions.len();
    let mut bases = Vec::with_capacity(count.saturating_mul(count.saturating_sub(1)) / 2);
    for left_index in 0..count {
        for right_index in (left_index + 1)..count {
            let left_id = submissions[left_index].submission_id();
            let right_id = submissions[right_index].submission_id();
            bases.push(PairBase {
                pair_id: pairs::pair_id(&scope_hasher, left_id, right_id),
                left_index,
                right_index,
            });
        }
    }
    bases
}

fn submission_content_fingerprints(run: &PreparedRun) -> Vec<Sha256> {
    run.submissions()
        .iter()
        .map(submission_content_fingerprint)
        .collect()
}

fn submission_content_fingerprint(submission: &SnapshotSubmission) -> Sha256 {
    let mut hashes: Vec<&str> = submission
        .files()
        .iter()
        .map(|file| file.content_sha256())
        .collect();
    hashes.sort_unstable();
    let mut state = Hasher::new();
    update_framed(&mut state, SUBMISSION_FINGERPRINT_DOMAIN);
    state.update((hashes.len() as u64).to_be_bytes());
    for hash in hashes {
        update_framed(&mut state, hash.as_bytes());
    }
    lowercase_hex(&state.finalize())
}

fn pair_fingerprints<'a>(base: &PairBase, fingerprints: &'a [Sha256]) -> (&'a str, &'a str) {
    let first = fingerprints[base.left_index].as_str();
    let second = fingerprints[base.right_index].as_str();
    if first <= second {
        (first, second)
    } else {
        (second, first)
    }
}

fn matched_pair_signature(signal: &str, first: &str, second: &str) -> Sha256 {
    let (low, high) = if first <= second {
        (first, second)
    } else {
        (second, first)
    };
    let mut state = Hasher::new();
    update_framed(&mut state, CONTENT_SIGNATURE_DOMAIN);
    update_framed(&mut state, signal.as_bytes());
    update_framed(&mut state, low.as_bytes());
    update_framed(&mut state, high.as_bytes());
    lowercase_hex(&state.finalize())
}

#[derive(Clone)]
struct SignalObservation {
    value: f64,
    signature: Sha256,
}

fn compare_priority(left: &CandidatePriorityKey, right: &CandidatePriorityKey) -> Ordering {
    right
        .signal_score
        .total_cmp(&left.signal_score)
        .then_with(|| left.fingerprint_low.cmp(&right.fingerprint_low))
        .then_with(|| left.fingerprint_high.cmp(&right.fingerprint_high))
        .then_with(|| left.content_signature.cmp(&right.content_signature))
}

fn priority_key(
    observation: &SignalObservation,
    base: &PairBase,
    fingerprints: &[Sha256],
) -> CandidatePriorityKey {
    let (low, high) = pair_fingerprints(base, fingerprints);
    CandidatePriorityKey {
        signal_score: observation.value,
        fingerprint_low: low.to_owned(),
        fingerprint_high: high.to_owned(),
        content_signature: observation.signature.clone(),
    }
}

fn pick_priority_key(
    current: Option<CandidatePriorityKey>,
    candidate: CandidatePriorityKey,
) -> Option<CandidatePriorityKey> {
    match current {
        None => Some(candidate),
        Some(existing) => {
            if compare_priority(&candidate, &existing) == Ordering::Less {
                Some(candidate)
            } else {
                Some(existing)
            }
        }
    }
}

fn signal_entry_cmp(
    left_pair: usize,
    right_pair: usize,
    bases: &[PairBase],
    fingerprints: &[Sha256],
    observations: &[Option<SignalObservation>],
) -> Ordering {
    let left = observations[left_pair]
        .as_ref()
        .expect("ranked signal entries always carry an observation");
    let right = observations[right_pair]
        .as_ref()
        .expect("ranked signal entries always carry an observation");
    let (left_low, left_high) = pair_fingerprints(&bases[left_pair], fingerprints);
    let (right_low, right_high) = pair_fingerprints(&bases[right_pair], fingerprints);
    right
        .value
        .total_cmp(&left.value)
        .then_with(|| left_low.cmp(right_low))
        .then_with(|| left_high.cmp(right_high))
        .then_with(|| left.signature.cmp(&right.signature))
}

fn signal_entry_equal(
    left_pair: usize,
    right_pair: usize,
    bases: &[PairBase],
    fingerprints: &[Sha256],
    observations: &[Option<SignalObservation>],
) -> bool {
    let left = observations[left_pair]
        .as_ref()
        .expect("ranked signal entries always carry an observation");
    let right = observations[right_pair]
        .as_ref()
        .expect("ranked signal entries always carry an observation");
    left.value == right.value
        && pair_fingerprints(&bases[left_pair], fingerprints)
            == pair_fingerprints(&bases[right_pair], fingerprints)
        && left.signature == right.signature
}

fn select_top_nominations(
    observations: &[Option<SignalObservation>],
    bases: &[PairBase],
    fingerprints: &[Sha256],
    submission_count: usize,
    bit: u8,
    nomination_bits: &mut [u8],
) {
    let mut by_submission: Vec<Vec<usize>> = vec![Vec::new(); submission_count];
    for (pair_index, observation) in observations.iter().enumerate() {
        if observation
            .as_ref()
            .is_some_and(|observation| observation.value > 0.0)
        {
            by_submission[bases[pair_index].left_index].push(pair_index);
            by_submission[bases[pair_index].right_index].push(pair_index);
        }
    }

    for pairs in by_submission.iter_mut() {
        if pairs.is_empty() {
            continue;
        }
        pairs.sort_by(|&left, &right| {
            signal_entry_cmp(left, right, bases, fingerprints, observations)
        });
        let cutoff_pair = if pairs.len() > NOMINATIONS_PER_SUBMISSION {
            Some(pairs[NOMINATIONS_PER_SUBMISSION - 1])
        } else {
            None
        };
        for (position, &pair_index) in pairs.iter().enumerate() {
            let include = if position < NOMINATIONS_PER_SUBMISSION {
                true
            } else if let Some(cutoff) = cutoff_pair {
                signal_entry_equal(pair_index, cutoff, bases, fingerprints, observations)
            } else {
                false
            };
            if include {
                nomination_bits[pair_index] |= bit;
            } else {
                break;
            }
        }
    }
}

fn compute_encoder_scores(
    run: &PreparedRun,
    bases: &[PairBase],
    fingerprints: &[Sha256],
    encoder_enabled: bool,
    encoder_cosine_by_pair_id: Option<&BTreeMap<Id, f64>>,
) -> Result<Vec<Option<SignalObservation>>, DetectionError> {
    let mut observations = vec![None; bases.len()];
    if !encoder_enabled {
        return Ok(observations);
    }
    let Some(scores) = encoder_cosine_by_pair_id else {
        return Err(static_error(
            "missing_encoder_scores",
            "enabled encoder retrieval signal requires precomputed pair cosine scores",
        ));
    };
    let submissions = run.submissions();
    for (pair_index, base) in bases.iter().enumerate() {
        if submissions[base.left_index].files().is_empty()
            || submissions[base.right_index].files().is_empty()
        {
            continue;
        }
        let Some(&score) = scores.get(&base.pair_id) else {
            continue;
        };
        if !score.is_finite() || !(-1.0..=1.0).contains(&score) {
            return Err(static_error(
                "invalid_encoder_scores",
                "precomputed encoder retrieval cosine scores must be finite and within [-1, 1]",
            ));
        }
        if score > 0.0 {
            let (low, high) = pair_fingerprints(base, fingerprints);
            let signature =
                matched_pair_signature(signal_label(CandidateSignal::EncoderRetrieval), low, high);
            observations[pair_index] = Some(SignalObservation {
                value: score,
                signature,
            });
        }
    }
    Ok(observations)
}

fn apply_candidate_budget(
    ceiling: Option<u64>,
    mandatory_exact: &[bool],
    in_candidate_union: &[bool],
    pair_priorities: &[Option<CandidatePriorityKey>],
) -> Result<Vec<bool>, DetectionError> {
    let mut admitted = vec![false; mandatory_exact.len()];
    let mandatory_count = mandatory_exact
        .iter()
        .filter(|mandatory| **mandatory)
        .count() as u64;

    match ceiling {
        None => {
            for pair_index in 0..admitted.len() {
                admitted[pair_index] = in_candidate_union[pair_index];
            }
            Ok(admitted)
        }
        Some(ceiling) => {
            if ceiling < mandatory_count {
                return Err(static_error(
                    "candidate_budget_below_mandatory",
                    "candidate pair budget cannot contain all mandatory exact-content pairs",
                ));
            }
            for (pair_index, mandatory) in mandatory_exact.iter().enumerate() {
                if *mandatory {
                    admitted[pair_index] = true;
                }
            }
            let mut remaining = ceiling - mandatory_count;
            let mut pending: Vec<usize> = (0..admitted.len())
                .filter(|&pair_index| {
                    in_candidate_union[pair_index] && !mandatory_exact[pair_index]
                })
                .collect();
            for &pair_index in &pending {
                if pair_priorities[pair_index].is_none() {
                    return Err(retrieval_invariant_error());
                }
            }
            pending.sort_by(|&left, &right| {
                let left_key = pair_priorities[left]
                    .as_ref()
                    .expect("pending budget pairs carry a priority key");
                let right_key = pair_priorities[right]
                    .as_ref()
                    .expect("pending budget pairs carry a priority key");
                compare_priority(left_key, right_key)
            });
            let mut position = 0usize;
            while position < pending.len() {
                let group_start = position;
                let group_key = pair_priorities[pending[position]]
                    .as_ref()
                    .expect("pending budget pairs carry a priority key");
                position += 1;
                while position < pending.len()
                    && pair_priorities[pending[position]]
                        .as_ref()
                        .is_some_and(|key| key == group_key)
                {
                    position += 1;
                }
                let group_len = (position - group_start) as u64;
                if group_len <= remaining {
                    for &pair_index in &pending[group_start..position] {
                        admitted[pair_index] = true;
                    }
                    remaining -= group_len;
                } else {
                    break;
                }
            }
            Ok(admitted)
        }
    }
}

// ---------------------------------------------------------------------------
// Efficient lexical fingerprint via chunk-gram inverted index
// ---------------------------------------------------------------------------

struct LexicalProfiles {
    profile_grams: Vec<Rc<[u32]>>,
    profile_gram_counts: Vec<u32>,
    profile_fingerprints: Vec<Sha256>,
    /// Submission indices owning each profile, ascending. A profile is retained
    /// once per submission that contains at least one chunk with that gram set.
    owners: Vec<Vec<usize>>,
    /// Global inverted index: gram id -> unique profile ids containing it.
    gram_postings: Vec<Vec<u32>>,
    gram_ids: HashMap<[char; 5], u32>,
    profiles_by_grams: HashMap<Rc<[u32]>, u32>,
    submission_profiles: Vec<Vec<u32>>,
}

impl LexicalProfiles {
    fn new(submission_count: usize) -> Self {
        Self {
            profile_grams: Vec::new(),
            profile_gram_counts: Vec::new(),
            profile_fingerprints: Vec::new(),
            owners: Vec::new(),
            gram_postings: Vec::new(),
            gram_ids: HashMap::new(),
            profiles_by_grams: HashMap::new(),
            submission_profiles: vec![Vec::new(); submission_count],
        }
    }

    fn add_submission(&mut self, submission_index: usize, submission: &SnapshotSubmission) {
        let owner = ExclusionOwner::Submission(Arc::from(submission.submission_id()));
        let mut files: Vec<&SnapshotFile> = submission.files().iter().collect();
        files.sort_by(|left, right| left.file_id().cmp(right.file_id()));
        let mut seen_profiles: BTreeSet<u32> = BTreeSet::new();

        for file in files {
            let view = NormalizedView::new(file.text());
            for chunk in chunks::chunks(&owner, file, &view) {
                let grams = distinct_chunk_grams(&view, &chunk.view_range);
                if grams.is_empty() {
                    continue;
                }
                let profile_id = self.intern_profile(&grams);
                seen_profiles.insert(profile_id);
            }
        }

        let profiles: Vec<u32> = seen_profiles.into_iter().collect();
        for &profile_id in &profiles {
            let owners = &mut self.owners[profile_id as usize];
            if owners.last().copied() != Some(submission_index) {
                owners.push(submission_index);
            }
        }
        self.submission_profiles[submission_index] = profiles;
    }

    fn intern_profile(&mut self, grams: &[[char; 5]]) -> u32 {
        let mut gram_ids = Vec::with_capacity(grams.len());
        for &gram in grams {
            let gram_id = match self.gram_ids.get(&gram).copied() {
                Some(gram_id) => gram_id,
                None => {
                    let gram_id = self.gram_postings.len() as u32;
                    self.gram_ids.insert(gram, gram_id);
                    self.gram_postings.push(Vec::new());
                    gram_id
                }
            };
            gram_ids.push(gram_id);
        }
        gram_ids.sort_unstable();
        let profile_key: Rc<[u32]> = Rc::from(gram_ids);
        if let Some(&profile_id) = self.profiles_by_grams.get(&profile_key) {
            return profile_id;
        }

        let profile_id = self.profile_grams.len() as u32;
        for &gram_id in profile_key.iter() {
            self.gram_postings[gram_id as usize].push(profile_id);
        }
        self.profile_gram_counts.push(profile_key.len() as u32);
        self.profile_fingerprints
            .push(chunk_gram_profile_fingerprint(grams));
        self.profile_grams.push(profile_key.clone());
        self.owners.push(Vec::new());
        self.profiles_by_grams.insert(profile_key, profile_id);
        profile_id
    }
}

fn distinct_chunk_grams(
    view: &NormalizedView,
    view_range: &std::ops::Range<usize>,
) -> Vec<[char; 5]> {
    let Some(slice) = view.text().get(view_range.clone()) else {
        return Vec::new();
    };
    let mut chars: Vec<char> = slice
        .chars()
        .filter(|scalar| !scalar.is_whitespace())
        .collect();
    if chars.len() < GRAM_SCALARS {
        return Vec::new();
    }
    let mut grams = Vec::with_capacity(chars.len() - GRAM_SCALARS + 1);
    for index in 0..=(chars.len() - GRAM_SCALARS) {
        grams.push([
            chars[index],
            chars[index + 1],
            chars[index + 2],
            chars[index + 3],
            chars[index + 4],
        ]);
    }
    chars.clear();
    grams.sort_unstable();
    grams.dedup();
    grams
}

fn chunk_gram_profile_fingerprint(grams: &[[char; 5]]) -> Sha256 {
    let mut state = Hasher::new();
    update_framed(&mut state, CHUNK_GRAM_PROFILE_DOMAIN);
    state.update((grams.len() as u64).to_be_bytes());
    for gram in grams {
        for scalar in gram {
            state.update((*scalar as u32).to_be_bytes());
        }
    }
    lowercase_hex(&state.finalize())
}

#[derive(Clone)]
struct LexicalBest {
    intersection: u32,
    union: u32,
    /// Profile ids ordered by ascending profile content fingerprint.
    profile_low: u32,
    profile_high: u32,
}

fn update_lexical_best(
    slot: &mut Option<LexicalBest>,
    profiles: &LexicalProfiles,
    intersection: u32,
    union: u32,
    profile_a: u32,
    profile_b: u32,
) {
    let fingerprint_a = &profiles.profile_fingerprints[profile_a as usize];
    let fingerprint_b = &profiles.profile_fingerprints[profile_b as usize];
    let (profile_low, profile_high) = if fingerprint_a <= fingerprint_b {
        (profile_a, profile_b)
    } else {
        (profile_b, profile_a)
    };

    let replace = match slot {
        None => true,
        Some(best) => {
            let candidate_scaled = u64::from(intersection) * u64::from(best.union);
            let best_scaled = u64::from(best.intersection) * u64::from(union);
            match candidate_scaled.cmp(&best_scaled) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => {
                    let candidate_low = &profiles.profile_fingerprints[profile_low as usize];
                    let candidate_high = &profiles.profile_fingerprints[profile_high as usize];
                    let best_low = &profiles.profile_fingerprints[best.profile_low as usize];
                    let best_high = &profiles.profile_fingerprints[best.profile_high as usize];
                    (candidate_low, candidate_high) < (best_low, best_high)
                }
            }
        }
    };
    if replace {
        *slot = Some(LexicalBest {
            intersection,
            union,
            profile_low,
            profile_high,
        });
    }
}

fn compute_lexical_scores(
    run: &PreparedRun,
    bases: &[PairBase],
    slot_to_pair: &[u32],
    submission_count: usize,
) -> Vec<Option<SignalObservation>> {
    let mut profiles = LexicalProfiles::new(submission_count);
    for (submission_index, submission) in run.submissions().iter().enumerate() {
        profiles.add_submission(submission_index, submission);
    }

    let mut best_by_pair: Vec<Option<LexicalBest>> = vec![None; bases.len()];
    if submission_count >= 2 {
        // Bounded transient accumulation: at most one left profile's right
        // matches are materialized at a time, never the left-submission
        // profile Cartesian product.
        let mut intersections: HashMap<u32, u32> = HashMap::new();
        for left in 0..submission_count {
            let left_profiles = &profiles.submission_profiles[left];
            if left_profiles.is_empty() {
                continue;
            }
            for &profile_a in left_profiles {
                intersections.clear();
                for &gram_id in profiles.profile_grams[profile_a as usize].iter() {
                    for &profile_b in &profiles.gram_postings[gram_id as usize] {
                        let has_right_owner = profiles.owners[profile_b as usize]
                            .last()
                            .is_some_and(|&owner| owner > left);
                        if has_right_owner {
                            *intersections.entry(profile_b).or_insert(0) += 1;
                        }
                    }
                }
                for (&profile_b, &intersection) in intersections.iter() {
                    let count_a = profiles.profile_gram_counts[profile_a as usize];
                    let count_b = profiles.profile_gram_counts[profile_b as usize];
                    let union = count_a + count_b - intersection;
                    if union == 0 {
                        continue;
                    }
                    for &right in &profiles.owners[profile_b as usize] {
                        if right <= left {
                            continue;
                        }
                        let Some(&pair_index) = slot_to_pair.get(left * submission_count + right)
                        else {
                            continue;
                        };
                        if pair_index == u32::MAX {
                            continue;
                        }
                        update_lexical_best(
                            &mut best_by_pair[pair_index as usize],
                            &profiles,
                            intersection,
                            union,
                            profile_a,
                            profile_b,
                        );
                    }
                }
            }
        }
    }

    bases
        .iter()
        .enumerate()
        .map(|(pair_index, _base)| {
            best_by_pair[pair_index].as_ref().map(|best| {
                let low = profiles.profile_fingerprints[best.profile_low as usize].as_str();
                let high = profiles.profile_fingerprints[best.profile_high as usize].as_str();
                let signature = matched_pair_signature(
                    signal_label(CandidateSignal::LexicalFingerprint),
                    low,
                    high,
                );
                SignalObservation {
                    value: f64::from(best.intersection) / f64::from(best.union),
                    signature,
                }
            })
        })
        .collect()
}

fn update_framed(state: &mut Hasher, bytes: &[u8]) {
    state.update((bytes.len() as u64).to_be_bytes());
    state.update(bytes);
}

fn lowercase_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(output, "{:02x}", *byte);
    }
    output
}
