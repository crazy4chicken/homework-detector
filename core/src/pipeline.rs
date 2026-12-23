//! Offline typed pipeline composing the frozen v1 core engine with an optional
//! model boundary, baselines, navigational groups, evidence validation,
//! calibration/threshold policy, coverage, replay provenance, and native typed
//! handoff.
//!
//! The pipeline is deterministic and offline. It never treats an
//! unavailable scoring signal as zero: missing required features stay absent
//! and prevent any model score or model risk claim. With no model boundary the
//! run is pure lexical and emits raw similarity, baselines, groups, and
//! validated evidence without any score or risk claim.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;

use sha2::{Digest, Sha256 as Hasher};

use crate::baseline::{
    self, BaselineAnalyzer, FocalPair, LengthBucket, PairObservation as BaselinePairObservation,
    PeerMeasurementPolicy, SubmissionModality,
};
use crate::cache::{
    CacheIdentity, EmbeddedVectors, EmbeddingCache, EmbeddingCacheKey, PreprocessedFile,
    PreprocessingCache, PreprocessingCacheKey,
};
use crate::coverage::{
    CoverageLedger, ExhaustiveRecallReference, PairCoverageObservation, PairStatus,
    eligible_pair_ids,
};
use crate::detection::{
    AuditAction, AuditRecord, DetectionEngine, DetectionError, GroupSummary, PairRecord,
    RunArtifact,
};
use crate::evidence::{EvidenceSpanPair, Side, validate_evidence_batch};
use crate::groups::{PairObservation as GroupPairObservation, analyze_groups};
use crate::input::{CandidateSignal, DetectionScope, Exclusion, RunInput, RunManifest};
use crate::lexical::{LexicalMatch, PreparedFile, PreparedSubmission, compare_prepared};
use crate::model::{
    Chunk, ModelBoundary, ModelError, ModelIdentity, is_resolved_runtime_device,
};
use crate::pairs;
use crate::policy::{
    ArtifactProvenance, CalibrationInput, CalibrationStratum, FeatureEvaluation,
    FeatureObservations, RankingObservation, RiskPolicyOutcome, RiskPolicyRequest,
    ScorerFeatureCompatibility, ThresholdPolicyInput, apply_risk_policy, build_v1_features,
    rank_observations, validate_calibration_binding, validate_threshold_policy_binding,
};
use crate::prepare::{PreparedRun, SnapshotSubmission};
use crate::replay::{
    AnalysisContextProvenance, EffectiveAnalysisContext, LoadedArtifact, LoadedArtifactRole,
    ReplayComparison, ReplayMismatch, ReplayMismatchClass, ReplayProvenance, ReplayRunInput,
    compare_run_artifacts, f64_within_tolerance, optional_f64_within_tolerance,
};
use crate::risk::{AlternativeExplanation, CohortRelative, ExplanationStatus, RawSimilarity};
use crate::{ComparisonMode, Id, MediaType, Sha256, VersionRef, VersionedComponent};

#[cfg(feature = "python")]
use crate::embedding::{EmbeddedModel, EncoderSpec};

/// Deterministic actor recorded on pipeline audit entries (no user identity).
pub const PIPELINE_AUDIT_ACTOR: &str = "core-pipeline";
/// Deterministic offline audit timestamp; the pipeline never reads a clock.
pub const PIPELINE_AUDIT_TIMESTAMP: &str = "1970-01-01T00:00:00Z";

const COMPONENT_ID_DOMAIN: &[u8] = b"homework-detector/component-id/v1";

/// Configuration for one offline pipeline run. The exact validated manifest
/// associated with the prepared run is required because `PreparedRun` does not
/// retain the full manifest.
#[derive(Clone)]
pub struct PipelineOptions<'a> {
    pub manifest: &'a RunManifest,
    pub model: Option<&'a dyn ModelBoundary>,
    pub scorer_compatibility: ScorerFeatureCompatibility,
    pub calibration: CalibrationInput<'a>,
    pub threshold_policy: ThresholdPolicyInput<'a>,
    pub loaded_artifacts: &'a [LoadedArtifact],
    pub recall_reference: Option<&'a ExhaustiveRecallReference>,
}

impl<'a> PipelineOptions<'a> {
    /// Pure lexical options: no model, no scorer, no calibration/threshold
    /// artifacts, and no loaded artifacts.
    pub fn lexical_only(manifest: &'a RunManifest) -> Self {
        Self {
            manifest,
            model: None,
            scorer_compatibility: ScorerFeatureCompatibility::incompatible(),
            calibration: CalibrationInput::Absent,
            threshold_policy: ThresholdPolicyInput::Absent,
            loaded_artifacts: &[],
            recall_reference: None,
        }
    }

    /// Attach a model boundary and its scorer compatibility record.
    pub fn with_model(
        mut self,
        model: &'a dyn ModelBoundary,
        scorer_compatibility: ScorerFeatureCompatibility,
    ) -> Self {
        self.model = Some(model);
        self.scorer_compatibility = scorer_compatibility;
        self
    }

    /// Attach an encoder-only model boundary: cosine signals are computed
    /// through the real encoder, but no model score or model risk is produced.
    pub fn with_encoder_only(mut self, model: &'a dyn ModelBoundary) -> Self {
        self.model = Some(model);
        self.scorer_compatibility = ScorerFeatureCompatibility::incompatible();
        self
    }

    pub fn with_calibration(mut self, calibration: CalibrationInput<'a>) -> Self {
        self.calibration = calibration;
        self
    }

    pub fn with_threshold_policy(mut self, threshold_policy: ThresholdPolicyInput<'a>) -> Self {
        self.threshold_policy = threshold_policy;
        self
    }

    pub fn with_loaded_artifacts(mut self, loaded_artifacts: &'a [LoadedArtifact]) -> Self {
        self.loaded_artifacts = loaded_artifacts;
        self
    }

    pub fn with_recall_reference(
        mut self,
        recall_reference: &'a ExhaustiveRecallReference,
    ) -> Self {
        self.recall_reference = Some(recall_reference);
        self
    }
}

/// Bind a caller-supplied exhaustive recall reference to the prepared run.
///
/// Rejects duplicate or empty pair identifiers and pair identifiers that are
/// not eligible pairs of `prepared`. An explicit empty reference is preserved
/// as `Some` with an empty canonical `pair_ids` list; no reference is `None`.
/// Pair identifiers are stored in canonical sorted order so exact set identity
/// is comparable without depending on caller ordering.
pub fn bind_recall_reference(
    prepared: &PreparedRun,
    reference: Option<&ExhaustiveRecallReference>,
) -> Result<Option<RecallReferenceBinding>, DetectionError> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut canonical: Vec<Id> = Vec::with_capacity(reference.reference_pair_ids.len());
    for pair_id in &reference.reference_pair_ids {
        if pair_id.is_empty() || !seen.insert(pair_id.as_str()) {
            return Err(pipeline_error(
                "recall_reference_invalid",
                "recall reference pair identifiers must be non-empty and unique",
            ));
        }
        canonical.push(pair_id.clone());
    }
    let mut remaining = seen;
    for eligible in eligible_pair_ids(prepared) {
        remaining.remove(eligible.as_str());
    }
    if !remaining.is_empty() {
        return Err(pipeline_error(
            "recall_reference_invalid",
            "recall reference contains pair identifiers outside the prepared run",
        ));
    }
    canonical.sort_unstable();
    let input_snapshot_sha256 = reference.input_snapshot_sha256.clone();
    let scope = reference.scope.clone();
    let reference_label = reference.reference.clone();
    let binding_sha256 = recall_reference_binding_sha256(
        &input_snapshot_sha256,
        &scope,
        &reference_label,
        &canonical,
    );
    Ok(Some(RecallReferenceBinding {
        input_snapshot_sha256,
        scope,
        reference: reference_label,
        pair_ids: canonical,
        binding_sha256,
    }))
}

/// Verified snapshot/context provenance plus the bound replay provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineProvenance {
    pub input_snapshot_sha256: Sha256,
    pub analysis_context: AnalysisContextProvenance,
    pub replay_provenance: Option<ReplayProvenance>,
}

impl PipelineProvenance {
    pub fn replay(&self) -> Option<&ReplayProvenance> {
        self.replay_provenance.as_ref()
    }
}

/// Per-pair scoring handoff context. Feature observations preserve unavailable
/// signals as `None`; a raw score exists only when a compatible scorer ran.
#[derive(Clone, Debug, PartialEq)]
pub struct PairHandoff {
    pub pair_id: Id,
    pub feature_observations: FeatureObservations,
    pub feature_evaluation: FeatureEvaluation,
    pub raw_score: Option<f64>,
    pub left_component_id: Id,
    pub right_component_id: Id,
}

/// Companion leakage-component identifier for one in-scope submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionComponent {
    pub submission_id: Id,
    pub component_id: Id,
}

/// Frozen exact membership and identity of a caller-supplied exhaustive recall
/// reference. `None` on [`PipelineHandoff`] means no reference was supplied;
/// `Some` with empty `pair_ids` is an explicit empty reference, distinct from
/// unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecallReferenceBinding {
    pub input_snapshot_sha256: Sha256,
    pub scope: DetectionScope,
    pub reference: String,
    /// Canonical sorted unique eligible reference pair identifiers.
    pub pair_ids: Vec<Id>,
    /// Deterministic SHA-256 over snapshot, scope, label, and canonical pair IDs.
    pub binding_sha256: Sha256,
}

impl RecallReferenceBinding {
    pub fn pair_count(&self) -> usize {
        self.pair_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pair_ids.is_empty()
    }

    pub fn compute_sha256(&self) -> Sha256 {
        recall_reference_binding_sha256(
            &self.input_snapshot_sha256,
            &self.scope,
            &self.reference,
            &self.pair_ids,
        )
    }

