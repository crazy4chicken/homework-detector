//! Deterministic cohort baseline, stratification, focal-cluster exclusion, and
//! contamination fallback for the frozen v1 protocol.
//!
//! The module operates on a prepared run plus pair observations. It is
//! independent of retrieval, grouping, policy, replay, and embedding modules.
//!
//! Frozen v1 rules implemented here:
//!
//! - For a focal pair, the peer pool excludes both focal submissions and every
//!   submission in the focal cluster: the connected component(s) under declared
//!   collaboration groups, byte-identical admitted file hashes, and full-file
//!   near-duplicate edges (maximum admitted-file pair normalized
//!   whitespace-stripped 5-scalar-gram Jaccard at least 0.9).
//! - Remaining content-eligible submissions (at least one admitted file) are
//!   sorted by ascending submission ID and paired consecutively and disjointly.
//! - Stratification uses submission modality (all admitted files text, all
//!   code, otherwise mixed), language (declared tag pair when both present,
//!   otherwise unknown/mixed), and total admitted decoded bytes in fixed
//!   buckets (short below 4096, medium below 65536, long at or above 65536).
//!   The narrowest stratum with at least 10 disjoint peer pairs is selected;
//!   fallback order is modality+language, modality, then all nonfocal peers.
//! - Robust summaries are median and MAD with scale 1.4826; anomaly is
//!   `(focal - median) / (1.4826 * MAD)`.
//! - Empirical baselines require at least 10 disjoint peer pairs, finite
//!   observations, non-zero MAD, no explicit short input, and an uncontaminated
//!   cohort. Otherwise no empirical percentile or anomaly is emitted and the
//!   baseline falls back to `PooledPrior` (or `TemplateAware` under
//!   contamination covered by an in-scope shared source).
//! - Missing peer measurements may be computed with the pure lexical
//!   comparison only for exhaustive lexical-only runs. Candidate mode and
//!   observed-only (for example embedding-enabled) selection never substitute a
//!   lexical observation: absent required peer measurements make the empirical
//!   baseline explicitly unavailable with `MissingPeerMeasurement`.
//! - Cohort contamination is triggered when at least half of in-scope
//!   submissions belong to strong-edge components with at least 3 submissions
//!   and density at least 0.8, or at least half of evaluated/partial pairs have
//!   exact maximum chunk-pair lexical Jaccard at least 0.5, or a dominant
//!   evidenced span sequence appears in at least half of in-scope submissions.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sha2::{Digest, Sha256};

use crate::coverage::PairStatus;
use crate::evidence::{RawSpan, SpanProvenance};
use crate::input::CollaborationGroup;
use crate::lexical::{self, LexicalMatch, PreparedSubmission};
use crate::risk::{BaselineKind, CohortBaseline, CohortRelative};
use crate::views::NormalizedView;
use crate::{
    ComparisonMode, DetectionError, Id, MediaType, PreparedRun, Sha256 as Sha256Hex,
    SnapshotSubmission,
};

/// Frozen estimator/baseline version identifier.
pub const BASELINE_VERSION: &str = "cohort-median-mad-v1";
/// Frozen estimator version recorded on baseline metadata.
pub const ESTIMATOR_VERSION: &str = "cohort-median-mad-v1";
/// Minimum number of disjoint nonfocal peer pairs for an empirical baseline.
pub const MIN_DISJOINT_PEER_PAIRS: usize = 10;
/// Robust scale applied to the median absolute deviation.
pub const MAD_SCALE: f64 = 1.4826;
/// Upper bound (exclusive) of the short length bucket in decoded bytes.
pub const SHORT_UPPER_BOUND_BYTES: u64 = 4096;
/// Lower bound (inclusive) of the long length bucket in decoded bytes.
pub const LONG_LOWER_BOUND_BYTES: u64 = 65_536;
/// Minimum submission count of a possible-common-source strong component.
pub const POSSIBLE_COMMON_SOURCE_MIN_SUBMISSIONS: usize = 3;
/// Minimum strong-edge density of a possible-common-source component.
pub const POSSIBLE_COMMON_SOURCE_MIN_DENSITY: f64 = 0.8;
/// Minimum normalized nonspace scalar count of a repeated evidence span.
pub const DOMINANT_SPAN_MIN_SCALARS: usize = 5;

/// Fixed domain separation for normalized span sequence fingerprints.
const SPAN_SEQUENCE_DOMAIN: &[u8] = b"homework-detector/baseline-span-sequence/v1";
/// Odd 64-bit rolling-hash base used only to filter candidate source windows.
const ROLLING_BASE: u64 = 0x0000_0100_0000_01B3;

const WARNING_TEMPLATE_AWARE: &str =
    "cohort baseline contaminated; using template-aware prior fallback";
const WARNING_POOLED_PRIOR: &str = "cohort baseline contaminated; using pooled prior fallback";

/// Submission modality over its admitted files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubmissionModality {
    Text,
    Code,
    Mixed,
}

/// Fixed v1 length bucket over total admitted decoded bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LengthBucket {
    Short,
    Medium,
    Long,
}

/// Pair language stratum key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LanguageKey {
    /// Both submissions declared a language tag; tags are sorted in byte order.
    Declared { low: String, high: String },
    /// At least one submission has no declared language tag.
    UnknownOrMixed,
}

/// Full deterministic stratum key for one submission pair.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PairStratumKey {
    /// Sorted pair of submission modalities.
    pub modalities: (SubmissionModality, SubmissionModality),
    /// Declared language tag pair, or unknown/mixed.
    pub language: LanguageKey,
    /// Sorted pair of length buckets.
    pub lengths: (LengthBucket, LengthBucket),
}

/// Stratum specificity selected for a focal pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StratumLevel {
    ModalityLanguageLength,
    ModalityLanguage,
    Modality,
    AllPeers,
}

/// Counts of disjoint nonfocal peer pairs matching each stratum level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StratumCounts {
    pub modality_language_length: usize,
    pub modality_language: usize,
    pub modality: usize,
    pub all_peers: usize,
}

/// How missing peer-pair localized strengths may be obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerMeasurementPolicy {
    /// Missing peer observations may be computed with the pure lexical
    /// comparison. Only legitimate for exhaustive lexical-only runs; candidate
    /// mode never allows lexical fallback.
    ExhaustiveLexicalFallback,
    /// Every selected peer pair must carry an observed localized match
    /// strength computed with the same enabled signals (for example candidate
    /// or embedding-enabled selection). Missing measurements make the
    /// empirical baseline explicitly unavailable.
    RequireObserved,
}

/// Where a peer-pair localized match strength came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerObservationSource {
    /// Supplied by the caller's pair observation list.
    Observed,
    /// Computed with the pure lexical comparison because no observation was
    /// supplied for the disjoint peer pair in an exhaustive lexical-only run.
    ComputedLexicalFallback,
    /// No observation was supplied and lexical fallback is not allowed.
    Missing,
}

/// One selected disjoint peer pair and its observation.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerPairDiagnostic {
    pub left_submission_id: Id,
    pub right_submission_id: Id,
    /// Finite localized match strength, or `None` when the supplied
    /// observation was non-finite/unavailable.
    pub localized_match_strength: Option<f64>,
    pub observation_source: PeerObservationSource,
}