    pub fn verify_sha256(&self) -> bool {
        self.binding_sha256 == self.compute_sha256()
    }
}

fn update_binding_part(hasher: &mut Hasher, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn recall_reference_binding_sha256(
    input_snapshot_sha256: &str,
    scope: &DetectionScope,
    reference: &str,
    pair_ids: &[Id],
) -> Sha256 {
    let mut hasher = Hasher::new();
    update_binding_part(
        &mut hasher,
        b"homework-detector/recall-reference-binding/v1",
    );
    update_binding_part(&mut hasher, input_snapshot_sha256.as_bytes());
    update_binding_part(&mut hasher, scope.cohort_id.as_bytes());
    update_binding_part(&mut hasher, scope.assignment_id.as_bytes());
    hasher.update((scope.included_cohort_ids.len() as u64).to_be_bytes());
    for cohort_id in &scope.included_cohort_ids {
        update_binding_part(&mut hasher, cohort_id.as_bytes());
    }
    match &scope.cross_cohort_authorization_id {
        Some(identifier) => {
            hasher.update([1u8]);
            update_binding_part(&mut hasher, identifier.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    update_binding_part(&mut hasher, reference.as_bytes());
    hasher.update((pair_ids.len() as u64).to_be_bytes());
    for pair_id in pair_ids {
        update_binding_part(&mut hasher, pair_id.as_bytes());
    }
    lowercase_hex(hasher.finalize().as_slice())
}

/// Frozen typed in-memory handoff for downstream server and evaluation joins.
#[derive(Clone, Debug, PartialEq)]
pub struct PipelineHandoff {
    pub input_snapshot_sha256: Sha256,
    pub analysis_context: AnalysisContextProvenance,
    pub loaded_artifacts: Vec<LoadedArtifact>,
    pub replay_provenance: Option<ReplayProvenance>,
    pub manifest: RunManifest,
    pub pipeline_version: String,
    pub handoff_version: String,
    pub scope: DetectionScope,
    pub mode: ComparisonMode,
    pub coverage: CoverageLedger,
    pub pairs: Vec<PairRecord>,
    pub pair_handoffs: Vec<PairHandoff>,
    pub groups: Vec<GroupSummary>,
    pub exclusions: Vec<Exclusion>,
    pub audit_log: Vec<AuditRecord>,
    pub exhaustive_reference_pair_ids: Option<Vec<Id>>,
    pub recall_reference_binding: Option<RecallReferenceBinding>,
    pub components: Vec<SubmissionComponent>,
}

/// Complete offline pipeline output.
#[derive(Clone, Debug, PartialEq)]
pub struct PipelineOutput {
    pub artifact: RunArtifact,
    pub handoff: PipelineHandoff,
    pub provenance: PipelineProvenance,
    pub loaded_artifacts: Vec<LoadedArtifact>,
}

impl PipelineOutput {
    /// Build a replay-comparison input when replay provenance is present.
    pub fn replay_run_input<'a>(&'a self, prepared: &'a PreparedRun) -> Option<ReplayRunInput<'a>> {
        let provenance = self.provenance.replay_provenance.as_ref()?;
        Some(ReplayRunInput::new(
            prepared,
            &self.artifact,
            provenance,
            &self.loaded_artifacts,
        ))
    }
}

/// Compare two pipeline outputs through the replay provenance gate.
pub fn compare_pipeline_outputs(
    left_prepared: &PreparedRun,
    left: &PipelineOutput,
    right_prepared: &PreparedRun,
    right: &PipelineOutput,
) -> Result<ReplayComparison, DetectionError> {
    let left_provenance = left
        .provenance
        .replay_provenance
        .as_ref()
        .ok_or_else(replay_provenance_unavailable)?;
    let right_provenance = right
        .provenance
        .replay_provenance
        .as_ref()
        .ok_or_else(replay_provenance_unavailable)?;
    let left_input = ReplayRunInput::new(
        left_prepared,
        &left.artifact,
        left_provenance,
        &left.loaded_artifacts,
    );
    let right_input = ReplayRunInput::new(
        right_prepared,
        &right.artifact,
        right_provenance,
        &right.loaded_artifacts,
    );
    let mut comparison = compare_run_artifacts(left_input, right_input)?;
    compare_pipeline_handoffs(left, right, &mut comparison);
    Ok(comparison)
}

fn compare_pipeline_handoffs(
    left: &PipelineOutput,
    right: &PipelineOutput,
    comparison: &mut ReplayComparison,
) {
    let metadata_matches = left.handoff.input_snapshot_sha256
        == right.handoff.input_snapshot_sha256
        && left.handoff.input_snapshot_sha256 == left.provenance.input_snapshot_sha256
        && left.handoff.input_snapshot_sha256 == right.provenance.input_snapshot_sha256
        && left.handoff.analysis_context == right.handoff.analysis_context
        && left.handoff.analysis_context == left.provenance.analysis_context
        && left.handoff.analysis_context == right.provenance.analysis_context
        && left.handoff.loaded_artifacts == right.handoff.loaded_artifacts
        && left.handoff.loaded_artifacts == left.loaded_artifacts
        && left.handoff.loaded_artifacts == right.loaded_artifacts
        && left.handoff.pipeline_version == right.handoff.pipeline_version
        && left.handoff.handoff_version == right.handoff.handoff_version
        && left.handoff.scope == right.handoff.scope
        && left.handoff.mode == right.handoff.mode
        && left.handoff.exhaustive_reference_pair_ids
            == right.handoff.exhaustive_reference_pair_ids
        && left.handoff.recall_reference_binding == right.handoff.recall_reference_binding
        && left.handoff.replay_provenance == right.handoff.replay_provenance
        && left.handoff.replay_provenance.as_ref() == left.provenance.replay_provenance.as_ref()
        && right.handoff.replay_provenance.as_ref() == right.provenance.replay_provenance.as_ref()
        && left
            .handoff
            .replay_provenance
            .as_ref()
            .and_then(|provenance| provenance.runtime.as_deref())
            == right
                .handoff
                .replay_provenance
                .as_ref()
                .and_then(|provenance| provenance.runtime.as_deref());
    if !metadata_matches {
        comparison.handoff_metadata_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::HandoffMetadata,
            "pipeline handoff metadata or runtime identity differs",
        ));
    }

    let components_match =
        component_mappings_match(&left.handoff.components, &right.handoff.components);
    if !components_match {
        comparison.handoff_components_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::HandoffComponents,
            "pipeline handoff components differ",
        ));
    }

    let (left_handoffs, left_duplicate) = pair_handoff_index(&left.handoff.pair_handoffs);
    let (right_handoffs, right_duplicate) = pair_handoff_index(&right.handoff.pair_handoffs);
    let mut pair_handoffs_match =
        !left_duplicate && !right_duplicate && left_handoffs.len() == right_handoffs.len();
    for (pair_id, left_handoff) in &left_handoffs {
        let matches = right_handoffs
            .get(*pair_id)
            .is_some_and(|right_handoff| pair_handoff_fields_match(*left_handoff, *right_handoff));
        if !matches {
            pair_handoffs_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairHandoff,
                *pair_id,
                "pair handoff fields differ",
            ));
        }
    }
    for pair_id in right_handoffs.keys() {
        if !left_handoffs.contains_key(*pair_id) {
            pair_handoffs_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairHandoff,
                *pair_id,
                "pair handoff is missing on the left",
            ));
        }
    }
    if left_duplicate || right_duplicate {
        pair_handoffs_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::PairHandoff,
            "duplicate pair handoff identifiers",
        ));
    }
    if !pair_handoffs_match {
        comparison.pair_handoffs_match = false;
    }
    let finalized = (*comparison).clone().finalize();
    *comparison = finalized;
}

fn component_mappings_match(left: &[SubmissionComponent], right: &[SubmissionComponent]) -> bool {
    if left.len() != right.len() || !components_are_valid(left) || !components_are_valid(right) {
        return false;
    }
    let left_index: BTreeMap<&str, &str> = left
        .iter()
        .map(|component| {
            (
                component.submission_id.as_str(),
                component.component_id.as_str(),
            )
        })
        .collect();
    let right_index: BTreeMap<&str, &str> = right
        .iter()
        .map(|component| {
            (
                component.submission_id.as_str(),
                component.component_id.as_str(),
            )
        })
        .collect();
    left_index == right_index
}

fn components_are_valid(components: &[SubmissionComponent]) -> bool {
    let mut submission_ids = BTreeSet::new();
    components.iter().all(|component| {
        !component.submission_id.is_empty()
            && !component.component_id.is_empty()
            && submission_ids.insert(component.submission_id.as_str())
    })
}

fn pair_handoff_index(handoffs: &[PairHandoff]) -> (BTreeMap<&str, &PairHandoff>, bool) {
    let mut index = BTreeMap::new();
    let mut duplicate = false;
    for handoff in handoffs {
        if index.insert(handoff.pair_id.as_str(), handoff).is_some() {
            duplicate = true;
        }
    }
    (index, duplicate)
}

fn pair_handoff_fields_match(left: &PairHandoff, right: &PairHandoff) -> bool {
    left.pair_id == right.pair_id
        && left.left_component_id == right.left_component_id
        && left.right_component_id == right.right_component_id
        && optional_f64_within_tolerance(
            left.feature_observations.bilateral_min_coverage,
            right.feature_observations.bilateral_min_coverage,
        )
        && optional_f64_within_tolerance(
            left.feature_observations.max_char5_jaccard,
            right.feature_observations.max_char5_jaccard,
        )
        && optional_f64_within_tolerance(
            left.feature_observations.max_cosine,
            right.feature_observations.max_cosine,
        )
        && optional_f64_within_tolerance(
            left.feature_observations.robust_cohort_anomaly,
            right.feature_observations.robust_cohort_anomaly,
        )
        && left.feature_evaluation.missing_required == right.feature_evaluation.missing_required
        && left.feature_evaluation.scorer_compatible == right.feature_evaluation.scorer_compatible
        && left.feature_evaluation.anomaly_flagged_unavailable
            == right.feature_evaluation.anomaly_flagged_unavailable
        && feature_maps_match(
            left.feature_evaluation.features.as_ref(),
            right.feature_evaluation.features.as_ref(),
        )
        && optional_f64_within_tolerance(left.raw_score, right.raw_score)
}