/// Stratum selection details for one focal pair.
#[derive(Clone, Debug, PartialEq)]
pub struct StratumDiagnostics {
    pub focal_key: PairStratumKey,
    pub peer_pair_counts: StratumCounts,
    /// The narrowest stratum with at least 10 disjoint peer pairs, or `None`
    /// when even all nonfocal peers supply fewer than 10 pairs.
    pub selected_level: Option<StratumLevel>,
    /// Disjoint peer pairs in the selected stratum; empty when no stratum met
    /// the minimum.
    pub selected_peer_pairs: Vec<PeerPairDiagnostic>,
}

impl StratumDiagnostics {
    /// Number of disjoint peer pairs recorded on `CohortBaseline.independent_peer_pairs`.
    pub fn baseline_peer_pair_count(&self) -> usize {
        match self.selected_level {
            Some(_) => self.selected_peer_pairs.len(),
            None => self.peer_pair_counts.all_peers,
        }
    }
}

/// Why an empirical baseline could not be reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmpiricalUnavailableReason {
    InsufficientDisjointPeerPairs,
    /// A required peer measurement was absent and lexical fallback was not
    /// permitted for this run's selection signals.
    MissingPeerMeasurement,
    NonFiniteObservation,
    ZeroMad,
    ExplicitShortInput,
}

/// One dominant evidenced span repeated across submissions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DominantSpanDiagnostic {
    pub fingerprint: SpanFingerprint,
    pub submission_count: usize,
    /// True when every observed submission bearing this span belongs to a
    /// cohort covered by an in-scope shared source containing the span.
    pub template_covered: bool,
}

/// Cohort-level contamination diagnosis shared by every focal pair.
#[derive(Clone, Debug, PartialEq)]
pub struct ContaminationDiagnostics {
    pub contaminated: bool,
    /// At least half of in-scope submissions belong to possible-common-source
    /// strong-edge components.
    pub strong_component_triggered: bool,
    /// At least half of evaluated/partial pairs have exact maximum chunk-pair
    /// lexical Jaccard at least 0.5.
    pub lexical_pair_triggered: bool,
    /// A dominant evidenced span appears in at least half of in-scope
    /// submissions.
    pub dominant_span_triggered: bool,
    pub in_scope_submission_count: usize,
    pub strong_edge_component_count: usize,
    pub possible_common_source_component_count: usize,
    pub possible_common_source_submission_count: usize,
    pub evaluated_or_partial_pair_count: usize,
    pub lexical_half_or_more_pair_count: usize,
    pub dominant_spans: Vec<DominantSpanDiagnostic>,
    /// True only when dominant spans exist and every one is covered for every
    /// observed submission cohort by an in-scope shared source.
    pub dominant_spans_template_covered: bool,
    /// Fallback selected when contaminated: `TemplateAware` or `PooledPrior`.
    pub fallback_kind: Option<BaselineKind>,
    /// Content-free warning recorded when the baseline is contaminated.
    pub warning: Option<String>,
}

/// Per-focal-pair baseline diagnostics beyond [`CohortRelative`].
#[derive(Clone, Debug, PartialEq)]
pub struct BaselineDiagnostics {
    pub focal_left_submission_id: Id,
    pub focal_right_submission_id: Id,
    /// Focal strength when finite.
    pub focal_localized_match_strength: Option<f64>,
    /// Sorted IDs of the focal cluster (components containing either focal
    /// submission), including both focal submissions.
    pub focal_cluster_submission_ids: Vec<Id>,
    pub focal_cluster_size: usize,
    /// True when the focal pair participates in any collaboration, exact-hash,
    /// or near-duplicate cluster edge.
    pub leave_cluster_out: bool,
    pub stratum: StratumDiagnostics,
    pub peer_median: Option<f64>,
    pub peer_mad: Option<f64>,
    pub empirical_unavailable_reasons: Vec<EmpiricalUnavailableReason>,
    pub contamination: ContaminationDiagnostics,
}

/// Complete baseline result for one focal pair.
#[derive(Clone, Debug, PartialEq)]
pub struct BaselineEvaluation {
    /// Peer-relative measure ready for `PairRecord.cohort_relative`.
    pub relative: CohortRelative,
    pub diagnostics: BaselineDiagnostics,
}

impl BaselineEvaluation {
    /// Scoring feature value: anomaly when available, else 0.0.
    pub fn robust_cohort_anomaly(&self) -> f64 {
        self.relative.anomaly_score.unwrap_or(0.0)
    }

    /// Scoring feature missingness flag: 1.0 when anomaly is unavailable.
    pub fn missingness_flag(&self) -> f64 {
        if self.relative.anomaly_score.is_some() {
            0.0
        } else {
            1.0
        }
    }
}

/// Content-derived fingerprint of a normalized nonspace scalar sequence of at
/// least five scalars.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpanFingerprint {
    sequence_sha256: Sha256Hex,
    scalar_length: u32,
    rolling_hash: u64,
}

impl SpanFingerprint {
    /// Fingerprint a normalized view text or already nonspace sequence after
    /// removing every Unicode whitespace scalar. Returns `None` below five
    /// scalars.
    pub fn from_normalized_text(text: &str) -> Option<Self> {
        let sequence: String = text
            .chars()
            .filter(|scalar| !scalar.is_whitespace())
            .collect();
        Self::from_nonspace_sequence(&sequence)
    }

    /// Fingerprint an already whitespace-free normalized scalar sequence.
    /// Returns `None` below five scalars.
    pub fn from_nonspace_sequence(sequence: &str) -> Option<Self> {
        if sequence.chars().any(char::is_whitespace) {
            return None;
        }
        let scalar_count = sequence.chars().count();
        if scalar_count < DOMINANT_SPAN_MIN_SCALARS || scalar_count > u32::MAX as usize {
            return None;
        }
        Some(Self {
            sequence_sha256: hash_span_sequence(sequence),
            scalar_length: scalar_count as u32,
            rolling_hash: rolling_hash_chars(sequence.chars()),
        })
    }

    /// Resolve an evidence span against its owning submission and fingerprint
    /// the span's normalized nonspace scalar sequence.
    pub fn from_evidence_span(submission: &SnapshotSubmission, span: &RawSpan) -> Option<Self> {
        let file = submission.files().iter().find(|file| {
            file.file_id() == span.file_id && file.content_sha256() == span.content_sha256
        })?;
        let view = NormalizedView::new(file.text());
        match &span.provenance {
            SpanProvenance::Chunk(provenance) => {
                let text = view.text().get(provenance.view_range.clone())?;
                Self::from_normalized_text(text)
            }
            SpanProvenance::RawFile(_) => Self::from_normalized_text(view.text()),
        }
    }

    /// Lowercase hexadecimal SHA-256 of the normalized nonspace sequence.
    pub fn sequence_sha256(&self) -> &str {
        &self.sequence_sha256
    }

    /// Number of normalized nonspace scalars in the sequence.
    pub fn scalar_length(&self) -> usize {
        self.scalar_length as usize
    }
}

impl fmt::Display for SpanFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}:{}",
            self.scalar_length,
            &self.sequence_sha256[..self.sequence_sha256.len().min(12)]
        )
    }
}