fn feature_maps_match(
    left: Option<&BTreeMap<String, f64>>,
    right: Option<&BTreeMap<String, f64>>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => {
            left.len() == right.len()
                && left.iter().zip(right.iter()).all(
                    |((left_name, left_value), (right_name, right_value))| {
                        left_name == right_name && f64_within_tolerance(*left_value, *right_value)
                    },
                )
        }
        _ => false,
    }
}

/// Detection-engine adapter over the offline pipeline. The supplied input is
/// validated and prepared before the lexical/model pipeline runs.
pub struct PipelineEngine<'a> {
    pub model: Option<&'a dyn ModelBoundary>,
    pub scorer_compatibility: ScorerFeatureCompatibility,
    pub calibration: CalibrationInput<'a>,
    pub threshold_policy: ThresholdPolicyInput<'a>,
    pub loaded_artifacts: &'a [LoadedArtifact],
    pub recall_reference: Option<&'a ExhaustiveRecallReference>,
}

impl PipelineEngine<'static> {
    pub fn lexical_only() -> Self {
        Self {
            model: None,
            scorer_compatibility: ScorerFeatureCompatibility::incompatible(),
            calibration: CalibrationInput::Absent,
            threshold_policy: ThresholdPolicyInput::Absent,
            loaded_artifacts: &[],
            recall_reference: None,
        }
    }
}

impl DetectionEngine for PipelineEngine<'_> {
    fn detect(&self, input: RunInput) -> Result<RunArtifact, DetectionError> {
        let manifest = input.manifest.clone();
        let prepared = input.prepare()?;
        let options = PipelineOptions {
            manifest: &manifest,
            model: self.model,
            scorer_compatibility: self.scorer_compatibility.clone(),
            calibration: self.calibration,
            threshold_policy: self.threshold_policy,
            loaded_artifacts: self.loaded_artifacts,
            recall_reference: self.recall_reference,
        };
        run_pipeline(&prepared, options).map(|output| output.artifact)
    }
}

struct PairData {
    left_index: usize,
    right_index: usize,
    lexical: LexicalMatch,
    matched_chunk_pairs: u64,
    max_cosine: Option<f64>,
    localized_match_strength: f64,
    evidence: Vec<EvidenceSpanPair>,
    explanations: Vec<AlternativeExplanation>,
    explanation_status: ExplanationStatus,
    cohort_relative: Option<CohortRelative>,
    robust_cohort_anomaly: Option<f64>,
    small_cohort_caveat: bool,
    feature_observations: FeatureObservations,
    feature_evaluation: Option<FeatureEvaluation>,
    raw_score: Option<f64>,
    risk_outcome: Option<RiskPolicyOutcome>,
    rank: Option<u64>,
}

/// Model artifacts and runtime identity verified from the loaded model boundary.
struct VerifiedModel {
    identity: ModelIdentity,
    encoder: LoadedArtifact,
    scorer: Option<LoadedArtifact>,
}

struct ChunkReference<'a> {
    chunk_id: &'a str,
    view_text: &'a str,
    view_range: Range<usize>,
    file_index: usize,
    raw_start: u64,
    raw_end: u64,
}

/// Run the complete offline pipeline over an immutable prepared run.
pub fn run_pipeline(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
) -> Result<PipelineOutput, DetectionError> {
    let manifest = options.manifest;
    let recall_reference_binding = bind_recall_reference(prepared, options.recall_reference)?;
    validate_calibration_binding(
        manifest.versions.calibration_version.as_deref(),
        options.calibration,
    )?;
    validate_threshold_policy_binding(
        manifest.versions.threshold_policy_version.as_str(),
        options.threshold_policy,
    )?;
    if *prepared.mode() == ComparisonMode::Candidate
        && prepared
            .candidate_policy()
            .is_some_and(|policy| policy.approximate_index.is_some())
    {
        return Err(pipeline_error(
            "unsupported_approximation",
            "approximate candidate indexes are not supported on the exact candidate path",
        ));
    }
    let verified_model = verified_model_artifacts(&options)?;
    let loaded_artifacts = effective_loaded_artifacts(&options, verified_model.as_ref())?;
    let mut replay_provenance =
        ReplayProvenance::from_prepared(prepared, manifest, &loaded_artifacts)?;
    if let Some(model) = verified_model.as_ref() {
        replay_provenance.bind_runtime(&model.identity.runtime)?;
    }
    let replay_provenance = Some(replay_provenance);
    let context = EffectiveAnalysisContext::from_prepared(prepared, manifest)?;
    let input_snapshot_sha256 = prepared.verify_input_snapshot_sha256()?;
    let analysis_context = context.provenance();
    let cache_identity = CacheIdentity::new(prepared.scope(), &analysis_context);
    let mut preprocessing_cache = PreprocessingCache::new();
    let mut embedding_cache = EmbeddingCache::new();

    let prepared_submissions = prepared.submissions();
    let mut submission_indices: HashMap<&str, usize> =
        HashMap::with_capacity(prepared_submissions.len());
    for (index, submission) in prepared_submissions.iter().enumerate() {
        submission_indices.insert(submission.submission_id(), index);
    }

    let lexical_submissions: Vec<PreparedSubmission<'_>> = prepared_submissions
        .iter()
        .map(PreparedSubmission::new)
        .collect();

    let embeddings: Option<Vec<Vec<Rc<Vec<f32>>>>> = match (options.model, verified_model.as_ref())
    {
        (Some(boundary), Some(model)) => Some(encode_prepared_submissions(
            boundary,
            manifest,
            &model.identity,
            &lexical_submissions,
            &cache_identity,
            &mut preprocessing_cache,
            &mut embedding_cache,
        )?),
        (None, _) => None,
        (Some(_), None) => {
            return Err(pipeline_error(
                "model_identity_invalid",
                "model boundary is missing verified model identity",
            ));
        }
    };

    let mut candidate_cosines: Option<BTreeMap<Id, f64>> = None;
    let retrieval_plan = match *prepared.mode() {
        ComparisonMode::Exhaustive => prepared.exhaustive_plan()?,
        ComparisonMode::Candidate => {
            let policy = prepared.candidate_policy().ok_or_else(|| {
                pipeline_error(
                    "incoherent_candidate_mode",
                    "candidate mode requires a candidate policy",
                )
            })?;
            if policy.signals.contains(&CandidateSignal::EncoderRetrieval) {
                let Some(embeddings_ref) = embeddings.as_ref() else {
                    return Err(pipeline_error(
                        "missing_encoder_model",
                        "enabled encoder retrieval signal requires a model boundary",
                    ));
                };
                let cosines = candidate_encoder_cosines(prepared, embeddings_ref)?;
                let plan = prepared.candidate_plan(policy, Some(&cosines))?;
                candidate_cosines = Some(cosines);
                plan
            } else {
                prepared.candidate_plan(policy, None)?
            }
        }
    };

    let pair_indices = planned_pair_indices(&retrieval_plan.pairs, &submission_indices)?;

    let coverage_observations: Vec<PairCoverageObservation> = retrieval_plan
        .pairs
        .iter()
        .map(|pair| {
            PairCoverageObservation::new(
                pair.pair_id.clone(),
                pair.status,
                pair.reason_codes.clone(),
            )
        })
        .collect();
    let candidate_policy = if *prepared.mode() == ComparisonMode::Candidate {
        prepared.candidate_policy()
    } else {
        None
    };
    let coverage = CoverageLedger::build(
        prepared,
        candidate_policy,
        &coverage_observations,
        options.recall_reference,
    )?;
    coverage.reconcile(
        prepared,
        candidate_policy,
        &coverage_observations,
        options.recall_reference,
    )?;

    let components = build_components(prepared, &lexical_submissions);

    let mut rejected_evidence_ids: Vec<Id> = Vec::new();
    let mut pair_data: Vec<Option<PairData>> = Vec::with_capacity(retrieval_plan.pairs.len());
    for (pair_spec, &(left_index, right_index)) in
        retrieval_plan.pairs.iter().zip(pair_indices.iter())
    {
        if !matches!(
            pair_spec.status,
            PairStatus::Evaluated | PairStatus::Partial
        ) {
            pair_data.push(None);
            continue;
        }
        let lexical = compare_prepared(
            &lexical_submissions[left_index],
            &lexical_submissions[right_index],
        )?;
        let (max_cosine, matched_chunk_pairs) = if let Some(embeddings_ref) = embeddings.as_ref() {
            let (computed_cosine, matched) = encoder_similarity_matches(
                &lexical_submissions[left_index],
                &lexical_submissions[right_index],
                &embeddings_ref[left_index],
                &embeddings_ref[right_index],
                lexical.matched_chunk_pairs,
            )?;
            let max_cosine = candidate_cosines
                .as_ref()
                .and_then(|cosines| cosines.get(&pair_spec.pair_id).copied())
                .or(computed_cosine);
            (max_cosine, matched)
        } else {
            (None, lexical.matched_chunk_pairs)
        };
        let localized_match_strength = if lexical.exact_match {
            1.0
        } else {
            match max_cosine {
                Some(cosine) => lexical
                    .max_char5_jaccard
                    .unwrap_or(0.0)
                    .max(cosine.max(0.0)),
                None => lexical.localized_match_strength,
            }
        };

        let left_submission = &prepared_submissions[left_index];
        let right_submission = &prepared_submissions[right_index];
        let candidates = lexical.evidence_span_pairs(&pair_spec.pair_id);
        let batch = validate_evidence_batch(
            &pair_spec.pair_id,
            left_submission,
            right_submission,
            candidates,
        );
        for rejection in &batch.rejected {
            rejected_evidence_ids.push(rejection.evidence_id.clone());
        }

        pair_data.push(Some(PairData {
            left_index,
            right_index,
            lexical,
            matched_chunk_pairs,
            max_cosine,
            localized_match_strength,
            evidence: batch.accepted,
            explanations: Vec::new(),
            explanation_status: ExplanationStatus::Unexplained,
            cohort_relative: None,
            robust_cohort_anomaly: None,
            small_cohort_caveat: false,
            feature_observations: empty_feature_observations(),
            feature_evaluation: None,
            raw_score: None,
            risk_outcome: None,
            rank: None,
        }));
    }

    let mut group_observations = Vec::new();
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter()) {
        if let Some(data) = slot {
            group_observations.push(GroupPairObservation {
                pair_id: &pair_spec.pair_id,
                left_submission_id: &pair_spec.left_submission_id,
                right_submission_id: &pair_spec.right_submission_id,
                status: pair_spec.status,
                max_char5_jaccard: data.lexical.max_char5_jaccard_ratio,
                evidence: &data.evidence,
            });
        }
    }
    let group_analysis = analyze_groups(prepared, &group_observations)?;
    drop(group_observations);
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter_mut()) {
        if let Some(data) = slot {
            let Some(explanation) = group_analysis.pair_explanation(&pair_spec.pair_id) else {
                return Err(pipeline_error(
                    "group_explanation_missing",
                    "evaluated pair is missing group explanation analysis",
                ));
            };
            data.evidence = explanation.evidence.clone();
            data.explanations = explanation.explanations.clone();
            data.explanation_status = explanation.explanation_status;
        }
    }

    let mut baseline_observations = Vec::new();
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter()) {
        let Some(data) = slot else {
            continue;
        };
        let left_submission = &prepared_submissions[data.left_index];
        let right_submission = &prepared_submissions[data.right_index];
        let mut observation = BaselinePairObservation::from_lexical_match(
            pair_spec.pair_id.clone(),
            pair_spec.status,
            left_submission,
            right_submission,
            &data.lexical,
        );
        observation.localized_match_strength = Some(data.localized_match_strength);
        baseline_observations.push(observation);
    }
    let baseline_analyzer = BaselineAnalyzer::new_with_policy(
        prepared,
        prepared.collaboration_groups(),
        &baseline_observations,
        PeerMeasurementPolicy::RequireObserved,
    )?;
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter_mut()) {
        let Some(data) = slot else {
            continue;
        };
        let evaluation = baseline_analyzer.evaluate_focal_pair(FocalPair::new(
            &pair_spec.left_submission_id,
            &pair_spec.right_submission_id,
            data.localized_match_strength,
        ))?;
        data.robust_cohort_anomaly = evaluation.relative.anomaly_score;
        data.small_cohort_caveat = evaluation.relative.baseline.small_cohort_caveat;
        data.cohort_relative = Some(evaluation.relative);
    }

    for slot in pair_data.iter_mut() {
        let Some(data) = slot else {
            continue;
        };
        let observations = FeatureObservations::from_lexical_match(
            &data.lexical,
            data.max_cosine,
            data.robust_cohort_anomaly,
        );
        let evaluation = build_v1_features(&observations, &options.scorer_compatibility)?;
        let raw_score = if data.explanation_status != ExplanationStatus::FullyExplained
            && evaluation.is_scorable()
        {
            let Some(boundary) = options.model else {
                return Err(pipeline_error(
                    "model_boundary_missing",
                    "a compatible scorer requires a model boundary",
                ));
            };
            let features = evaluation.features.as_ref().ok_or_else(|| {
                pipeline_error(
                    "invalid_feature_evaluation",
                    "scorable feature evaluation is missing features",
                )
            })?;
            let score = boundary.score(features).map_err(map_model_error)?;
            if !score.is_finite() {
                return Err(pipeline_error(
                    "non_finite_model_score",
                    "model scorer returned a non-finite raw score",
                ));
            }
            Some(score)
        } else {
            None
        };

        let left_submission = &prepared_submissions[data.left_index];
        let right_submission = &prepared_submissions[data.right_index];
        let stratum = calibration_stratum_for_pair(left_submission, right_submission);
        let outcome = apply_risk_policy(&RiskPolicyRequest {
            explanation_status: data.explanation_status,
            raw_score,
            stratum: &stratum,
            calibration_version: manifest.versions.calibration_version.as_deref(),
            calibration: options.calibration,
            threshold_policy_version: manifest.versions.threshold_policy_version.as_str(),
            threshold_policy: options.threshold_policy,
            small_cohort_caveat: data.small_cohort_caveat,
        })?;
        data.feature_observations = observations;
        data.feature_evaluation = Some(evaluation);
        data.raw_score = raw_score;
        data.risk_outcome = Some(outcome);
    }

    let mut ranking_observations = Vec::new();
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter()) {
        let Some(data) = slot else {
            continue;
        };
        let outcome = data.risk_outcome.as_ref().ok_or_else(|| {
            pipeline_error(
                "risk_policy_missing",
                "evaluated pair is missing risk policy outcome",
            )
        })?;
        ranking_observations.push(RankingObservation {
            pair_id: pair_spec.pair_id.clone(),
            scale: outcome.scale,
            risk_value: outcome.risk_value(),
            band: outcome.band().cloned(),
            localized_match_strength: data.localized_match_strength,
            bilateral_min_coverage: data.lexical.bilateral_min_coverage,
        });
    }
    let threshold_policy = options.threshold_policy.artifact();
    let ranked = rank_observations(&ranking_observations, threshold_policy)?;
    let mut rank_by_pair = BTreeMap::new();
    for entry in ranked {
        rank_by_pair.insert(entry.observation.pair_id, entry.rank);
    }
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.iter_mut()) {
        let Some(data) = slot else {
            continue;
        };
        let rank = rank_by_pair
            .get(&pair_spec.pair_id)
            .copied()
            .ok_or_else(|| {
                pipeline_error(
                    "ranking_invariant_error",
                    "evaluated pair is missing its review rank",
                )
            })?;
        data.rank = Some(rank);
    }

    let mut audit_log = Vec::new();
    let mut sequence = 0u64;
    let recorded_at = PIPELINE_AUDIT_TIMESTAMP.to_owned();
    let actor_id = PIPELINE_AUDIT_ACTOR.to_owned();
    sequence += 1;
    audit_log.push(AuditRecord {
        sequence,
        actor_id: actor_id.clone(),
        action: AuditAction::RunCreated,
        target_id: Some(manifest.run_id.clone()),
        recorded_at: recorded_at.clone(),
    });
    for evidence_id in &rejected_evidence_ids {
        sequence += 1;
        audit_log.push(AuditRecord {
            sequence,
            actor_id: actor_id.clone(),
            action: AuditAction::EvidenceRejected,
            target_id: Some(evidence_id.clone()),
            recorded_at: recorded_at.clone(),
        });
    }
    sequence += 1;
    audit_log.push(AuditRecord {
        sequence,
        actor_id,
        action: AuditAction::DetectionCompleted,
        target_id: Some(manifest.run_id.clone()),
        recorded_at,
    });

    let version_refs = build_version_refs(manifest, options.model.is_some(), &options);
    let default_feature_observations = empty_feature_observations();
    let default_feature_evaluation =
        build_v1_features(&default_feature_observations, &options.scorer_compatibility)?;
    let component_by_submission: BTreeMap<Id, Id> = components
        .iter()
        .map(|entry| (entry.submission_id.clone(), entry.component_id.clone()))
        .collect();

    let mut pairs = Vec::with_capacity(retrieval_plan.pairs.len());
    let mut pair_handoffs = Vec::with_capacity(retrieval_plan.pairs.len());
    for (pair_spec, slot) in retrieval_plan.pairs.iter().zip(pair_data.into_iter()) {
        let left_component_id = component_by_submission
            .get(&pair_spec.left_submission_id)
            .cloned()
            .ok_or_else(|| {
                pipeline_error(
                    "component_missing",
                    "pair submission is missing its leakage component identifier",
                )
            })?;
        let right_component_id = component_by_submission
            .get(&pair_spec.right_submission_id)
            .cloned()
            .ok_or_else(|| {
                pipeline_error(
                    "component_missing",
                    "pair submission is missing its leakage component identifier",
                )
            })?;
        match slot {
            Some(data) => {
                let PairData {
                    left_index: _,
                    right_index: _,
                    lexical,
                    matched_chunk_pairs,
                    max_cosine: _,
                    localized_match_strength,
                    evidence,
                    explanations,
                    explanation_status,
                    cohort_relative,
                    robust_cohort_anomaly: _,
                    small_cohort_caveat: _,
                    feature_observations,
                    feature_evaluation,
                    raw_score,
                    risk_outcome,
                    rank,
                } = data;
                let risk = risk_outcome
                    .as_ref()
                    .and_then(|outcome| outcome.assessment.clone());
                let feature_evaluation = feature_evaluation.ok_or_else(|| {
                    pipeline_error(
                        "feature_evaluation_missing",
                        "evaluated pair is missing its feature evaluation",
                    )
                })?;
                pairs.push(PairRecord {
                    pair_id: pair_spec.pair_id.clone(),
                    scope: prepared.scope().clone(),
                    mode: *prepared.mode(),
                    left_submission_id: pair_spec.left_submission_id.clone(),
                    right_submission_id: pair_spec.right_submission_id.clone(),
                    status: pair_spec.status,
                    rank,
                    tie_breaker: pair_spec.pair_id.clone(),
                    raw_similarity: Some(RawSimilarity {
                        localized_match_strength,
                        left_matched_coverage: lexical.left_matched_coverage,
                        right_matched_coverage: lexical.right_matched_coverage,
                        spatial_distribution: lexical.spatial_distribution,
                        matched_chunk_pairs,
                        exact_match: lexical.exact_match,
                    }),
                    cohort_relative,
                    risk,
                    explanations,
                    explanation_status,
                    evidence,
                    reason_codes: pair_spec.reason_codes.clone(),
                    versions: version_refs.clone(),
                });
                pair_handoffs.push(PairHandoff {
                    pair_id: pair_spec.pair_id.clone(),
                    feature_observations,
                    feature_evaluation,
                    raw_score,
                    left_component_id,
                    right_component_id,
                });
            }
            None => {
                pairs.push(PairRecord {
                    pair_id: pair_spec.pair_id.clone(),
                    scope: prepared.scope().clone(),
                    mode: *prepared.mode(),
                    left_submission_id: pair_spec.left_submission_id.clone(),
                    right_submission_id: pair_spec.right_submission_id.clone(),
                    status: pair_spec.status,
                    rank: None,
                    tie_breaker: pair_spec.pair_id.clone(),
                    raw_similarity: None,
                    cohort_relative: None,
                    risk: None,
                    explanations: Vec::new(),
                    explanation_status: ExplanationStatus::Unexplained,
                    evidence: Vec::new(),
                    reason_codes: pair_spec.reason_codes.clone(),
                    versions: version_refs.clone(),
                });
                pair_handoffs.push(PairHandoff {
                    pair_id: pair_spec.pair_id.clone(),
                    feature_observations: default_feature_observations,
                    feature_evaluation: default_feature_evaluation.clone(),
                    raw_score: None,
                    left_component_id,
                    right_component_id,
                });
            }
        }
    }

    let groups = group_analysis.groups;
    let exclusions = prepared.exclusions().to_vec();
    let exhaustive_reference_pair_ids = if *prepared.mode() == ComparisonMode::Exhaustive {
        Some(
            retrieval_plan
                .pairs
                .iter()
                .map(|pair| pair.pair_id.clone())
                .collect(),
        )
    } else {
        None
    };

    let artifact = RunArtifact {
        manifest: manifest.clone(),
        coverage: coverage.clone(),
        pairs: pairs.clone(),
        groups: groups.clone(),
        exclusions: exclusions.clone(),
        audit_log: audit_log.clone(),
    };
    let handoff = PipelineHandoff {
        input_snapshot_sha256: input_snapshot_sha256.clone(),
        analysis_context: analysis_context.clone(),
        loaded_artifacts: loaded_artifacts.clone(),
        replay_provenance: replay_provenance.clone(),
        manifest: manifest.clone(),
        pipeline_version: manifest.versions.pipeline_version.clone(),
        handoff_version: manifest.versions.handoff_version.clone(),
        scope: prepared.scope().clone(),
        mode: *prepared.mode(),
        coverage: coverage.clone(),
        pairs,
        pair_handoffs,
        groups,
        exclusions,
        audit_log,
        exhaustive_reference_pair_ids,
        recall_reference_binding,
        components,
    };
    let provenance = PipelineProvenance {
        input_snapshot_sha256,
        analysis_context,
        replay_provenance,
    };
    Ok(PipelineOutput {
        artifact,
        handoff,
        provenance,
        loaded_artifacts,
    })
}