/// One pair observation supplied to the baseline.
///
/// The caller should supply at most one observation per unordered submission
/// pair. Evaluated/partial observations drive contamination detection. A
/// not-evaluated observation may still carry a localized match strength
/// computed for baseline peer use; contamination criteria ignore it.
#[derive(Clone, Debug, PartialEq)]
pub struct PairObservation {
    pub pair_id: Id,
    pub left_submission_id: Id,
    pub right_submission_id: Id,
    pub status: PairStatus,
    /// Raw localized match strength computed with the same enabled signals.
    pub localized_match_strength: Option<f64>,
    /// Exact max chunk-pair lexical Jaccard at least 0.5 (evaluated/partial).
    pub max_char5_at_least_half: bool,
    /// Evidenced matched span sequence fingerprints present on both sides.
    pub span_fingerprints: Vec<SpanFingerprint>,
    /// Explicitly declared short input for this pair.
    pub explicit_short_input: bool,
}

impl PairObservation {
    pub fn new(
        pair_id: impl Into<Id>,
        left_submission_id: impl Into<Id>,
        right_submission_id: impl Into<Id>,
        status: PairStatus,
        localized_match_strength: Option<f64>,
        max_char5_at_least_half: bool,
    ) -> Self {
        Self {
            pair_id: pair_id.into(),
            left_submission_id: left_submission_id.into(),
            right_submission_id: right_submission_id.into(),
            status,
            localized_match_strength,
            max_char5_at_least_half,
            span_fingerprints: Vec::new(),
            explicit_short_input: false,
        }
    }

    /// Attach evidenced span fingerprints, deduplicating and sorting them.
    pub fn with_span_fingerprints(
        mut self,
        fingerprints: impl IntoIterator<Item = SpanFingerprint>,
    ) -> Self {
        let mut unique: BTreeSet<SpanFingerprint> = self.span_fingerprints.into_iter().collect();
        unique.extend(fingerprints);
        self.span_fingerprints = unique.into_iter().collect();
        self
    }

    /// Mark this observation as explicit short input.
    pub fn with_explicit_short_input(mut self, explicit_short_input: bool) -> Self {
        self.explicit_short_input = explicit_short_input;
        self
    }

    /// Build a pair observation from an existing lexical match and the two
    /// owning submissions, including retained and linked evidence span
    /// fingerprints.
    pub fn from_lexical_match(
        pair_id: impl Into<Id>,
        status: PairStatus,
        left: &SnapshotSubmission,
        right: &SnapshotSubmission,
        matched: &LexicalMatch,
    ) -> Self {
        let mut fingerprints = BTreeSet::new();
        for evidence in matched.evidence.iter().chain(
            matched
                .linked_evidence
                .iter()
                .map(|linked| &linked.evidence),
        ) {
            let fingerprint = SpanFingerprint::from_evidence_span(left, &evidence.left)
                .or_else(|| SpanFingerprint::from_evidence_span(right, &evidence.right));
            if let Some(fingerprint) = fingerprint {
                fingerprints.insert(fingerprint);
            }
        }
        Self {
            pair_id: pair_id.into(),
            left_submission_id: left.submission_id().to_owned(),
            right_submission_id: right.submission_id().to_owned(),
            status,
            localized_match_strength: Some(matched.localized_match_strength),
            max_char5_at_least_half: matched.max_char5_at_least_half(),
            span_fingerprints: fingerprints.into_iter().collect(),
            explicit_short_input: false,
        }
    }
}

/// Focal pair query for one cohort-relative baseline evaluation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocalPair<'a> {
    pub left_submission_id: &'a str,
    pub right_submission_id: &'a str,
    /// Focal pair raw localized match strength from the same enabled signals.
    pub localized_match_strength: f64,
    /// Explicit short-input declaration propagated by the caller.
    pub explicit_short_input: bool,
}

impl<'a> FocalPair<'a> {
    pub fn new(
        left_submission_id: &'a str,
        right_submission_id: &'a str,
        localized_match_strength: f64,
    ) -> Self {
        Self {
            left_submission_id,
            right_submission_id,
            localized_match_strength,
            explicit_short_input: false,
        }
    }

    pub fn with_short_input(mut self, explicit_short_input: bool) -> Self {
        self.explicit_short_input = explicit_short_input;
        self
    }
}

/// Submission modality over admitted files: all text, all code, otherwise
/// mixed (including a submission with no admitted files).
pub fn submission_modality(submission: &SnapshotSubmission) -> SubmissionModality {
    let mut all_text = true;
    let mut all_code = true;
    let mut any_file = false;
    for file in submission.files() {
        any_file = true;
        match *file.media_type() {
            MediaType::Text => all_code = false,
            MediaType::Code => all_text = false,
            MediaType::Mixed => {
                all_text = false;
                all_code = false;
            }
        }
    }
    if !any_file {
        SubmissionModality::Mixed
    } else if all_text {
        SubmissionModality::Text
    } else if all_code {
        SubmissionModality::Code
    } else {
        SubmissionModality::Mixed
    }
}

/// Total decoded raw byte length of a submission's admitted files.
pub fn submission_total_decoded_bytes(submission: &SnapshotSubmission) -> u64 {
    submission.files().iter().fold(0u64, |total, file| {
        total.saturating_add(file.decoded_byte_length() as u64)
    })
}

/// Fixed v1 length bucket for a decoded byte count.
pub fn length_bucket_for_bytes(bytes: u64) -> LengthBucket {
    if bytes < SHORT_UPPER_BOUND_BYTES {
        LengthBucket::Short
    } else if bytes < LONG_LOWER_BOUND_BYTES {
        LengthBucket::Medium
    } else {
        LengthBucket::Long
    }
}

/// Length bucket of a submission from its total admitted decoded bytes.
pub fn submission_length_bucket(submission: &SnapshotSubmission) -> LengthBucket {
    length_bucket_for_bytes(submission_total_decoded_bytes(submission))
}

/// Pair language key: declared tags sorted when both are present, otherwise
/// unknown/mixed.
pub fn pair_language_key(left: Option<&str>, right: Option<&str>) -> LanguageKey {
    match (left, right) {
        (Some(left), Some(right)) => {
            if left <= right {
                LanguageKey::Declared {
                    low: left.to_owned(),
                    high: right.to_owned(),
                }
            } else {
                LanguageKey::Declared {
                    low: right.to_owned(),
                    high: left.to_owned(),
                }
            }
        }
        _ => LanguageKey::UnknownOrMixed,
    }
}

/// Deterministic pair modality key with modalities sorted in enum order
/// (`Text < Code < Mixed`).
pub fn pair_modality_key(
    left: SubmissionModality,
    right: SubmissionModality,
) -> (SubmissionModality, SubmissionModality) {
    if left <= right {
        (left, right)
    } else {
        (right, left)
    }
}

/// Deterministic pair length key with buckets sorted (`Short < Medium < Long`).
pub fn pair_length_key(left: LengthBucket, right: LengthBucket) -> (LengthBucket, LengthBucket) {
    if left <= right {
        (left, right)
    } else {
        (right, left)
    }
}

/// Deterministic stratum key for a submission pair from prepared submissions.
pub fn submission_pair_stratum_key(
    left: &SnapshotSubmission,
    right: &SnapshotSubmission,
) -> PairStratumKey {
    PairStratumKey {
        modalities: pair_modality_key(submission_modality(left), submission_modality(right)),
        language: pair_language_key(left.language(), right.language()),
        lengths: pair_length_key(
            submission_length_bucket(left),
            submission_length_bucket(right),
        ),
    }
}