/// Load the explicitly selected embedded encoder only (never a v1 scorer)
/// through the in-process CPython adapter and run the offline pipeline with its
/// real embedding cosines. No model score or model risk is produced.
#[cfg(feature = "python")]
pub fn run_pipeline_with_embedded_encoder(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    encoder: EncoderSpec,
    calibration: CalibrationInput<'_>,
    threshold_policy: ThresholdPolicyInput<'_>,
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<PipelineOutput, DetectionError> {
    let model = EmbeddedModel::load_encoder(encoder).map_err(map_model_error)?;
    let options = PipelineOptions {
        manifest,
        model: Some(&model),
        scorer_compatibility: ScorerFeatureCompatibility::incompatible(),
        calibration,
        threshold_policy,
        loaded_artifacts: &[],
        recall_reference,
    };
    run_pipeline(prepared, options)
}

/// Verified immutable content excerpt returned by the authorized content
/// resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedContent<'a> {
    pub file_id: &'a str,
    pub content_sha256: &'a str,
    pub start_byte: u64,
    pub end_byte: u64,
    pub text: &'a str,
}

/// Authorized in-memory content resolver over one prepared immutable snapshot.
pub struct AuthorizedContentResolver<'a> {
    prepared: &'a PreparedRun,
    pair_submissions: BTreeMap<Id, (usize, usize)>,
}

impl<'a> AuthorizedContentResolver<'a> {
    pub fn new(prepared: &'a PreparedRun) -> Self {
        let submissions = prepared.submissions();
        let scope_hasher = pairs::scope_hash_state(prepared.scope());
        let mut pair_submissions = BTreeMap::new();
        for left in 0..submissions.len() {
            for right in (left + 1)..submissions.len() {
                let left_id = submissions[left].submission_id();
                let right_id = submissions[right].submission_id();
                let pair_id = pairs::pair_id(&scope_hasher, left_id, right_id);
                let (left_index, right_index) = if left_id <= right_id {
                    (left, right)
                } else {
                    (right, left)
                };
                pair_submissions.insert(pair_id, (left_index, right_index));
            }
        }
        Self {
            prepared,
            pair_submissions,
        }
    }

    /// Resolve an authorized file or raw byte range for one canonical pair
    /// side. Rejects unknown pair identifiers, out-of-scope submissions, file
    /// hash mismatches, and invalid ranges with static errors.
    pub fn resolve_pair_file(
        &self,
        pair_id: &str,
        side: Side,
        file_id: &str,
        expected_content_sha256: &str,
        range: Option<Range<u64>>,
    ) -> Result<ResolvedContent<'a>, DetectionError> {
        let Some(&(left_index, right_index)) = self.pair_submissions.get(pair_id) else {
            return Err(pipeline_error(
                "content_not_authorized",
                "content request is outside the authorized run scope",
            ));
        };
        let prepared: &'a PreparedRun = self.prepared;
        let submission = prepared
            .submissions()
            .get(match side {
                Side::Left => left_index,
                Side::Right => right_index,
            })
            .ok_or_else(|| {
                pipeline_error(
                    "content_not_authorized",
                    "content request is outside the authorized run scope",
                )
            })?;
        resolve_submission_content(submission, file_id, expected_content_sha256, range)
    }

    /// Resolve an authorized file or raw byte range for one in-scope
    /// submission.
    pub fn resolve_submission_file(
        &self,
        submission_id: &str,
        file_id: &str,
        expected_content_sha256: &str,
        range: Option<Range<u64>>,
    ) -> Result<ResolvedContent<'a>, DetectionError> {
        let prepared: &'a PreparedRun = self.prepared;
        let Some(submission) = prepared
            .submissions()
            .iter()
            .find(|submission| submission.submission_id() == submission_id)
        else {
            return Err(pipeline_error(
                "content_not_authorized",
                "content request is outside the authorized run scope",
            ));
        };
        resolve_submission_content(submission, file_id, expected_content_sha256, range)
    }
}

fn resolve_submission_content<'a>(
    submission: &'a SnapshotSubmission,
    file_id: &str,
    expected_content_sha256: &str,
    range: Option<Range<u64>>,
) -> Result<ResolvedContent<'a>, DetectionError> {
    let Some(file) = submission
        .files()
        .iter()
        .find(|file| file.file_id() == file_id)
    else {
        return Err(pipeline_error(
            "content_file_not_found",
            "requested file is not present in the authorized snapshot",
        ));
    };
    if file.content_sha256() != expected_content_sha256 {
        return Err(pipeline_error(
            "content_hash_mismatch",
            "requested content hash does not match the authorized snapshot",
        ));
    }
    let total = file.decoded_byte_length() as u64;
    let (start_byte, end_byte) = match range {
        Some(range) => (range.start, range.end),
        None => (0, total),
    };
    if start_byte > end_byte || end_byte > total {
        return Err(pipeline_error(
            "content_range_invalid",
            "requested byte range is outside the immutable file",
        ));
    }
    let start = usize::try_from(start_byte).map_err(|_| {
        pipeline_error(
            "content_range_invalid",
            "requested byte range is outside the immutable file",
        )
    })?;
    let end = usize::try_from(end_byte).map_err(|_| {
        pipeline_error(
            "content_range_invalid",
            "requested byte range is outside the immutable file",
        )
    })?;
    let text = file.text();
    let Some(excerpt) = text.get(start..end) else {
        return Err(pipeline_error(
            "content_range_invalid",
            "requested byte range does not align to UTF-8 scalar boundaries",
        ));
    };
    Ok(ResolvedContent {
        file_id: file.file_id(),
        content_sha256: file.content_sha256(),
        start_byte,
        end_byte,
        text: excerpt,
    })
}

fn verified_model_artifacts(
    options: &PipelineOptions<'_>,
) -> Result<Option<VerifiedModel>, DetectionError> {
    let Some(boundary) = options.model else {
        if options.scorer_compatibility.is_compatible() {
            return Err(pipeline_error(
                "model_boundary_missing",
                "a compatible scorer requires a model boundary",
            ));
        }
        return Ok(None);
    };
    let identity = boundary.verified_identity();
    validate_model_identity(&identity, options.manifest)?;
    if options.scorer_compatibility.is_compatible()
        && (identity.scorer.is_none() || !identity.scorer_v1)
    {
        return Err(pipeline_error(
            "scorer_not_compatible",
            "a compatible scorer requires a verified v1 scorer artifact",
        ));
    }
    let encoder = LoadedArtifact {
        role: LoadedArtifactRole::Encoder,
        artifact_id: identity.encoder_id.clone(),
        artifact_sha256: identity.encoder_sha256.clone(),
        version: identity.encoder_version.clone(),
        preprocessing: identity.preprocessing.clone(),
        pooling: identity.pooling.clone(),
        device: identity.device.clone(),
    };
    let scorer = identity
        .scorer
        .as_ref()
        .map(|(id, sha, version)| LoadedArtifact {
            role: LoadedArtifactRole::Scorer,
            artifact_id: id.clone(),
            artifact_sha256: sha.clone(),
            version: version.clone(),
            preprocessing: None,
            pooling: None,
            device: None,
        });
    Ok(Some(VerifiedModel {
        identity,
        encoder,
        scorer,
    }))
}

fn validate_model_identity(
    identity: &ModelIdentity,
    manifest: &RunManifest,
) -> Result<(), DetectionError> {
    if identity.encoder_id.is_empty()
        || identity.encoder_version.is_empty()
        || !is_lowercase_sha256(&identity.encoder_sha256)
        || identity.runtime.trim().is_empty()
    {
        return Err(pipeline_error(
            "model_identity_invalid",
            "model identity is missing a verified encoder or runtime identity",
        ));
    }
    if identity.encoder_id != manifest.versions.encoder_artifact_id
        || identity.encoder_sha256 != manifest.versions.encoder_artifact_sha256
    {
        return Err(pipeline_error(
            "encoder_artifact_mismatch",
            "loaded encoder artifact does not match the version manifest",
        ));
    }
    match (&identity.preprocessing, &identity.pooling) {
        (Some(preprocessing), Some(pooling)) => {
            if preprocessing.is_empty() || pooling.is_empty() {
                return Err(pipeline_error(
                    "model_identity_invalid",
                    "loaded encoder preprocessing or pooling metadata is empty",
                ));
            }
        }
        (None, None) => {}
        _ => {
            return Err(pipeline_error(
                "model_identity_invalid",
                "loaded encoder preprocessing and pooling metadata must be declared together",
            ));
        }
    }
    if let Some(device) = &identity.device {
        if !is_resolved_runtime_device(device) {
            return Err(pipeline_error(
                "model_identity_invalid",
                "loaded encoder resolved runtime device is invalid",
            ));
        }
    }
    if let Some(model_revision) = &identity.model_revision {
        if model_revision.is_empty() {
            return Err(pipeline_error(
                "model_identity_invalid",
                "loaded encoder model revision is empty",
            ));
        }
        if model_revision != &manifest.versions.tokenizer_revision {
            return Err(pipeline_error(
                "tokenizer_revision_mismatch",
                "loaded pretrained encoder revision does not match the manifest tokenizer revision",
            ));
        }
        if identity.preprocessing.is_none() || identity.pooling.is_none() {
            return Err(pipeline_error(
                "model_identity_invalid",
                "pretrained encoder identity is missing preprocessing or pooling metadata",
            ));
        }
        if identity.device.is_none() {
            return Err(pipeline_error(
                "model_identity_invalid",
                "pretrained encoder identity is missing its resolved runtime device",
            ));
        }
    } else if identity.device.is_some() {
        return Err(pipeline_error(
            "model_identity_invalid",
            "non-pretrained encoder identity must not carry a pretrained runtime device",
        ));
    }
    match &identity.scorer {
        Some((id, sha, version)) => {
            if id.is_empty() || version.is_empty() || !is_lowercase_sha256(sha) {
                return Err(pipeline_error(
                    "model_identity_invalid",
                    "loaded scorer identity is malformed",
                ));
            }
        }
        None if identity.scorer_v1 => {
            return Err(pipeline_error(
                "model_identity_invalid",
                "scorer v1 assertion requires a loaded scorer identity",
            ));
        }
        None => {}
    }
    Ok(())
}

fn effective_loaded_artifacts(
    options: &PipelineOptions<'_>,
    verified_model: Option<&VerifiedModel>,
) -> Result<Vec<LoadedArtifact>, DetectionError> {
    let mut actual = Vec::new();
    if let Some(model) = verified_model {
        actual.push(model.encoder.clone());
        if let Some(scorer) = &model.scorer {
            actual.push(scorer.clone());
        }
    }
    if let CalibrationInput::Supplied { provenance, .. } = options.calibration {
        actual.push(artifact_from_provenance(
            LoadedArtifactRole::Calibration,
            provenance,
        ));
    }
    if let ThresholdPolicyInput::Supplied { provenance, .. } = options.threshold_policy {
        actual.push(artifact_from_provenance(
            LoadedArtifactRole::Threshold,
            provenance,
        ));
    }
    for supplied in options.loaded_artifacts {
        let Some(expected) = actual
            .iter()
            .find(|artifact| artifact.role == supplied.role)
        else {
            return Err(pipeline_error(
                "replay_artifact_mismatch",
                "declared loaded artifact is not part of the executed run",
            ));
        };
        if expected != supplied {
            return Err(pipeline_error(
                "replay_artifact_mismatch",
                "declared loaded artifact does not match the loaded identity",
            ));
        }
    }
    actual.sort_by_key(|artifact| artifact.role.rank());
    Ok(actual)
}

fn artifact_from_provenance(
    role: LoadedArtifactRole,
    provenance: &ArtifactProvenance,
) -> LoadedArtifact {
    LoadedArtifact {
        role,
        artifact_id: provenance.artifact_id.clone(),
        artifact_sha256: provenance.artifact_sha256.clone(),
        version: provenance.version.clone(),
        preprocessing: None,
        pooling: None,
        device: None,
    }
}

fn encoder_similarity_matches(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    left_vectors: &[Rc<Vec<f32>>],
    right_vectors: &[Rc<Vec<f32>>],
    lexical_matched_pairs: u64,
) -> Result<(Option<f64>, u64), DetectionError> {
    let left_references = submission_chunk_references(left);
    let right_references = submission_chunk_references(right);
    if left_references.len() != left_vectors.len() || right_references.len() != right_vectors.len()
    {
        return Err(pipeline_error(
            "encoder_embedding_count_mismatch",
            "encoder embeddings do not match prepared chunks",
        ));
    }
    if left_references.is_empty() || right_references.is_empty() {
        return Ok((None, lexical_matched_pairs));
    }
    let (first_references, first_vectors, second_references, second_vectors) =
        if left.submission_id() <= right.submission_id() {
            (
                &left_references,
                left_vectors,
                &right_references,
                right_vectors,
            )
        } else {
            (
                &right_references,
                right_vectors,
                &left_references,
                left_vectors,
            )
        };
    let mut maximum: Option<f64> = None;
    let mut canonical_matches: BTreeMap<
        (usize, u64, u64, usize, u64, u64),
        (usize, Id, usize, Id),
    > = BTreeMap::new();
    for (first_index, first_vector) in first_vectors.iter().enumerate() {
        for (second_index, second_vector) in second_vectors.iter().enumerate() {
            let cosine = cosine_similarity(first_vector.as_slice(), second_vector.as_slice())?;
            maximum = Some(match maximum {
                Some(current) => current.max(cosine),
                None => cosine,
            });
            if cosine < 0.5 {
                continue;
            }
            let first = &first_references[first_index];
            let second = &second_references[second_index];
            let key = (
                first.file_index,
                first.raw_start,
                first.raw_end,
                second.file_index,
                second.raw_start,
                second.raw_end,
            );
            let candidate = (
                first_index,
                first.chunk_id.to_owned(),
                second_index,
                second.chunk_id.to_owned(),
            );
            match canonical_matches.get_mut(&key) {
                Some(existing) => {
                    if (candidate.1.as_str(), candidate.3.as_str())
                        < (existing.1.as_str(), existing.3.as_str())
                    {
                        *existing = candidate;
                    }
                }
                None => {
                    canonical_matches.insert(key, candidate);
                }
            }
        }
    }
    let mut extra_matches: u64 = 0;
    let mut first_grams: Vec<Option<Vec<[char; 5]>>> = vec![None; first_references.len()];
    let mut second_grams: Vec<Option<Vec<[char; 5]>>> = vec![None; second_references.len()];
    for value in canonical_matches.values() {
        let first_index = value.0;
        let second_index = value.2;
        if first_grams[first_index].is_none() {
            first_grams[first_index] = Some(chunk_grams(&first_references[first_index]));
        }
        if second_grams[second_index].is_none() {
            second_grams[second_index] = Some(chunk_grams(&second_references[second_index]));
        }
        let first = first_grams[first_index].as_deref().unwrap_or(&[]);
        let second = second_grams[second_index].as_deref().unwrap_or(&[]);
        if !sorted_sets_intersect(first, second) {
            extra_matches += 1;
        }
    }
    Ok((maximum, lexical_matched_pairs + extra_matches))
}

fn submission_chunk_references<'a>(
    submission: &'a PreparedSubmission<'_>,
) -> Vec<ChunkReference<'a>> {
    let mut references = Vec::new();
    for (file_index, file) in submission.files().iter().enumerate() {
        let view_text = file.view().text();
        for chunk in file.chunks() {
            let text_chunk = chunk.text_chunk();
            references.push(ChunkReference {
                chunk_id: text_chunk.id.as_str(),
                view_text,
                view_range: text_chunk.view_range.clone(),
                file_index,
                raw_start: text_chunk.raw_range.start as u64,
                raw_end: text_chunk.raw_range.end as u64,
            });
        }
    }
    references
}