/// Reusable cohort baseline analyzer over a prepared run and pair observations.
///
/// Construction computes cohort-wide contamination and focal-cluster
/// components once. Each [`Self::evaluate_focal_pair`] call performs disjoint
/// nonfocal peer selection and robust baseline calculation for the focal pair.
pub struct BaselineAnalyzer<'a> {
    run: &'a PreparedRun,
    index_by_id: BTreeMap<&'a str, usize>,
    observation_by_pair: BTreeMap<(usize, usize), &'a PairObservation>,
    content_eligible: Vec<bool>,
    modality: Vec<SubmissionModality>,
    language: Vec<Option<&'a str>>,
    length_bucket: Vec<LengthBucket>,
    root_of: Vec<usize>,
    has_edge: Vec<bool>,
    allow_lexical_peer_fallback: bool,
    contamination: ContaminationDiagnostics,
}

impl<'a> BaselineAnalyzer<'a> {
    /// Build an analyzer. `collaboration_groups` should be the validated
    /// manifest collaboration groups for this run.
    ///
    /// The default policy allows lexical peer fallback only for exhaustive
    /// runs and requires observed peer measurements in candidate mode. Use
    /// [`Self::new_with_policy`] to require observed measurements for an
    /// embedding-enabled exhaustive run.
    pub fn new(
        run: &'a PreparedRun,
        collaboration_groups: &[CollaborationGroup],
        observations: &'a [PairObservation],
    ) -> Result<Self, DetectionError> {
        let policy = match run.mode() {
            ComparisonMode::Exhaustive => PeerMeasurementPolicy::ExhaustiveLexicalFallback,
            ComparisonMode::Candidate => PeerMeasurementPolicy::RequireObserved,
        };
        Self::new_with_policy(run, collaboration_groups, observations, policy)
    }

    /// Build an analyzer with an explicit peer-measurement policy.
    ///
    /// Lexical fallback is never applied in candidate mode even when
    /// `ExhaustiveLexicalFallback` is requested; absent peer measurements then
    /// produce explicit unavailable diagnostics instead of a mismatched-signal
    /// baseline.
    pub fn new_with_policy(
        run: &'a PreparedRun,
        collaboration_groups: &[CollaborationGroup],
        observations: &'a [PairObservation],
        policy: PeerMeasurementPolicy,
    ) -> Result<Self, DetectionError> {
        let allow_lexical_peer_fallback = policy
            == PeerMeasurementPolicy::ExhaustiveLexicalFallback
            && *run.mode() == ComparisonMode::Exhaustive;
        let submissions = run.submissions();
        let count = submissions.len();

        let mut index_by_id: BTreeMap<&'a str, usize> = BTreeMap::new();
        for (index, submission) in submissions.iter().enumerate() {
            index_by_id.insert(submission.submission_id(), index);
        }

        let mut observation_by_pair: BTreeMap<(usize, usize), &'a PairObservation> =
            BTreeMap::new();
        for observation in observations {
            let (left, right) = resolve_observation_pair(observation, &index_by_id)?;
            let key = ordered_pair(left, right);
            if observation_by_pair.insert(key, observation).is_some() {
                return Err(baseline_error(
                    "baseline_duplicate_pair_observation",
                    "pair observations must be unique per unordered submission pair",
                ));
            }
        }

        let mut content_eligible = Vec::with_capacity(count);
        let mut modality = Vec::with_capacity(count);
        let mut language = Vec::with_capacity(count);
        let mut length_bucket = Vec::with_capacity(count);
        for submission in submissions {
            content_eligible.push(!submission.files().is_empty());
            modality.push(submission_modality(submission));
            language.push(submission.language());
            length_bucket.push(submission_length_bucket(submission));
        }

        let (root_of, has_edge) = build_focal_components(run, collaboration_groups, &index_by_id)?;
        let contamination = assess_contamination(run, &index_by_id, observations)?;

        Ok(Self {
            run,
            index_by_id,
            observation_by_pair,
            content_eligible,
            modality,
            language,
            length_bucket,
            root_of,
            has_edge,
            allow_lexical_peer_fallback,
            contamination,
        })
    }

    /// Cohort-level contamination diagnosis.
    pub fn contamination(&self) -> &ContaminationDiagnostics {
        &self.contamination
    }

    /// Evaluate the cohort-relative baseline for one focal pair.
    pub fn evaluate_focal_pair(
        &self,
        focal: FocalPair<'_>,
    ) -> Result<BaselineEvaluation, DetectionError> {
        let (focal_left, focal_right) =
            self.resolve_pair(focal.left_submission_id, focal.right_submission_id)?;
        let submissions = self.run.submissions();
        let submission_count = submissions.len();

        let left_root = self.root_of[focal_left];
        let right_root = self.root_of[focal_right];
        let mut in_focal_cluster = vec![false; submission_count];
        let mut focal_cluster_submission_ids = Vec::new();
        for index in 0..submission_count {
            let root = self.root_of[index];
            if root == left_root || root == right_root {
                in_focal_cluster[index] = true;
                focal_cluster_submission_ids.push(submissions[index].submission_id().to_owned());
            }
        }
        focal_cluster_submission_ids.sort();
        let focal_cluster_size = focal_cluster_submission_ids.len();
        let leave_cluster_out = self.has_edge[focal_left] || self.has_edge[focal_right];

        // Remaining content-eligible submissions, ascending submission ID.
        let mut peer_pool: Vec<usize> = (0..submission_count)
            .filter(|&index| self.content_eligible[index] && !in_focal_cluster[index])
            .collect();
        peer_pool.sort_by(|&left, &right| {
            submissions[left]
                .submission_id()
                .cmp(submissions[right].submission_id())
        });
        let all_peer_pairs: Vec<(usize, usize)> = peer_pool
            .chunks_exact(2)
            .map(|chunk| (chunk[0], chunk[1]))
            .collect();

        let focal_key = self.pair_key_at(focal_left, focal_right);
        let mut peer_pairs_with_keys: Vec<((usize, usize), PairStratumKey)> =
            Vec::with_capacity(all_peer_pairs.len());
        let mut counts = StratumCounts {
            modality_language_length: 0,
            modality_language: 0,
            modality: 0,
            all_peers: all_peer_pairs.len(),
        };
        for (left, right) in all_peer_pairs {
            let key = self.pair_key_at(left, right);
            if key.modalities == focal_key.modalities {
                counts.modality += 1;
                if key.language == focal_key.language {
                    counts.modality_language += 1;
                    if key.lengths == focal_key.lengths {
                        counts.modality_language_length += 1;
                    }
                }
            }
            peer_pairs_with_keys.push(((left, right), key));
        }

        let selected_level = if counts.modality_language_length >= MIN_DISJOINT_PEER_PAIRS {
            Some(StratumLevel::ModalityLanguageLength)
        } else if counts.modality_language >= MIN_DISJOINT_PEER_PAIRS {
            Some(StratumLevel::ModalityLanguage)
        } else if counts.modality >= MIN_DISJOINT_PEER_PAIRS {
            Some(StratumLevel::Modality)
        } else if counts.all_peers >= MIN_DISJOINT_PEER_PAIRS {
            Some(StratumLevel::AllPeers)
        } else {
            None
        };

        let selected_pairs: Vec<(usize, usize)> = match selected_level {
            Some(level) => peer_pairs_with_keys
                .iter()
                .filter(|(_, key)| key_matches_level(level, key, &focal_key))
                .map(|(pair, _)| *pair)
                .collect(),
            None => Vec::new(),
        };

        let focal_strength = if focal.localized_match_strength.is_finite() {
            Some(focal.localized_match_strength)
        } else {
            None
        };
        let insufficient_pairs = selected_level.is_none();
        let mut non_finite_observation = focal_strength.is_none();
        let mut zero_mad = false;
        let mut explicit_short_input = focal.explicit_short_input
            || self
                .observation_by_pair
                .get(&ordered_pair(focal_left, focal_right))
                .is_some_and(|observation| observation.explicit_short_input);

        let mut peer_diagnostics = Vec::with_capacity(selected_pairs.len());
        let mut values = Vec::with_capacity(selected_pairs.len());
        let mut missing_peer_measurement = false;
        for (left, right) in selected_pairs {
            let first = if submissions[left].submission_id() <= submissions[right].submission_id() {
                left
            } else {
                right
            };
            let second = if first == left { right } else { left };
            let key = ordered_pair(first, second);

            let observed = self.observation_by_pair.get(&key).copied();
            if let Some(observation) = observed {
                if observation.explicit_short_input {
                    explicit_short_input = true;
                }
            }

            let (value, source) = match observed {
                Some(observation) => match observation.localized_match_strength {
                    Some(strength) => {
                        if strength.is_finite() {
                            (Some(strength), PeerObservationSource::Observed)
                        } else {
                            non_finite_observation = true;
                            (None, PeerObservationSource::Observed)
                        }
                    }
                    None => {
                        if matches!(
                            observation.status,
                            PairStatus::Evaluated | PairStatus::Partial
                        ) {
                            missing_peer_measurement = true;
                            (None, PeerObservationSource::Missing)
                        } else if self.allow_lexical_peer_fallback {
                            let strength = self.lexical_peer_strength(first, second)?;
                            if strength.is_finite() {
                                (
                                    Some(strength),
                                    PeerObservationSource::ComputedLexicalFallback,
                                )
                            } else {
                                non_finite_observation = true;
                                (None, PeerObservationSource::ComputedLexicalFallback)
                            }
                        } else {
                            missing_peer_measurement = true;
                            (None, PeerObservationSource::Missing)
                        }
                    }
                },
                None => {
                    if self.allow_lexical_peer_fallback {
                        let strength = self.lexical_peer_strength(first, second)?;
                        if strength.is_finite() {
                            (
                                Some(strength),
                                PeerObservationSource::ComputedLexicalFallback,
                            )
                        } else {
                            non_finite_observation = true;
                            (None, PeerObservationSource::ComputedLexicalFallback)
                        }
                    } else {
                        missing_peer_measurement = true;
                        (None, PeerObservationSource::Missing)
                    }
                }
            };

            if let Some(value) = value {
                values.push(value);
            }
            peer_diagnostics.push(PeerPairDiagnostic {
                left_submission_id: submissions[first].submission_id().to_owned(),
                right_submission_id: submissions[second].submission_id().to_owned(),
                localized_match_strength: value,
                observation_source: source,
            });
        }

        let mut peer_median = None;
        let mut peer_mad = None;
        if selected_level.is_some()
            && !non_finite_observation
            && values.len() == peer_diagnostics.len()
            && !values.is_empty()
        {
            let median = median(&values);
            let deviation = median_absolute_deviation(&values, median);
            peer_median = Some(median);
            peer_mad = Some(deviation);
            if deviation == 0.0 {
                zero_mad = true;
            }
        }

        // An anomaly is available only for a finite, uncontaminated empirical
        // baseline with non-zero MAD, complete required peer measurements, and
        // no explicit short input.
        let mut anomaly_candidate = None;
        if !self.contamination.contaminated
            && !insufficient_pairs
            && !missing_peer_measurement
            && !non_finite_observation
            && !zero_mad
            && !explicit_short_input
        {
            if let (Some(strength), Some(median), Some(mad)) =
                (focal_strength, peer_median, peer_mad)
            {
                if mad > 0.0 {
                    let candidate = (strength - median) / (MAD_SCALE * mad);
                    if candidate.is_finite() {
                        anomaly_candidate = Some(candidate);
                    } else {
                        non_finite_observation = true;
                    }
                }
            }
        }

        let mut reasons = Vec::new();
        if insufficient_pairs {
            reasons.push(EmpiricalUnavailableReason::InsufficientDisjointPeerPairs);
        }
        if missing_peer_measurement {
            reasons.push(EmpiricalUnavailableReason::MissingPeerMeasurement);
        }
        if non_finite_observation {
            reasons.push(EmpiricalUnavailableReason::NonFiniteObservation);
        }
        if zero_mad {
            reasons.push(EmpiricalUnavailableReason::ZeroMad);
        }
        if explicit_short_input {
            reasons.push(EmpiricalUnavailableReason::ExplicitShortInput);
        }

        let contaminated = self.contamination.contaminated;
        let empirical_valid = !contaminated
            && reasons.is_empty()
            && anomaly_candidate.is_some()
            && focal_strength.is_some()
            && peer_mad.is_some_and(|mad| mad > 0.0);

        let (kind, fallback, small_cohort_caveat, anomaly, percentile) = if contaminated {
            let kind = self
                .contamination
                .fallback_kind
                .unwrap_or(BaselineKind::PooledPrior);
            (
                kind,
                Some(baseline_kind_label(kind).to_owned()),
                !reasons.is_empty(),
                None,
                None,
            )
        } else if !empirical_valid {
            (
                BaselineKind::PooledPrior,
                Some(baseline_kind_label(BaselineKind::PooledPrior).to_owned()),
                true,
                None,
                None,
            )
        } else {
            let percentile = Some(percentile_rank_0_100(
                &values,
                focal_strength.expect("empirical validity requires focal strength"),
            ));
            (
                BaselineKind::Empirical,
                None,
                false,
                anomaly_candidate,
                percentile,
            )
        };

        let independent_peer_pairs = match selected_level {
            Some(_) => peer_diagnostics.len(),
            None => counts.all_peers,
        };
        let baseline = CohortBaseline {
            kind,
            version: BASELINE_VERSION.to_owned(),
            independent_peer_pairs: independent_peer_pairs as u64,
            estimator: ESTIMATOR_VERSION.to_owned(),
            contaminated,
            fallback,
            small_cohort_caveat,
        };
        let relative = CohortRelative {
            anomaly_score: anomaly,
            percentile,
            baseline,
            leave_cluster_out,
        };
        let diagnostics = BaselineDiagnostics {
            focal_left_submission_id: submissions[focal_left].submission_id().to_owned(),
            focal_right_submission_id: submissions[focal_right].submission_id().to_owned(),
            focal_localized_match_strength: focal_strength,
            focal_cluster_submission_ids,
            focal_cluster_size,
            leave_cluster_out,
            stratum: StratumDiagnostics {
                focal_key,
                peer_pair_counts: counts,
                selected_level,
                selected_peer_pairs: peer_diagnostics,
            },
            peer_median,
            peer_mad,
            empirical_unavailable_reasons: reasons,
            contamination: self.contamination.clone(),
        };
        Ok(BaselineEvaluation {
            relative,
            diagnostics,
        })
    }