fn chunk_grams(reference: &ChunkReference<'_>) -> Vec<[char; 5]> {
    let Some(slice) = reference.view_text.get(reference.view_range.clone()) else {
        return Vec::new();
    };
    let scalars: Vec<char> = slice
        .chars()
        .filter(|scalar| !scalar.is_whitespace())
        .collect();
    if scalars.len() < 5 {
        return Vec::new();
    }
    let mut grams: Vec<[char; 5]> = scalars
        .windows(5)
        .map(|window| [window[0], window[1], window[2], window[3], window[4]])
        .collect();
    grams.sort_unstable();
    grams.dedup();
    grams
}

fn sorted_sets_intersect(left: &[[char; 5]], right: &[[char; 5]]) -> bool {
    let mut left_index = 0usize;
    let mut right_index = 0usize;
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(&right[right_index]) {
            std::cmp::Ordering::Less => left_index += 1,
            std::cmp::Ordering::Greater => right_index += 1,
            std::cmp::Ordering::Equal => return true,
        }
    }
    false
}

fn planned_pair_indices(
    pairs: &[crate::retrieval::PlannedPair],
    submission_indices: &HashMap<&str, usize>,
) -> Result<Vec<(usize, usize)>, DetectionError> {
    let mut indices = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let Some(&left_index) = submission_indices.get(pair.left_submission_id.as_str()) else {
            return Err(pipeline_error(
                "retrieval_invariant_error",
                "planned pair references a submission outside the prepared run",
            ));
        };
        let Some(&right_index) = submission_indices.get(pair.right_submission_id.as_str()) else {
            return Err(pipeline_error(
                "retrieval_invariant_error",
                "planned pair references a submission outside the prepared run",
            ));
        };
        indices.push((left_index, right_index));
    }
    Ok(indices)
}

struct PendingEmbeddingFile {
    slot: usize,
    preprocessing_key: PreprocessingCacheKey,
    embedding_key: EmbeddingCacheKey,
    chunk_count: usize,
    insert_preprocessing: bool,
}