    fn resolve_pair(
        &self,
        left_id: &str,
        right_id: &str,
    ) -> Result<(usize, usize), DetectionError> {
        let left = *self.index_by_id.get(left_id).ok_or_else(|| {
            baseline_error(
                "baseline_unknown_submission",
                "baseline focal pair references an unknown submission",
            )
        })?;
        let right = *self.index_by_id.get(right_id).ok_or_else(|| {
            baseline_error(
                "baseline_unknown_submission",
                "baseline focal pair references an unknown submission",
            )
        })?;
        if left == right {
            return Err(baseline_error(
                "baseline_self_pair",
                "baseline focal pair requires two distinct submissions",
            ));
        }
        Ok((left, right))
    }

    fn pair_key_at(&self, left: usize, right: usize) -> PairStratumKey {
        PairStratumKey {
            modalities: pair_modality_key(self.modality[left], self.modality[right]),
            language: pair_language_key(self.language[left], self.language[right]),
            lengths: pair_length_key(self.length_bucket[left], self.length_bucket[right]),
        }
    }

    fn lexical_peer_strength(&self, left: usize, right: usize) -> Result<f64, DetectionError> {
        let matched = lexical::compare_submissions(
            &self.run.submissions()[left],
            &self.run.submissions()[right],
        )?;
        Ok(matched.localized_match_strength)
    }
}

/// Convenience entry point that builds an analyzer and evaluates one focal pair.
pub fn evaluate_focal_pair(
    run: &PreparedRun,
    collaboration_groups: &[CollaborationGroup],
    observations: &[PairObservation],
    focal: FocalPair<'_>,
) -> Result<BaselineEvaluation, DetectionError> {
    BaselineAnalyzer::new(run, collaboration_groups, observations)?.evaluate_focal_pair(focal)
}

/// Convenience entry point with an explicit peer-measurement policy.
pub fn evaluate_focal_pair_with_policy(
    run: &PreparedRun,
    collaboration_groups: &[CollaborationGroup],
    observations: &[PairObservation],
    focal: FocalPair<'_>,
    policy: PeerMeasurementPolicy,
) -> Result<BaselineEvaluation, DetectionError> {
    BaselineAnalyzer::new_with_policy(run, collaboration_groups, observations, policy)?
        .evaluate_focal_pair(focal)
}

fn baseline_kind_label(kind: BaselineKind) -> &'static str {
    match kind {
        BaselineKind::Empirical => "Empirical",
        BaselineKind::PooledPrior => "PooledPrior",
        BaselineKind::TemplateAware => "TemplateAware",
    }
}

fn key_matches_level(level: StratumLevel, key: &PairStratumKey, focal: &PairStratumKey) -> bool {
    match level {
        StratumLevel::ModalityLanguageLength => {
            key.modalities == focal.modalities
                && key.language == focal.language
                && key.lengths == focal.lengths
        }
        StratumLevel::ModalityLanguage => {
            key.modalities == focal.modalities && key.language == focal.language
        }
        StratumLevel::Modality => key.modalities == focal.modalities,
        StratumLevel::AllPeers => true,
    }
}

fn ordered_pair(left: usize, right: usize) -> (usize, usize) {
    if left <= right {
        (left, right)
    } else {
        (right, left)
    }
}

fn resolve_observation_pair(
    observation: &PairObservation,
    index_by_id: &BTreeMap<&str, usize>,
) -> Result<(usize, usize), DetectionError> {
    let left = *index_by_id
        .get(observation.left_submission_id.as_str())
        .ok_or_else(|| {
            baseline_error(
                "baseline_unknown_submission",
                "pair observation references an unknown submission",
            )
        })?;
    let right = *index_by_id
        .get(observation.right_submission_id.as_str())
        .ok_or_else(|| {
            baseline_error(
                "baseline_unknown_submission",
                "pair observation references an unknown submission",
            )
        })?;
    if left == right {
        return Err(baseline_error(
            "baseline_self_pair",
            "pair observation requires two distinct submissions",
        ));
    }
    Ok((left, right))
}

fn baseline_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let length = sorted.len();
    if length % 2 == 1 {
        sorted[length / 2]
    } else {
        (sorted[length / 2 - 1] + sorted[length / 2]) / 2.0
    }
}

fn median_absolute_deviation(values: &[f64], center: f64) -> f64 {
    let deviations: Vec<f64> = values.iter().map(|value| (value - center).abs()).collect();
    median(&deviations)
}

/// Empirical percentile rank in `[0, 100]` using midrank tie handling.
fn percentile_rank_0_100(values: &[f64], focal: f64) -> f64 {
    let mut less = 0usize;
    let mut equal = 0usize;
    for &value in values {
        if value < focal {
            less += 1;
        } else if value == focal {
            equal += 1;
        }
    }
    let count = values.len() as f64;
    if count == 0.0 {
        return 0.0;
    }
    100.0 * (less as f64 + 0.5 * equal as f64) / count
}

fn hash_span_sequence(sequence: &str) -> Sha256Hex {
    let mut hasher = Sha256::new();
    hasher.update(SPAN_SEQUENCE_DOMAIN);
    hasher.update(sequence.as_bytes());
    lowercase_hex(&hasher.finalize())
}

fn lowercase_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn rolling_hash_chars<I: Iterator<Item = char>>(chars: I) -> u64 {
    chars.fold(0u64, |hash, scalar| {
        hash.wrapping_mul(ROLLING_BASE)
            .wrapping_add((scalar as u64).wrapping_add(1))
    })
}

fn rolling_hash_slice(chars: &[char]) -> u64 {
    rolling_hash_chars(chars.iter().copied())
}

fn rolling_base_power(mut exponent: usize) -> u64 {
    let mut result = 1u64;
    let mut base = ROLLING_BASE;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = result.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exponent >>= 1;
    }
    result
}

struct UnionFind {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl UnionFind {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            size: vec![1; count],
        }
    }

    fn find(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            let parent = self.parent[index];
            let grandparent = self.parent[parent];
            self.parent[index] = grandparent;
            index = grandparent;
        }
        index
    }

    fn union(&mut self, left: usize, right: usize) -> bool {
        let left_root = self.find(left);
        let right_root = self.find(right);
        if left_root == right_root {
            return false;
        }
        let (keep, attach) = if self.size[left_root] >= self.size[right_root] {
            (left_root, right_root)
        } else {
            (right_root, left_root)
        };
        self.parent[attach] = keep;
        self.size[keep] += self.size[attach];
        true
    }
}

struct FileGramInfo {
    gram_count: usize,
    small_text: Option<String>,
}

fn build_focal_components<'a>(
    run: &'a PreparedRun,
    collaboration_groups: &[CollaborationGroup],
    index_by_id: &BTreeMap<&'a str, usize>,
) -> Result<(Vec<usize>, Vec<bool>), DetectionError> {
    let submissions = run.submissions();
    let count = submissions.len();
    let mut uf = UnionFind::new(count);
    let mut has_edge = vec![false; count];

    // Collaboration groups are cliques.
    for group in collaboration_groups {
        let mut members = BTreeSet::new();
        for submission_id in &group.submission_ids {
            let index = *index_by_id.get(submission_id.as_str()).ok_or_else(|| {
                baseline_error(
                    "baseline_invalid_collaboration_group",
                    "collaboration group references an unknown submission",
                )
            })?;
            members.insert(index);
        }
        if members.len() < 2 {
            continue;
        }
        let first = *members.iter().next().expect("nonempty collaboration group");
        for &member in &members {
            has_edge[member] = true;
            if member != first {
                uf.union(first, member);
            }
        }
    }

    // Byte-identical admitted file hashes.
    let mut hash_groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, submission) in submissions.iter().enumerate() {
        let mut hashes = BTreeSet::new();
        for file in submission.files() {
            hashes.insert(file.content_sha256());
        }
        for hash in hashes {
            hash_groups.entry(hash).or_default().push(index);
        }
    }
    for members in hash_groups.values() {
        if members.len() < 2 {
            continue;
        }
        let first = members[0];
        for &member in members {
            has_edge[member] = true;
            if member != first {
                uf.union(first, member);
            }
        }
    }

    // Full-file near-duplicate edges (exact lexical definition, Jaccard >= 0.9).
    let mut file_gram_info: Vec<Vec<FileGramInfo>> = (0..count).map(|_| Vec::new()).collect();
    let mut prefix_entries: Vec<([char; 5], u32)> = Vec::new();
    let mut small_entries: Vec<(String, u32)> = Vec::new();
    for index in 0..count {
        let submission = &submissions[index];
        if submission.files().is_empty() {
            continue;
        }
        for file in submission.files() {
            let view = NormalizedView::new(file.text());
            let nonspace: Vec<char> = view
                .text()
                .chars()
                .filter(|scalar| !scalar.is_whitespace())
                .collect();
            if nonspace.len() < 5 {
                let small: String = nonspace.into_iter().collect();
                file_gram_info[index].push(FileGramInfo {
                    gram_count: 0,
                    small_text: Some(small.clone()),
                });
                small_entries.push((small, index as u32));
                continue;
            }
            let mut grams: Vec<[char; 5]> = Vec::with_capacity(nonspace.len() - 4);
            for window in nonspace.windows(5) {
                grams.push([window[0], window[1], window[2], window[3], window[4]]);
            }
            grams.sort_unstable();
            grams.dedup();
            let gram_count = grams.len();
            // Exact prefix-filter length for Jaccard >= 0.9: floor(a / 10) + 1.
            let prefix_len = (gram_count / 10 + 1).min(gram_count);
            for &gram in &grams[..prefix_len] {
                prefix_entries.push((gram, index as u32));
            }
            file_gram_info[index].push(FileGramInfo {
                gram_count,
                small_text: None,
            });
        }
    }

    let pair_slots = count * count;
    let mut seen_pairs = vec![0u64; (pair_slots + 63) / 64];
    let mut candidates: Vec<(usize, usize)> = Vec::new();

    prefix_entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut position = 0usize;
    while position < prefix_entries.len() {
        let mut end = position + 1;
        while end < prefix_entries.len() && prefix_entries[end].0 == prefix_entries[position].0 {
            end += 1;
        }
        if end - position >= 2 {
            let mut members: Vec<usize> = prefix_entries[position..end]
                .iter()
                .map(|entry| entry.1 as usize)
                .collect();
            members.sort_unstable();
            members.dedup();
            for left_pos in 0..members.len() {
                for right_pos in (left_pos + 1)..members.len() {
                    mark_candidate(
                        members[left_pos],
                        members[right_pos],
                        count,
                        &mut seen_pairs,
                        &mut candidates,
                    );
                }
            }
        }
        position = end;
    }
    drop(prefix_entries);

    small_entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut position = 0usize;
    while position < small_entries.len() {
        let mut end = position + 1;
        while end < small_entries.len() && small_entries[end].0 == small_entries[position].0 {
            end += 1;
        }
        if end - position >= 2 {
            let mut members: Vec<usize> = small_entries[position..end]
                .iter()
                .map(|entry| entry.1 as usize)
                .collect();
            members.sort_unstable();
            members.dedup();
            for left_pos in 0..members.len() {
                for right_pos in (left_pos + 1)..members.len() {
                    mark_candidate(
                        members[left_pos],
                        members[right_pos],
                        count,
                        &mut seen_pairs,
                        &mut candidates,
                    );
                }
            }
        }
        position = end;
    }
    drop(small_entries);
    drop(seen_pairs);

    let mut prepared_cache: Vec<Option<PreparedSubmission<'a>>> =
        (0..count).map(|_| None).collect();
    for (left, right) in candidates {
        if uf.find(left) == uf.find(right) {
            continue;
        }
        if !near_duplicate_prefilter(&file_gram_info[left], &file_gram_info[right]) {
            continue;
        }
        if near_duplicate_verified(run, &mut prepared_cache, left, right) {
            uf.union(left, right);
            has_edge[left] = true;
            has_edge[right] = true;
        }
    }
    drop(prepared_cache);
    drop(file_gram_info);

    let mut root_of = vec![0usize; count];
    for index in 0..count {
        root_of[index] = uf.find(index);
    }
    Ok((root_of, has_edge))
}

fn mark_candidate(
    left: usize,
    right: usize,
    count: usize,
    seen_pairs: &mut [u64],
    candidates: &mut Vec<(usize, usize)>,
) {
    if left == right || count == 0 {
        return;
    }
    let (lo, hi) = ordered_pair(left, right);
    let bit = lo * count + hi;
    let word = bit / 64;
    let mask = 1u64 << (bit % 64);
    if seen_pairs[word] & mask == 0 {
        seen_pairs[word] |= mask;
        candidates.push((lo, hi));
    }
}