fn check_embedding_dimension(
    expected_dimension: &mut Option<usize>,
    dimension: usize,
) -> Result<(), DetectionError> {
    match expected_dimension {
        Some(expected) if *expected != dimension => Err(pipeline_error(
            "embedding_dimension_mismatch",
            "encoder returned embeddings with inconsistent dimensions",
        )),
        None => {
            *expected_dimension = Some(dimension);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn encode_prepared_submissions(
    boundary: &dyn ModelBoundary,
    manifest: &RunManifest,
    model_identity: &ModelIdentity,
    submissions: &[PreparedSubmission<'_>],
    cache_identity: &CacheIdentity,
    preprocessing_cache: &mut PreprocessingCache,
    embedding_cache: &mut EmbeddingCache,
) -> Result<Vec<Vec<Rc<Vec<f32>>>>, DetectionError> {
    let mut encoded_by_submission = Vec::with_capacity(submissions.len());
    let mut expected_dimension: Option<usize> = None;
    for submission in submissions {
        let mut file_slots: Vec<Option<Rc<EmbeddedVectors>>> =
            Vec::with_capacity(submission.files().len());
        let mut pending_chunks: Vec<Chunk> = Vec::new();
        let mut pending_files: Vec<PendingEmbeddingFile> = Vec::new();
        for file in submission.files() {
            let preprocessing_key = cache_identity.preprocessing_key(file.content_sha256());
            let cached_preprocessing = preprocessing_cache.get(&preprocessing_key);
            let embedding_key = EmbeddingCacheKey::new(
                &preprocessing_key,
                model_identity,
                manifest.versions.tokenizer_revision.as_str(),
            );
            if let Some(cached_embeddings) = embedding_cache.get(&embedding_key) {
                for vector in cached_embeddings.vectors() {
                    check_embedding_dimension(&mut expected_dimension, vector.len())?;
                }
                file_slots.push(Some(cached_embeddings));
                continue;
            }
            let chunks = model_chunks_for_file(file, cached_preprocessing.as_deref())?;
            if chunks.is_empty() {
                file_slots.push(None);
                continue;
            }
            let slot = file_slots.len();
            let chunk_count = chunks.len();
            pending_chunks.extend(chunks);
            pending_files.push(PendingEmbeddingFile {
                slot,
                preprocessing_key,
                embedding_key,
                chunk_count,
                insert_preprocessing: cached_preprocessing.is_none(),
            });
            file_slots.push(None);
        }
        if !pending_chunks.is_empty() {
            let encoded = boundary.encode(&pending_chunks).map_err(map_model_error)?;
            if encoded.artifact_id != manifest.versions.encoder_artifact_id
                || encoded.artifact_sha256 != manifest.versions.encoder_artifact_sha256
            {
                return Err(pipeline_error(
                    "encoder_artifact_mismatch",
                    "encoder artifact does not match the version manifest",
                ));
            }
            if encoded.embeddings.len() != pending_chunks.len() {
                return Err(pipeline_error(
                    "encoder_embedding_count_mismatch",
                    "encoder returned a different number of embeddings than chunks",
                ));
            }
            let mut vectors = Vec::with_capacity(encoded.embeddings.len());
            for (chunk, embedding) in pending_chunks.iter().zip(encoded.embeddings.into_iter()) {
                if embedding.chunk_id != chunk.chunk_id {
                    return Err(pipeline_error(
                        "encoder_chunk_order_mismatch",
                        "encoder embeddings do not preserve chunk order and identifiers",
                    ));
                }
                if embedding.vector.iter().any(|value| !value.is_finite()) {
                    return Err(pipeline_error(
                        "non_finite_embedding",
                        "encoder returned a non-finite embedding component",
                    ));
                }
                check_embedding_dimension(&mut expected_dimension, embedding.vector.len())?;
                vectors.push(Rc::new(embedding.vector));
            }
            let mut offset = 0usize;
            for pending in pending_files {
                let end = offset + pending.chunk_count;
                let file_vectors = vectors[offset..end].to_vec();
                let entry = Rc::new(EmbeddedVectors::new(file_vectors));
                embedding_cache.insert(pending.embedding_key, Rc::clone(&entry));
                if pending.insert_preprocessing {
                    let mut texts = Vec::with_capacity(pending.chunk_count);
                    for chunk in &mut pending_chunks[offset..end] {
                        texts.push(std::mem::take(&mut chunk.text));
                    }
                    preprocessing_cache.insert(
                        pending.preprocessing_key,
                        Rc::new(PreprocessedFile::new(texts)),
                    );
                }
                file_slots[pending.slot] = Some(entry);
                offset = end;
            }
        }
        let mut submission_vectors = Vec::new();
        for slot in file_slots {
            if let Some(entry) = slot {
                submission_vectors.extend(entry.vectors().iter().cloned());
            }
        }
        encoded_by_submission.push(submission_vectors);
    }
    Ok(encoded_by_submission)
}

fn model_chunks_for_file(
    file: &PreparedFile<'_>,
    cached_preprocessing: Option<&PreprocessedFile>,
) -> Result<Vec<Chunk>, DetectionError> {
    let view_text = file.view().text();
    if let Some(preprocessed) = cached_preprocessing {
        if preprocessed.chunk_texts().len() != file.chunks().len() {
            return Err(pipeline_error(
                "pipeline_chunk_view_invalid",
                "cached preprocessing does not match prepared chunks",
            ));
        }
    }
    let mut chunks = Vec::with_capacity(file.chunks().len());
    for (index, chunk) in file.chunks().iter().enumerate() {
        let text_chunk = chunk.text_chunk();
        let text = match cached_preprocessing {
            Some(preprocessed) => preprocessed.chunk_texts()[index].clone(),
            None => {
                let Some(text) = view_text.get(text_chunk.view_range.clone()) else {
                    return Err(pipeline_error(
                        "pipeline_chunk_view_invalid",
                        "prepared chunk range is outside its normalized view",
                    ));
                };
                text.to_owned()
            }
        };
        chunks.push(Chunk {
            chunk_id: text_chunk.id.clone(),
            text,
            media_type: text_chunk.media_type,
        });
    }
    Ok(chunks)
}

fn candidate_encoder_cosines(
    prepared: &PreparedRun,
    embeddings: &[Vec<Rc<Vec<f32>>>],
) -> Result<BTreeMap<Id, f64>, DetectionError> {
    let submissions = prepared.submissions();
    let scope_hasher = pairs::scope_hash_state(prepared.scope());
    let mut cosines = BTreeMap::new();
    for left in 0..submissions.len() {
        for right in (left + 1)..submissions.len() {
            let Some(cosine) = max_chunk_cosine(&embeddings[left], &embeddings[right])? else {
                continue;
            };
            let pair_id = pairs::pair_id(
                &scope_hasher,
                submissions[left].submission_id(),
                submissions[right].submission_id(),
            );
            cosines.insert(pair_id, cosine);
        }
    }
    Ok(cosines)
}

fn max_chunk_cosine(
    left: &[Rc<Vec<f32>>],
    right: &[Rc<Vec<f32>>],
) -> Result<Option<f64>, DetectionError> {
    if left.is_empty() || right.is_empty() {
        return Ok(None);
    }
    let mut maximum: Option<f64> = None;
    for left_vector in left {
        for right_vector in right {
            let value = cosine_similarity(left_vector.as_slice(), right_vector.as_slice())?;
            maximum = Some(match maximum {
                Some(current) => current.max(value),
                None => value,
            });
        }
    }
    Ok(maximum)
}

fn cosine_similarity(left: &[f32], right: &[f32]) -> Result<f64, DetectionError> {
    if left.len() != right.len() {
        return Err(pipeline_error(
            "embedding_dimension_mismatch",
            "embedding vectors must have the same dimension",
        ));
    }
    if left.iter().any(|value| !value.is_finite()) || right.iter().any(|value| !value.is_finite()) {
        return Err(pipeline_error(
            "non_finite_embedding",
            "embedding vectors must contain finite values",
        ));
    }
    let left_norm_sq = compensated_sum(
        left.iter()
            .map(|&value| f64::from(value) * f64::from(value)),
    );
    let right_norm_sq = compensated_sum(
        right
            .iter()
            .map(|&value| f64::from(value) * f64::from(value)),
    );
    if left_norm_sq == 0.0 || right_norm_sq == 0.0 {
        return Ok(0.0);
    }
    let dot = compensated_sum(
        left.iter()
            .zip(right)
            .map(|(&a, &b)| f64::from(a) * f64::from(b)),
    );
    let similarity = dot / (left_norm_sq * right_norm_sq).sqrt();
    if !similarity.is_finite() {
        return Err(pipeline_error(
            "non_finite_embedding",
            "embedding cosine similarity is not finite",
        ));
    }
    Ok(similarity.clamp(-1.0, 1.0))
}

fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    for value in values {
        let next = sum + value;
        if sum.abs() >= value.abs() {
            compensation += (sum - next) + value;
        } else {
            compensation += (value - next) + sum;
        }
        sum = next;
    }
    sum + compensation
}

fn empty_feature_observations() -> FeatureObservations {
    FeatureObservations {
        bilateral_min_coverage: None,
        max_char5_jaccard: None,
        max_cosine: None,
        robust_cohort_anomaly: None,
    }
}

fn calibration_stratum_for_pair(
    left: &SnapshotSubmission,
    right: &SnapshotSubmission,
) -> CalibrationStratum {
    let left_modality = baseline::submission_modality(left);
    let right_modality = baseline::submission_modality(right);
    let modality = if left_modality == right_modality {
        Some(match left_modality {
            SubmissionModality::Text => MediaType::Text,
            SubmissionModality::Code => MediaType::Code,
            SubmissionModality::Mixed => MediaType::Mixed,
        })
    } else {
        Some(MediaType::Mixed)
    };
    let language = match (left.language(), right.language()) {
        (Some(left_tag), Some(right_tag)) if !left_tag.is_empty() && left_tag == right_tag => {
            Some(left_tag.to_owned())
        }
        _ => None,
    };
    let left_length = baseline::submission_length_bucket(left);
    let right_length = baseline::submission_length_bucket(right);
    let length = Some(if left_length == right_length {
        length_bucket_label(left_length).to_owned()
    } else {
        "mixed".to_owned()
    });
    CalibrationStratum {
        modality,
        language,
        length,
        cohort_size: None,
        assignment_family: None,
    }
}

fn length_bucket_label(bucket: LengthBucket) -> &'static str {
    match bucket {
        LengthBucket::Short => "short",
        LengthBucket::Medium => "medium",
        LengthBucket::Long => "long",
    }
}

fn build_version_refs(
    manifest: &RunManifest,
    used_encoder: bool,
    options: &PipelineOptions<'_>,
) -> Vec<VersionRef> {
    let mut refs = Vec::new();
    refs.push(VersionRef {
        component: VersionedComponent::Pipeline,
        version: manifest.versions.pipeline_version.clone(),
        artifact_id: None,
        artifact_sha256: None,
    });
    for version in &manifest.versions.normalization_versions {
        refs.push(VersionRef {
            component: VersionedComponent::Normalization,
            version: version.clone(),
            artifact_id: None,
            artifact_sha256: None,
        });
    }
    refs.push(VersionRef {
        component: VersionedComponent::Chunking,
        version: manifest.versions.chunking_version.clone(),
        artifact_id: None,
        artifact_sha256: None,
    });
    if let Some(version) = &manifest.versions.candidate_index_version {
        refs.push(VersionRef {
            component: VersionedComponent::CandidateIndex,
            version: version.clone(),
            artifact_id: None,
            artifact_sha256: None,
        });
    }
    if used_encoder {
        refs.push(VersionRef {
            component: VersionedComponent::Encoder,
            version: manifest.versions.encoder_artifact_id.clone(),
            artifact_id: Some(manifest.versions.encoder_artifact_id.clone()),
            artifact_sha256: Some(manifest.versions.encoder_artifact_sha256.clone()),
        });
    }
    if let Some(version) = &manifest.versions.calibration_version {
        let (artifact_id, artifact_sha256) = match options.calibration {
            CalibrationInput::Supplied { provenance, .. } => (
                Some(provenance.artifact_id.clone()),
                Some(provenance.artifact_sha256.clone()),
            ),
            CalibrationInput::Absent => (None, None),
        };
        refs.push(VersionRef {
            component: VersionedComponent::Calibration,
            version: version.clone(),
            artifact_id,
            artifact_sha256,
        });
    }
    let (threshold_id, threshold_sha256) = match options.threshold_policy {
        ThresholdPolicyInput::Supplied { provenance, .. } => (
            Some(provenance.artifact_id.clone()),
            Some(provenance.artifact_sha256.clone()),
        ),
        ThresholdPolicyInput::Absent => (None, None),
    };
    refs.push(VersionRef {
        component: VersionedComponent::ThresholdPolicy,
        version: manifest.versions.threshold_policy_version.clone(),
        artifact_id: threshold_id,
        artifact_sha256: threshold_sha256,
    });
    refs
}

fn build_components(
    prepared: &PreparedRun,
    lexical_submissions: &[PreparedSubmission<'_>],
) -> Vec<SubmissionComponent> {
    let submissions = prepared.submissions();
    let count = submissions.len();
    let mut sets = DisjointSet::new(count);

    let mut authors: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, submission) in submissions.iter().enumerate() {
        if let Some(author) = submission.author_key() {
            if !author.is_empty() {
                if let Some(&first) = authors.get(author) {
                    sets.union(first, index);
                } else {
                    authors.insert(author, index);
                }
            }
        }
    }

    let index_by_id: HashMap<&str, usize> = submissions
        .iter()
        .enumerate()
        .map(|(index, submission)| (submission.submission_id(), index))
        .collect();
    for group in prepared.collaboration_groups() {
        let members: Vec<usize> = group
            .submission_ids
            .iter()
            .filter_map(|id| index_by_id.get(id.as_str()).copied())
            .collect();
        if let Some((&first, rest)) = members.split_first() {
            for &member in rest {
                sets.union(first, member);
            }
        }
    }

    let mut hash_owners: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, submission) in submissions.iter().enumerate() {
        let mut hashes: BTreeSet<&str> = BTreeSet::new();
        for file in submission.files() {
            hashes.insert(file.content_sha256());
        }
        for hash in hashes {
            if let Some(&first) = hash_owners.get(hash) {
                sets.union(first, index);
            } else {
                hash_owners.insert(hash, index);
            }
        }
    }

    for left in 0..count {
        for right in (left + 1)..count {
            let left_root = sets.find(left);
            let right_root = sets.find(right);
            if left_root == right_root {
                continue;
            }
            if lexical_submissions[left].is_near_duplicate(&lexical_submissions[right]) {
                sets.union(left, right);
            }
        }
    }

    let mut members_by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..count {
        members_by_root
            .entry(sets.find(index))
            .or_default()
            .push(index);
    }
    let mut components = Vec::with_capacity(count);
    for mut member_indices in members_by_root.into_values() {
        member_indices.sort_by(|&left, &right| {
            submissions[left]
                .submission_id()
                .cmp(submissions[right].submission_id())
        });
        let member_ids: Vec<Id> = member_indices
            .iter()
            .map(|&index| submissions[index].submission_id().to_owned())
            .collect();
        let component_id = component_id_for_members(&member_ids);
        for submission_id in member_ids {
            components.push(SubmissionComponent {
                submission_id,
                component_id: component_id.clone(),
            });
        }
    }
    components.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
    components
}

fn component_id_for_members(members: &[Id]) -> Id {
    let mut state = Hasher::new();
    update_framed(&mut state, COMPONENT_ID_DOMAIN);
    state.update((members.len() as u64).to_be_bytes());
    for member in members {
        update_framed(&mut state, member.as_bytes());
    }
    lowercase_hex(state.finalize().as_slice())
}

fn update_framed(state: &mut Hasher, bytes: &[u8]) {
    state.update((bytes.len() as u64).to_be_bytes());
    state.update(bytes);
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn lowercase_hex(bytes: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        hex.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        hex.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    hex
}

struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            rank: vec![0; count],
        }
    }

    fn find(&mut self, index: usize) -> usize {
        let mut root = index;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut current = index;
        while self.parent[current] != current {
            let next = self.parent[current];
            self.parent[current] = root;
            current = next;
        }
        root
    }

    fn union(&mut self, left: usize, right: usize) {
        let left_root = self.find(left);
        let right_root = self.find(right);
        if left_root == right_root {
            return;
        }
        match self.rank[left_root].cmp(&self.rank[right_root]) {
            std::cmp::Ordering::Less => self.parent[left_root] = right_root,
            std::cmp::Ordering::Greater => self.parent[right_root] = left_root,
            std::cmp::Ordering::Equal => {
                self.parent[right_root] = left_root;
                self.rank[left_root] = self.rank[left_root].saturating_add(1);
            }
        }
    }
}

fn map_model_error(error: ModelError) -> DetectionError {
    DetectionError {
        code: error.code,
        message: format!("{}: {}", error.category, error.message),
    }
}

fn pipeline_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn replay_provenance_unavailable() -> DetectionError {
    pipeline_error(
        "replay_provenance_unavailable",
        "pipeline output does not carry bound replay provenance",
    )
}