fn near_duplicate_prefilter(left: &[FileGramInfo], right: &[FileGramInfo]) -> bool {
    for left_file in left {
        for right_file in right {
            match (&left_file.small_text, &right_file.small_text) {
                (Some(left_text), Some(right_text)) => {
                    if left_text == right_text {
                        return true;
                    }
                }
                (None, None) => {
                    if left_file.gram_count > 0 && right_file.gram_count > 0 {
                        let smaller = left_file.gram_count.min(right_file.gram_count);
                        let larger = left_file.gram_count.max(right_file.gram_count);
                        if smaller.saturating_mul(10) >= larger.saturating_mul(9) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    false
}

fn near_duplicate_verified<'a>(
    run: &'a PreparedRun,
    cache: &mut [Option<PreparedSubmission<'a>>],
    left: usize,
    right: usize,
) -> bool {
    let (lo, hi) = ordered_pair(left, right);
    let (left_cache, right_cache) = cache.split_at_mut(hi);
    let left_entry = &mut left_cache[lo];
    if left_entry.is_none() {
        *left_entry = Some(PreparedSubmission::new(&run.submissions()[lo]));
    }
    let left_prepared = left_entry.as_ref().expect("left prepared submission");
    let right_entry = &mut right_cache[0];
    if right_entry.is_none() {
        *right_entry = Some(PreparedSubmission::new(&run.submissions()[hi]));
    }
    let right_prepared = right_entry.as_ref().expect("right prepared submission");
    lexical::is_near_duplicate(left_prepared, right_prepared)
}

fn assess_contamination(
    run: &PreparedRun,
    index_by_id: &BTreeMap<&str, usize>,
    observations: &[PairObservation],
) -> Result<ContaminationDiagnostics, DetectionError> {
    let submissions = run.submissions();
    let submission_count = submissions.len();
    let mut uf = UnionFind::new(submission_count);
    let mut evaluated_or_partial_pair_count = 0usize;
    let mut lexical_half_or_more_pair_count = 0usize;
    let mut strong_edges: Vec<(usize, usize)> = Vec::new();
    let mut span_submissions: BTreeMap<SpanFingerprint, BTreeSet<usize>> = BTreeMap::new();

    for observation in observations {
        if !matches!(
            observation.status,
            PairStatus::Evaluated | PairStatus::Partial
        ) {
            continue;
        }
        let (left, right) = resolve_observation_pair(observation, index_by_id)?;
        let (left, right) = ordered_pair(left, right);
        evaluated_or_partial_pair_count += 1;
        if observation.max_char5_at_least_half {
            lexical_half_or_more_pair_count += 1;
            uf.union(left, right);
            strong_edges.push((left, right));
        }
        let mut per_observation: BTreeSet<SpanFingerprint> = BTreeSet::new();
        for fingerprint in &observation.span_fingerprints {
            if fingerprint.scalar_length() >= DOMINANT_SPAN_MIN_SCALARS {
                per_observation.insert(fingerprint.clone());
            }
        }
        for fingerprint in per_observation {
            let members = span_submissions.entry(fingerprint).or_default();
            members.insert(left);
            members.insert(right);
        }
    }

    let mut root_of = vec![0usize; submission_count];
    for index in 0..submission_count {
        root_of[index] = uf.find(index);
    }
    let mut members_by_root = vec![0usize; submission_count];
    for &root in &root_of {
        members_by_root[root] += 1;
    }
    let mut edges_by_root = vec![0usize; submission_count];
    for &(left, right) in &strong_edges {
        let root = root_of[left];
        debug_assert_eq!(root, root_of[right]);
        edges_by_root[root] += 1;
    }

    let mut strong_edge_component_count = 0usize;
    let mut possible_common_source_component_count = 0usize;
    let mut possible_common_source_submission_count = 0usize;
    for root in 0..submission_count {
        let edge_count = edges_by_root[root];
        if edge_count == 0 {
            continue;
        }
        strong_edge_component_count += 1;
        let member_count = members_by_root[root];
        if member_count < POSSIBLE_COMMON_SOURCE_MIN_SUBMISSIONS {
            continue;
        }
        let possible_edges = member_count * (member_count - 1) / 2;
        // density >= 0.8 exact: 5 * edges >= 4 * possible_edges.
        if edge_count.saturating_mul(5) >= possible_edges.saturating_mul(4) {
            possible_common_source_component_count += 1;
            possible_common_source_submission_count += member_count;
        }
    }

    let strong_component_triggered = submission_count > 0
        && possible_common_source_submission_count.saturating_mul(2) >= submission_count;
    let lexical_pair_triggered = evaluated_or_partial_pair_count > 0
        && lexical_half_or_more_pair_count.saturating_mul(2) >= evaluated_or_partial_pair_count;

    let dominant: Vec<(SpanFingerprint, BTreeSet<usize>)> = span_submissions
        .into_iter()
        .filter(|(_, members)| members.len().saturating_mul(2) >= submission_count)
        .collect();
    let dominant_span_triggered = !dominant.is_empty();
    let coverage = dominant_template_coverage(run, &dominant);
    let dominant_spans_template_covered =
        !dominant.is_empty() && coverage.iter().all(|covered| *covered);
    let dominant_spans: Vec<DominantSpanDiagnostic> = dominant
        .iter()
        .enumerate()
        .map(|(index, (fingerprint, members))| DominantSpanDiagnostic {
            fingerprint: fingerprint.clone(),
            submission_count: members.len(),
            template_covered: coverage[index],
        })
        .collect();

    let contaminated =
        strong_component_triggered || lexical_pair_triggered || dominant_span_triggered;
    let fallback_kind = if contaminated {
        Some(if dominant_spans_template_covered {
            BaselineKind::TemplateAware
        } else {
            BaselineKind::PooledPrior
        })
    } else {
        None
    };
    let warning = if contaminated {
        Some(if dominant_spans_template_covered {
            WARNING_TEMPLATE_AWARE.to_owned()
        } else {
            WARNING_POOLED_PRIOR.to_owned()
        })
    } else {
        None
    };

    Ok(ContaminationDiagnostics {
        contaminated,
        strong_component_triggered,
        lexical_pair_triggered,
        dominant_span_triggered,
        in_scope_submission_count: submission_count,
        strong_edge_component_count,
        possible_common_source_component_count,
        possible_common_source_submission_count,
        evaluated_or_partial_pair_count,
        lexical_half_or_more_pair_count,
        dominant_spans,
        dominant_spans_template_covered,
        fallback_kind,
        warning,
    })
}

fn dominant_template_coverage(
    run: &PreparedRun,
    dominant: &[(SpanFingerprint, BTreeSet<usize>)],
) -> Vec<bool> {
    let mut coverage = vec![false; dominant.len()];
    if dominant.is_empty() {
        return coverage;
    }

    // Group dominant fingerprints by scalar length and rolling hash so source
    // files can be scanned once per length with exact SHA-256 confirmation.
    let mut targets_by_length: BTreeMap<usize, BTreeMap<u64, Vec<usize>>> = BTreeMap::new();
    for (index, (fingerprint, _)) in dominant.iter().enumerate() {
        targets_by_length
            .entry(fingerprint.scalar_length())
            .or_default()
            .entry(fingerprint.rolling_hash)
            .or_default()
            .push(index);
    }

    let scope = run.scope();
    let mut covered_cohorts: Vec<BTreeSet<String>> = vec![BTreeSet::new(); dominant.len()];
    for source in run.sources() {
        if source.assignment_id() != scope.assignment_id {
            continue;
        }
        if !scope
            .included_cohort_ids
            .iter()
            .any(|cohort_id| cohort_id == source.cohort_id())
        {
            continue;
        }
        for file in source.files() {
            let view = NormalizedView::new(file.text());
            let chars: Vec<char> = view
                .text()
                .chars()
                .filter(|scalar| !scalar.is_whitespace())
                .collect();
            for (&length, rolling_targets) in &targets_by_length {
                if chars.len() < length {
                    continue;
                }
                let power = rolling_base_power(length - 1);
                let last_start = chars.len() - length;
                let mut rolling = rolling_hash_slice(&chars[..length]);
                for start in 0..=last_start {
                    if let Some(indices) = rolling_targets.get(&rolling) {
                        let window: String = chars[start..start + length].iter().collect();
                        let digest = hash_span_sequence(&window);
                        for &index in indices {
                            if digest == dominant[index].0.sequence_sha256 {
                                covered_cohorts[index].insert(source.cohort_id().to_owned());
                            }
                        }
                    }
                    if start < last_start {
                        let outgoing = (chars[start] as u64).wrapping_add(1);
                        let incoming = (chars[start + length] as u64).wrapping_add(1);
                        rolling = rolling.wrapping_sub(outgoing.wrapping_mul(power));
                        rolling = rolling.wrapping_mul(ROLLING_BASE).wrapping_add(incoming);
                    }
                }
            }
        }
    }

    for (index, (_, members)) in dominant.iter().enumerate() {
        coverage[index] = members.iter().all(|&submission_index| {
            let cohort_id = run.submissions()[submission_index].cohort_id();
            covered_cohorts[index].contains(cohort_id)
        });
    }
    coverage
}
