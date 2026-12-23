//! Validated projection from the frozen native Core pipeline handoff to the
//! public server DTOs.
//!
//! This module is pure: it never touches storage, timestamps, or authentication
//! state. Every missing or inconsistent Core value and every violated DTO
//! invariant fails closed with a typed diagnostic invariant; no score, span,
//! identifier, hash, or provenance entry is invented, defaulted, or recomputed
//! by the server.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use homework_core::coverage::{
    CandidateRecall as CoreCandidateRecall, CoverageReason, ExhaustiveRecallReference,
    PairCoverageObservation, PairStatus as CorePairStatus, eligible_pair_ids,
    reconcile_coverage_ledger,
};
use homework_core::detection::PairRecord as CorePairRecord;
use homework_core::evidence::{
    EvidenceAnnotation as CoreEvidenceAnnotation, EvidenceSpanPair as CoreEvidenceSpanPair,
    LineColumn as CoreLineColumn, RawSpan as CoreRawSpan, SpanProvenance as CoreSpanProvenance,
};
use homework_core::input::{
    Exclusion as CoreExclusion, ExclusionOwner as CoreExclusionOwner,
    ExclusionReason as CoreExclusionReason, SharedSource as CoreSharedSource,
    VersionManifest as CoreVersionManifest,
};
use homework_core::pipeline::{PairHandoff as CorePairHandoff, PipelineHandoff};
use homework_core::replay::{
    LoadedArtifactRole as CoreLoadedArtifactRole, ReplayProvenance as CoreReplayProvenance,
};
use homework_core::risk::{
    AlternativeExplanation as CoreAlternativeExplanation, ApplicabilityDomain,
    BaselineKind as CoreBaselineKind, CohortRelative as CoreCohortRelative,
    ExplanationKind, ExplanationStatus, RawSimilarity as CoreRawSimilarity,
    RiskAssessment as CoreRiskAssessment, RiskEstimate, SupportScope as CoreSupportScope,
    Uncertainty,
};
use homework_core::{
    ComparisonMode, MediaType as CoreMediaType, NamedParameter, PreparedRun, Side as CoreSide,
    SnapshotSubmission,
};
use sha2::{Digest, Sha256 as Hasher};

use crate::dto::*;

/// Typed Core-output invariant violation with the canonical pair identifier
/// when the failure concerns one known pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingFailure {
    pub invariant: DiagnosticInvariant,
    pub pair_id: Option<String>,
}

impl MappingFailure {
    pub(crate) fn new(invariant: DiagnosticInvariant) -> Self {
        Self {
            invariant,
            pair_id: None,
        }
    }

    fn with_pair(mut self, pair_id: Option<&str>) -> Self {
        if self.pair_id.is_none() {
            self.pair_id = pair_id.map(str::to_owned);
        }
        self
    }
}

/// Metadata-only projected pair produced by result ingestion.
///
/// Evidence is returned directly as [`EvidenceMatch`]; no verified excerpt or
/// base64 bytes are constructed or held during ingestion.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedPair {
    pub record: PairRecord,
    pub evidence: Vec<EvidenceMatch>,
    pub rank: Option<u64>,
}

/// Project one completed native handoff into the run coverage ledger and all
/// metadata-only pairs.
///
/// `prepared` is the immutable Core-prepared snapshot retained by the server;
/// `handoff` is the real native [`PipelineHandoff`] produced from that prepared
/// run. Every handoff pair is bound to the full canonical eligible pair set and
/// exact endpoints from Core's `eligible_pair_ids` iterator over the prepared
/// submissions, and the coverage ledger is reconciled with Core before any
/// result is returned. Evidence metadata is validated against the immutable
/// snapshot by Core without base64 encoding; excerpt encoding happens only in
/// authorized `PairDetail` projection.
pub fn project(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<(CoverageLedger, Vec<ProjectedPair>), MappingFailure> {
    let coverage = coverage(prepared, handoff)?;
    let version_manifest = versions(prepared, handoff)?;
    if handoff.exclusions.as_slice() != prepared.exclusions() {
        return invalid(DiagnosticInvariant::ExclusionInvalid);
    }
    let submissions = prepared.submissions();
    let mut expected_pairs = expected_pair_endpoints(prepared)?;
    let canonical_pair_ids: BTreeSet<String> = expected_pairs.keys().cloned().collect();
    let pair_handoffs = index_pair_handoffs(handoff, &canonical_pair_ids)?;

    let mut seen_pair_ids: BTreeSet<&str> = BTreeSet::new();
    let mut ranks: BTreeSet<u64> = BTreeSet::new();
    let mut evaluated_pair_count: u64 = 0;
    let mut partial_pair_count: u64 = 0;
    let mut not_evaluated_pair_count: u64 = 0;
    let mut pairs = Vec::with_capacity(handoff.pairs.len());
    for pair in &handoff.pairs {
        if pair.pair_id.is_empty() {
            return invalid(DiagnosticInvariant::PairIdentity);
        }
        let known_pair_id = canonical_pair_ids
            .contains(pair.pair_id.as_str())
            .then_some(pair.pair_id.as_str());
        if !seen_pair_ids.insert(pair.pair_id.as_str()) {
            return Err(
                MappingFailure::new(DiagnosticInvariant::DuplicatePair).with_pair(known_pair_id)
            );
        }
        let Some((left_index, right_index)) = expected_pairs.remove(pair.pair_id.as_str()) else {
            return Err(MappingFailure::new(DiagnosticInvariant::PairIdentity));
        };
        let Some(left_submission) = submissions.get(left_index) else {
            return invalid(DiagnosticInvariant::PairIdentity)
                .map_err(|failure| failure.with_pair(known_pair_id));
        };
        let Some(right_submission) = submissions.get(right_index) else {
            return invalid(DiagnosticInvariant::PairIdentity)
                .map_err(|failure| failure.with_pair(known_pair_id));
        };
        if pair.left_submission_id.as_str() != left_submission.submission_id()
            || pair.right_submission_id.as_str() != right_submission.submission_id()
        {
            let invariant = if pair.left_submission_id.as_str() == right_submission.submission_id()
                && pair.right_submission_id.as_str() == left_submission.submission_id()
            {
                DiagnosticInvariant::PairOrientation
            } else {
                DiagnosticInvariant::PairIdentity
            };
            return Err(MappingFailure::new(invariant).with_pair(known_pair_id));
        }
        if pair.tie_breaker != pair.pair_id {
            return Err(MappingFailure::new(DiagnosticInvariant::PairIdentity).with_pair(known_pair_id));
        }
        if pair.status == CorePairStatus::NotEvaluated {
            if pair.rank.is_some() {
                return Err(
                    MappingFailure::new(DiagnosticInvariant::OrderingInvalid).with_pair(known_pair_id)
                );
            }
            not_evaluated_pair_count = not_evaluated_pair_count
                .checked_add(1)
                .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))?;
        } else {
            let Some(rank) = pair.rank else {
                return Err(
                    MappingFailure::new(DiagnosticInvariant::OrderingInvalid).with_pair(known_pair_id)
                );
            };
            if rank == 0 || !ranks.insert(rank) {
                return Err(
                    MappingFailure::new(DiagnosticInvariant::OrderingInvalid).with_pair(known_pair_id)
                );
            }
            evaluated_pair_count = evaluated_pair_count
                .checked_add(1)
                .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))?;
            if pair.status == CorePairStatus::Partial {
                partial_pair_count = partial_pair_count
                    .checked_add(1)
                    .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))?;
            }
        }
        pairs.push(
            project_pair(
                prepared,
                handoff,
                pair,
                left_submission,
                right_submission,
                &pair_handoffs,
                &version_manifest,
            )
            .map_err(|failure| failure.with_pair(known_pair_id))?,
        );
    }

    if let Some((missing_pair_id, _)) = expected_pairs.iter().next() {
        return Err(
            MappingFailure::new(DiagnosticInvariant::PairIdentity)
                .with_pair(Some(missing_pair_id.as_str())),
        );
    }
    if let Some(extra_pair_id) = pair_handoffs
        .keys()
        .find(|pair_id| !seen_pair_ids.contains(*pair_id))
    {
        let known = canonical_pair_ids
            .contains(*extra_pair_id)
            .then_some(*extra_pair_id);
        return Err(MappingFailure::new(DiagnosticInvariant::PairIdentity).with_pair(known));
    }
    if u64::try_from(ranks.len()).map_err(|_| MappingFailure::new(DiagnosticInvariant::OrderingInvalid))?
        != evaluated_pair_count
        || ranks.first().copied() != (evaluated_pair_count > 0).then_some(1)
        || ranks.last().copied() != (evaluated_pair_count > 0).then_some(evaluated_pair_count)
    {
        return invalid(DiagnosticInvariant::OrderingInvalid);
    }
    if u64::try_from(pairs.len())
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))?
        != coverage.eligible_pairs
        || evaluated_pair_count != coverage.evaluated_pairs
        || partial_pair_count != coverage.partial_pairs
        || not_evaluated_pair_count != coverage.not_evaluated_pairs
    {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }

    reconcile_native_coverage(prepared, handoff)?;
    Ok((coverage, pairs))
}

fn expected_pair_endpoints(
    prepared: &PreparedRun,
) -> Result<BTreeMap<String, (usize, usize)>, MappingFailure> {
    let submissions = prepared.submissions();
    let mut pair_ids = eligible_pair_ids(prepared);
    let mut expected = BTreeMap::new();
    for left in 0..submissions.len() {
        for right in (left + 1)..submissions.len() {
            let Some(pair_id) = pair_ids.next() else {
                return invalid(DiagnosticInvariant::PairIdentity);
            };
            if expected.insert(pair_id, (left, right)).is_some() {
                return invalid(DiagnosticInvariant::PairIdentity);
            }
        }
    }
    if pair_ids.next().is_some() {
        return invalid(DiagnosticInvariant::PairIdentity);
    }
    Ok(expected)
}

fn reconcile_native_coverage(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<(), MappingFailure> {
    let observations = handoff
        .pairs
        .iter()
        .map(|pair| {
            PairCoverageObservation::new(
                pair.pair_id.clone(),
                pair.status,
                pair.reason_codes.clone(),
            )
        })
        .collect::<Vec<_>>();

    let recall_reference = match &handoff.recall_reference_binding {
        Some(binding) => {
            if !binding.verify_sha256() {
                return invalid(DiagnosticInvariant::CoverageMismatch);
            }
            Some(ExhaustiveRecallReference {
                input_snapshot_sha256: binding.input_snapshot_sha256.clone(),
                scope: binding.scope.clone(),
                reference_pair_ids: binding.pair_ids.clone(),
                reference: binding.reference.clone(),
            })
        }
        None => None,
    };

    reconcile_coverage_ledger(
        &handoff.coverage,
        prepared,
        prepared.candidate_policy(),
        &observations,
        recall_reference.as_ref(),
    )
    .map_err(|_| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))
}

/// Map and verify a completed handoff's version manifest, including replay
/// provenance against the immutable prepared snapshot.
pub fn versions(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<VersionManifest, MappingFailure> {
    validate_handoff_identity(prepared, handoff)?;
    let core_versions = &handoff.manifest.versions;

    let pipeline_version =
        non_empty(&core_versions.pipeline_version, DiagnosticInvariant::VersionIncomplete)?;
    if !non_empty_value(&handoff.pipeline_version) || handoff.pipeline_version != pipeline_version.0
    {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }

    let handoff_version =
        non_empty(&core_versions.handoff_version, DiagnosticInvariant::VersionIncomplete)?;
    if !non_empty_value(&handoff.handoff_version) || handoff.handoff_version != handoff_version.0 {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }

    let replay = handoff
        .replay_provenance
        .as_ref()
        .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::VersionIncomplete))?;
    if &replay.context != &handoff.analysis_context
        || &replay.artifacts != &handoff.loaded_artifacts
        || replay.context.version.is_empty()
        || !is_lowercase_sha256(&replay.context.sha256)
    {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }
    replay
        .verify_for_prepared(prepared, &handoff.manifest, &handoff.loaded_artifacts)
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::VersionIncomplete))?;

    let replay_provenance = project_replay_provenance(replay)?;
    project_version_manifest(core_versions, &prepared_snapshot(prepared)?, Some(replay_provenance))
}

/// Map the Core-prepared pending version manifest with no replay provenance.
///
/// Pending runs have no handoff yet, so `replay_provenance` is required-null.
pub fn pending_versions(prepared: &PreparedRun) -> Result<VersionManifest, MappingFailure> {
    let snapshot = prepared_snapshot(prepared)?;
    project_version_manifest(prepared.versions(), &snapshot, None)
}

/// Map Core exclusions for an accepted run, resolving declared safe paths from
/// the stored validated request.
///
/// Core's exclusion record carries no path. A path is emitted only when it is
/// an unambiguous declared `SafePath` for the same owner and file; otherwise
/// `path` is null and an unsafe path is never echoed. Core's redacted message
/// is never copied.
pub fn exclusions(
    request: &RunCreateRequest,
    prepared: &PreparedRun,
) -> Result<ExclusionLedger, MappingFailure> {
    project_exclusions(prepared.exclusions(), Some(request))
}

/// Map completed handoff exclusions and validate that they equal the prepared
/// immutable exclusions ledger.
///
/// The completed handoff carries no request declaration, so declared paths are
/// not recoverable here and map to null; caller-stored declared paths may be
/// retained separately without inventing a path from Core data.
pub fn handoff_exclusions(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<ExclusionLedger, MappingFailure> {
    if handoff.exclusions.as_slice() != prepared.exclusions() {
        return invalid(DiagnosticInvariant::ExclusionInvalid);
    }
    project_exclusions(&handoff.exclusions, None)
}

/// Verify that a completed handoff and its stored request still match the
/// immutable accepted context recorded when the run was accepted.
///
/// Any mismatch between the accepted context, request, prepared immutable
/// input, and native handoff fails closed with its typed invariant.
pub(crate) fn verify_accepted_context(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
    request: &RunCreateRequest,
    accepted: &crate::queue::AcceptedContext,
) -> Result<(), MappingFailure> {
    let expected_mode = accepted.mode;
    let request_manifest = &request.manifest;
    let expected_policy = request_manifest
        .candidate_policy
        .as_ref()
        .map(crate::runs::core_candidate_policy);
    if handoff.manifest.schema_version.as_str() != accepted.schema_version.as_str()
        || handoff.manifest.policy_version.as_str() != accepted.policy_version.as_str()
        || handoff.manifest.run_id.as_str() != accepted.run_id.as_str()
        || project_mode(handoff.manifest.mode) != expected_mode
        || project_mode(handoff.mode) != expected_mode
        || request_manifest.run_id.0.as_str() != accepted.run_id.as_str()
        || request_manifest.mode != expected_mode
        || request_manifest.candidate_policy != accepted.candidate_policy
        || handoff.manifest.candidate_policy != expected_policy
    {
        return invalid(DiagnosticInvariant::ManifestSummaryInvalid);
    }

    if !accepted.versions.matches_core(prepared.versions())
        || !accepted
            .versions
            .matches_core(&handoff.manifest.versions)
    {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }

    let provenance = homework_core::replay::EffectiveAnalysisContext::from_prepared(
        prepared,
        &handoff.manifest,
    )
    .map_err(|_| MappingFailure::new(DiagnosticInvariant::PayloadInvariantInvalid))?
    .provenance();
    if provenance.version.as_str() != accepted.analysis_context.version.as_str()
        || provenance.sha256.as_str() != accepted.analysis_context.sha256.as_str()
        || handoff.analysis_context.version.as_str() != accepted.analysis_context.version.as_str()
        || handoff.analysis_context.sha256.as_str() != accepted.analysis_context.sha256.as_str()
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    let snapshot = prepared_snapshot(prepared)?;
    if handoff.input_snapshot_sha256.as_str() != accepted.input_snapshot_sha256.as_str()
        || snapshot.as_str() != accepted.input_snapshot_sha256.as_str()
        || accepted.versions.input_snapshot_sha256.as_str()
            != accepted.input_snapshot_sha256.as_str()
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    if handoff.manifest.cohort_id.as_str() != accepted.cohort_id.as_str()
        || handoff.manifest.assignment_id.as_str() != accepted.assignment_id.as_str()
        || handoff.manifest.comparison_scope.cohort_ids.as_slice()
            != accepted.included_cohort_ids.as_slice()
        || handoff.manifest.comparison_scope.cross_cohort_authorized
        || !handoff.manifest.collaboration_groups.is_empty()
        || accepted.cross_cohort_authorization_id.is_some()
        || handoff.scope.cohort_id.as_str() != accepted.cohort_id.as_str()
        || handoff.scope.assignment_id.as_str() != accepted.assignment_id.as_str()
        || handoff.scope.included_cohort_ids.as_slice()
            != accepted.included_cohort_ids.as_slice()
        || handoff.scope.cross_cohort_authorization_id.is_some()
        || prepared.scope().cohort_id.as_str() != accepted.cohort_id.as_str()
        || prepared.scope().assignment_id.as_str() != accepted.assignment_id.as_str()
        || prepared.scope().included_cohort_ids.as_slice()
            != accepted.included_cohort_ids.as_slice()
        || prepared.scope().cross_cohort_authorization_id.is_some()
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    if !request_languages_match_accepted(&request_manifest.languages, &accepted.languages)
        || !request_shared_sources_match_accepted(
            &request_manifest.shared_sources,
            &accepted.shared_sources,
        )
        || !request_submissions_match_accepted(&request.submissions, &accepted.submissions)
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    if !handoff_shared_sources_match_request(
        &handoff.manifest.shared_sources,
        request_manifest.shared_sources.as_deref(),
        accepted.run_id.as_str(),
    ) {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    if !prepared_submissions_match_accepted(prepared, &accepted.submissions)
        || !prepared_sources_match_accepted(prepared, &accepted.shared_sources)
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    Ok(())
}

/// Project and strictly validate the coverage ledger.
pub fn coverage(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<CoverageLedger, MappingFailure> {
    validate_handoff_identity(prepared, handoff)?;
    let core = &handoff.coverage;
    if &core.scope != &handoff.scope
        || &core.scope != prepared.scope()
        || core.mode != handoff.mode
        || core.mode != *prepared.mode()
    {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }

    if core.partial_pairs > core.evaluated_pairs
        || core
            .evaluated_pairs
            .checked_add(core.not_evaluated_pairs)
            != Some(core.eligible_pairs)
        || core.candidate_pairs > core.eligible_pairs
    {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }
    if core.mode == ComparisonMode::Exhaustive && core.candidate_pairs != core.eligible_pairs {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }

    let expected_complete = core.mode == ComparisonMode::Exhaustive
        && core.not_evaluated_pairs == 0
        && core.partial_pairs == 0
        && core.approximation.is_none();
    if core.complete != expected_complete {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }

    let breakdown = project_coverage_breakdown(&core.not_evaluated_by_reason, core.not_evaluated_pairs)?;
    let rule_version =
        non_empty(&handoff.manifest.policy_version, DiagnosticInvariant::VersionIncomplete)?;
    if core.inclusion_rules.is_empty() {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }
    let inclusion = CoverageInclusion {
        rule_version,
        rules: vec![core.inclusion_rules.clone()],
        enumeration: CoverageEnumeration {
            endpoint: CoverageInclusionEndpoint::RunsPairs,
            query: CoverageEnumerationQuery {
                status: CoverageEnumerationStatus::NotEvaluated,
            },
        },
    };
    let candidate_recall = project_candidate_recall(&core.recall)?;

    let approximate_index = match &core.approximation {
        Some(approximation) => {
            if core.mode == ComparisonMode::Exhaustive {
                return invalid(DiagnosticInvariant::CoverageMismatch);
            }
            Some(CandidateIndexSpec {
                version: non_empty(
                    &approximation.index_version,
                    DiagnosticInvariant::CoverageMismatch,
                )?,
                parameters: project_parameters(
                    &approximation.parameters,
                    DiagnosticInvariant::CoverageMismatch,
                )?,
            })
        }
        None => None,
    };

    Ok(CoverageLedger {
        mode: project_mode(core.mode),
        coverage_complete: core.complete,
        incomplete_coverage: !core.complete,
        eligible_pairs: core.eligible_pairs,
        candidate_pairs: core.candidate_pairs,
        evaluated_pairs: core.evaluated_pairs,
        partial_pairs: core.partial_pairs,
        not_evaluated_pairs: core.not_evaluated_pairs,
        not_evaluated_by_reason: breakdown,
        inclusion,
        candidate_recall,
        approximate_index,
    })
}

/// Verify one stored evidence span against the full immutable raw file bytes
/// and return its authorized `VerifiedEvidenceSpan`.
///
/// The caller supplies the stored raw bytes resolved for the span's side and
/// file (never by file identifier alone). This validates the full-file SHA-256,
/// half-open byte bounds, lengths, raw excerpt SHA-256, provenance/chunk shape,
/// and line/column nullability consistency. Standard base64 is produced only
/// after all checks pass.
pub fn verify_span(span: &EvidenceSpan, raw: &[u8]) -> Result<VerifiedEvidenceSpan, MappingFailure> {
    if span.file_id.0.is_empty()
        || span.view_id.0.is_empty()
        || !is_lowercase_sha256(&span.content_sha256.0)
        || !is_lowercase_sha256(&span.excerpt_sha256.0)
    {
        return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
    }
    if span.start_byte >= span.end_byte {
        return invalid(DiagnosticInvariant::EvidenceSpanBounds);
    }

    let start = usize::try_from(span.start_byte)
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::EvidenceSpanBounds))?;
    let end = usize::try_from(span.end_byte)
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::EvidenceSpanBounds))?;
    if end > raw.len() {
        return invalid(DiagnosticInvariant::EvidenceSpanBounds);
    }
    let byte_length = span
        .end_byte
        .checked_sub(span.start_byte)
        .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::EvidenceSpanBounds))?;
    if span.byte_length != byte_length
        || span.excerpt_length != byte_length
        || span.excerpt_length == 0
    {
        return invalid(DiagnosticInvariant::EvidenceLengthMismatch);
    }

    match span.provenance {
        EvidenceProvenance::Chunk => match &span.chunk_id {
            Some(chunk_id) if !chunk_id.0.is_empty() => {}
            _ => return invalid(DiagnosticInvariant::EvidenceSpanInvalid),
        },
        EvidenceProvenance::ExactFile => {
            if span.chunk_id.is_some() || span.start_byte != 0 || span.end_byte != raw.len() as u64 {
                return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
            }
        }
    }

    match span.location_status {
        LocationStatus::Available => {
            let values = [
                span.line_start,
                span.column_start,
                span.line_end,
                span.column_end,
            ];
            if values.iter().any(|value| value.is_none_or(|v| v == 0)) {
                return invalid(DiagnosticInvariant::EvidenceLocationInvalid);
            }
        }
        LocationStatus::Unavailable => {
            if span.line_start.is_some()
                || span.column_start.is_some()
                || span.line_end.is_some()
                || span.column_end.is_some()
            {
                return invalid(DiagnosticInvariant::EvidenceLocationInvalid);
            }
        }
    }

    if sha256_hex(raw) != span.content_sha256.0 {
        return invalid(DiagnosticInvariant::EvidenceHashMismatch);
    }
    let excerpt = raw
        .get(start..end)
        .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::EvidenceSpanBounds))?;
    if usize::try_from(span.excerpt_length)
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::EvidenceLengthMismatch))?
        != excerpt.len()
    {
        return invalid(DiagnosticInvariant::EvidenceLengthMismatch);
    }
    if sha256_hex(excerpt) != span.excerpt_sha256.0 {
        return invalid(DiagnosticInvariant::EvidenceHashMismatch);
    }
    let excerpt_base64 = STANDARD.encode(excerpt);
    if excerpt_base64.is_empty() {
        return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
    }

    Ok(VerifiedEvidenceSpan {
        side: span.side.clone(),
        provenance: span.provenance.clone(),
        file_id: span.file_id.clone(),
        content_sha256: span.content_sha256.clone(),
        start_byte: span.start_byte,
        end_byte: span.end_byte,
        byte_length: span.byte_length,
        excerpt_sha256: span.excerpt_sha256.clone(),
        excerpt_length: span.excerpt_length,
        location_status: span.location_status.clone(),
        line_start: span.line_start,
        column_start: span.column_start,
        line_end: span.line_end,
        column_end: span.column_end,
        view_id: span.view_id.clone(),
        chunk_id: span.chunk_id.clone(),
        excerpt_base64,
    })
}

fn validate_handoff_identity(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
) -> Result<(), MappingFailure> {
    let snapshot = prepared_snapshot(prepared)?;
    if handoff.input_snapshot_sha256 != snapshot
        || handoff.manifest.versions.input_snapshot_sha256 != snapshot
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }
    if &handoff.manifest.versions != prepared.versions()
        || handoff.mode != *prepared.mode()
        || handoff.manifest.mode != handoff.mode
    {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }
    if &handoff.scope != prepared.scope() {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }
    Ok(())
}

fn prepared_snapshot(prepared: &PreparedRun) -> Result<String, MappingFailure> {
    prepared
        .verify_input_snapshot_sha256()
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::PayloadInvariantInvalid))
}

fn project_version_manifest(
    core: &CoreVersionManifest,
    verified_snapshot_sha256: &str,
    replay_provenance: Option<ReplayProvenance>,
) -> Result<VersionManifest, MappingFailure> {
    let input_snapshot_sha256 =
        sha256(&core.input_snapshot_sha256, DiagnosticInvariant::VersionIncomplete)?;
    if input_snapshot_sha256.0.as_str() != verified_snapshot_sha256 {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }

    let normalization_versions = core
        .normalization_versions
        .iter()
        .map(|version| non_empty(version, DiagnosticInvariant::VersionIncomplete))
        .collect::<Result<Vec<_>, _>>()?;
    if normalization_versions.is_empty() {
        return invalid(DiagnosticInvariant::VersionIncomplete);
    }

    let candidate_index_version = match &core.candidate_index_version {
        Some(version) => Some(non_empty(version, DiagnosticInvariant::VersionIncomplete)?),
        None => None,
    };
    let calibration_version = match &core.calibration_version {
        Some(version) => Some(non_empty(version, DiagnosticInvariant::VersionIncomplete)?),
        None => None,
    };

    Ok(VersionManifest {
        input_snapshot_sha256,
        pipeline_version: non_empty(
            &core.pipeline_version,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        normalization_versions,
        chunking_version: non_empty(
            &core.chunking_version,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        candidate_index_version,
        candidate_index_parameters: project_parameters(
            &core.candidate_index_parameters,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        encoder_artifact_id: non_empty(
            &core.encoder_artifact_id,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        encoder_artifact_sha256: sha256(
            &core.encoder_artifact_sha256,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        tokenizer_revision: non_empty(
            &core.tokenizer_revision,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        calibration_version,
        threshold_policy_version: non_empty(
            &core.threshold_policy_version,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        configuration_version: non_empty(
            &core.configuration_version,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        random_seed: core.random_seed,
        runtime_version: non_empty(&core.runtime_version, DiagnosticInvariant::VersionIncomplete)?,
        handoff_version: non_empty(&core.handoff_version, DiagnosticInvariant::VersionIncomplete)?,
        replay_provenance,
    })
}

fn project_replay_provenance(replay: &CoreReplayProvenance) -> Result<ReplayProvenance, MappingFailure> {
    let context_version =
        non_empty(&replay.context.version, DiagnosticInvariant::VersionIncomplete)?;
    let context_sha256 =
        sha256(&replay.context.sha256, DiagnosticInvariant::VersionIncomplete)?;

    let mut previous_rank: Option<u8> = None;
    let mut artifacts = Vec::with_capacity(replay.artifacts.len());
    for artifact in &replay.artifacts {
        let role = project_loaded_artifact_role(artifact.role);
        let rank = loaded_artifact_role_rank(&role);
        if previous_rank.is_some_and(|previous| rank <= previous) {
            return invalid(DiagnosticInvariant::VersionIncomplete);
        }
        previous_rank = Some(rank);
        artifacts.push(LoadedArtifact {
            role,
            artifact_id: non_empty(&artifact.artifact_id, DiagnosticInvariant::VersionIncomplete)?,
            artifact_sha256: sha256(
                &artifact.artifact_sha256,
                DiagnosticInvariant::VersionIncomplete,
            )?,
            version: non_empty(&artifact.version, DiagnosticInvariant::VersionIncomplete)?,
        });
    }

    let runtime = match &replay.runtime {
        Some(runtime) => Some(non_empty(runtime, DiagnosticInvariant::VersionIncomplete)?),
        None => None,
    };

    Ok(ReplayProvenance {
        context: AnalysisContextProvenance {
            version: context_version,
            sha256: context_sha256,
        },
        artifacts,
        replay_provenance_sha256: sha256(
            &replay.replay_provenance_sha256,
            DiagnosticInvariant::VersionIncomplete,
        )?,
        runtime,
    })
}

fn project_coverage_breakdown(
    counts: &[homework_core::coverage::ReasonCount],
    not_evaluated_pairs: u64,
) -> Result<CoverageBreakdown, MappingFailure> {
    let mut seen = [false; 6];
    let mut breakdown = CoverageBreakdown {
        blocking: 0,
        budget: 0,
        invalid_content: 0,
        excluded_scope: 0,
        unsupported_media: 0,
        other: 0,
    };
    for entry in counts {
        let rank = entry.reason.rank();
        if rank >= seen.len() || seen[rank] {
            return invalid(DiagnosticInvariant::CoverageMismatch);
        }
        seen[rank] = true;
        match entry.reason {
            CoverageReason::Blocking => breakdown.blocking = entry.count,
            CoverageReason::Budget => breakdown.budget = entry.count,
            CoverageReason::InvalidContent => breakdown.invalid_content = entry.count,
            CoverageReason::ExcludedScope => breakdown.excluded_scope = entry.count,
            CoverageReason::UnsupportedMedia => breakdown.unsupported_media = entry.count,
            CoverageReason::Other => breakdown.other = entry.count,
        }
    }
    let total = [
        breakdown.blocking,
        breakdown.budget,
        breakdown.invalid_content,
        breakdown.excluded_scope,
        breakdown.unsupported_media,
        breakdown.other,
    ]
    .into_iter()
    .try_fold(0u64, |sum, count| sum.checked_add(count))
    .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::CoverageMismatch))?;
    if total != not_evaluated_pairs {
        return invalid(DiagnosticInvariant::CoverageMismatch);
    }
    Ok(breakdown)
}

fn project_candidate_recall(recall: &CoreCandidateRecall) -> Result<CandidateRecall, MappingFailure> {
    match recall {
        CoreCandidateRecall::Validated {
            estimate,
            lower,
            upper,
            confidence_level,
            reference,
        } => {
            if reference.is_empty() {
                return invalid(DiagnosticInvariant::CoverageMismatch);
            }
            let estimate = unit(*estimate, DiagnosticInvariant::CoverageMismatch)?;
            let lower = unit(*lower, DiagnosticInvariant::CoverageMismatch)?;
            let upper = unit(*upper, DiagnosticInvariant::CoverageMismatch)?;
            if !confidence_level.is_finite()
                || *confidence_level <= 0.0
                || *confidence_level > 1.0
                || lower.0 > estimate.0
                || estimate.0 > upper.0
            {
                return invalid(DiagnosticInvariant::CoverageMismatch);
            }
            Ok(CandidateRecall {
                status: CandidateRecallStatus::Estimated,
                method_version: None,
                estimate: Some(estimate),
                uncertainty: Some(UncertaintyInterval {
                    lower,
                    upper,
                    level: *confidence_level,
                }),
                blind_spots: None,
            })
        }
        CoreCandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => Ok(CandidateRecall {
            status: CandidateRecallStatus::Unknown,
            method_version: Some(non_empty(method_version, DiagnosticInvariant::CoverageMismatch)?),
            estimate: None,
            uncertainty: None,
            blind_spots: Some(blind_spots.clone()),
        }),
    }
}

fn project_pair(
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
    pair: &CorePairRecord,
    left_submission: &SnapshotSubmission,
    right_submission: &SnapshotSubmission,
    pair_handoffs: &BTreeMap<&str, &CorePairHandoff>,
    version_manifest: &VersionManifest,
) -> Result<ProjectedPair, MappingFailure> {
    let pair_id = non_empty(&pair.pair_id, DiagnosticInvariant::PairIdentity)?;
    if &pair.scope != &handoff.scope
        || &pair.scope != prepared.scope()
        || pair.mode != handoff.mode
        || pair.mode != *prepared.mode()
    {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }
    if pair.left_submission_id.is_empty()
        || pair.right_submission_id.is_empty()
        || pair.left_submission_id.as_bytes() >= pair.right_submission_id.as_bytes()
    {
        return invalid(DiagnosticInvariant::PairOrientation);
    }

    let status = project_pair_status(pair.status);
    let reason_codes = project_reason_codes(&pair.reason_codes)?;
    if matches!(status, PairStatus::NotEvaluated | PairStatus::Partial) && reason_codes.is_empty() {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    let fully_explained = match pair.explanation_status {
        ExplanationStatus::FullyExplained => true,
        ExplanationStatus::Unexplained | ExplanationStatus::PartiallyExplained => false,
    };

    let raw_similarity = match &pair.raw_similarity {
        Some(raw) => {
            if status == PairStatus::NotEvaluated {
                return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
            }
            Some(project_raw_similarity(raw)?)
        }
        None => {
            if status != PairStatus::NotEvaluated {
                return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
            }
            None
        }
    };

    let cohort_relative = match &pair.cohort_relative {
        Some(relative) => {
            if status == PairStatus::NotEvaluated {
                return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
            }
            Some(project_cohort_relative(relative)?)
        }
        None => {
            if status != PairStatus::NotEvaluated {
                return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
            }
            None
        }
    };

    if status == PairStatus::NotEvaluated {
        if pair.risk.is_some()
            || !pair.explanations.is_empty()
            || !pair.evidence.is_empty()
            || fully_explained
        {
            return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
        }
    }
    if fully_explained && pair.risk.is_some() {
        return invalid(DiagnosticInvariant::FullyExplainedInvalid);
    }

    let calibrated_risk = match &pair.risk {
        Some(risk) => Some(project_risk_assessment(
            risk,
            pair_handoffs.get(pair.pair_id.as_str()).copied(),
        )?),
        None => None,
    };

    let alternative_explanations =
        project_alternative_explanations(&pair.explanations, status == PairStatus::NotEvaluated)?;

    if !pair.evidence.is_empty() {
        let batch = homework_core::validate_evidence_batch(
            &pair.pair_id,
            left_submission,
            right_submission,
            pair.evidence.clone(),
        );
        if batch.validations.len() != pair.evidence.len() {
            return invalid(DiagnosticInvariant::EvidenceMatchInvalid);
        }
        if let Some(rejection) = batch.rejected.first() {
            return invalid(evidence_invariant_for_reason(&rejection.reason));
        }
        if batch.accepted.len() != pair.evidence.len()
            || batch.validations.iter().any(|validation| !validation.valid)
        {
            return invalid(DiagnosticInvariant::EvidenceMatchInvalid);
        }
    }

    let mut seen_evidence_ids: BTreeSet<&str> = BTreeSet::new();
    let mut evidence = Vec::with_capacity(pair.evidence.len());
    for item in &pair.evidence {
        if item.evidence_id.is_empty() || !seen_evidence_ids.insert(item.evidence_id.as_str()) {
            return invalid(DiagnosticInvariant::EvidenceUniqueness);
        }
        evidence.push(project_evidence_match(item)?);
    }

    let evidence_count = u64::try_from(evidence.len())
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::EvidenceMatchInvalid))?;
    let record = PairRecord {
        pair_id,
        left_submission_id: non_empty(
            &pair.left_submission_id,
            DiagnosticInvariant::PairOrientation,
        )?,
        right_submission_id: non_empty(
            &pair.right_submission_id,
            DiagnosticInvariant::PairOrientation,
        )?,
        mode: project_mode(pair.mode),
        status,
        reason_codes,
        raw_similarity,
        cohort_relative,
        calibrated_risk,
        alternative_explanations,
        fully_explained,
        evidence_count,
        review_status: ReviewStatus::Unreviewed,
        versions: version_manifest.clone(),
    };

    Ok(ProjectedPair {
        record,
        evidence,
        rank: pair.rank,
    })
}

fn evidence_invariant_for_reason(reason: &str) -> DiagnosticInvariant {
    match reason {
        "evidence_span_bounds" => DiagnosticInvariant::EvidenceSpanBounds,
        "evidence_excerpt_length_mismatch" => DiagnosticInvariant::EvidenceLengthMismatch,
        "evidence_excerpt_hash_mismatch"
        | "evidence_file_hash_mismatch"
        | "evidence_full_file_hash_mismatch" => DiagnosticInvariant::EvidenceHashMismatch,
        "evidence_scalar_boundary"
        | "evidence_line_column_mismatch"
        | "evidence_line_column_unavailable" => DiagnosticInvariant::EvidenceLocationInvalid,
        "evidence_side_mismatch"
        | "evidence_view_mismatch"
        | "evidence_provenance_mismatch"
        | "evidence_provenance_bounds"
        | "evidence_file_not_found"
        | "evidence_chunk_not_found"
        | "evidence_id_mismatch" => DiagnosticInvariant::EvidenceSpanInvalid,
        _ => DiagnosticInvariant::EvidenceMatchInvalid,
    }
}

fn index_pair_handoffs<'a>(
    handoff: &'a PipelineHandoff,
    canonical_pair_ids: &BTreeSet<String>,
) -> Result<BTreeMap<&'a str, &'a CorePairHandoff>, MappingFailure> {
    let mut index = BTreeMap::new();
    for entry in &handoff.pair_handoffs {
        if entry.pair_id.is_empty() {
            return invalid(DiagnosticInvariant::PairIdentity);
        }
        if index.insert(entry.pair_id.as_str(), entry).is_some() {
            let known_pair_id = canonical_pair_ids
                .contains(entry.pair_id.as_str())
                .then_some(entry.pair_id.as_str());
            return Err(
                MappingFailure::new(DiagnosticInvariant::PairIdentity).with_pair(known_pair_id)
            );
        }
    }
    Ok(index)
}

fn project_raw_similarity(raw: &CoreRawSimilarity) -> Result<RawSimilarity, MappingFailure> {
    if !raw.spatial_distribution.is_finite() {
        return invalid(DiagnosticInvariant::RawSimilarityInvalid);
    }
    Ok(RawSimilarity {
        localized_strength: unit(raw.localized_match_strength, DiagnosticInvariant::RawSimilarityInvalid)?,
        matched_coverage_left: raw
            .left_matched_coverage
            .map(|value| unit(value, DiagnosticInvariant::RawSimilarityInvalid))
            .transpose()?,
        matched_coverage_right: raw
            .right_matched_coverage
            .map(|value| unit(value, DiagnosticInvariant::RawSimilarityInvalid))
            .transpose()?,
    })
}

fn project_cohort_relative(relative: &CoreCohortRelative) -> Result<CohortRelative, MappingFailure> {
    let baseline_id = non_empty(
        &relative.baseline.version,
        DiagnosticInvariant::CohortRelativeInvalid,
    )?;
    let baseline_kind = match relative.baseline.kind {
        CoreBaselineKind::Empirical => BaselineKind::CohortEmpirical,
        CoreBaselineKind::PooledPrior => BaselineKind::PooledPrior,
        CoreBaselineKind::TemplateAware => BaselineKind::TemplateAwarePrior,
    };

    let robust_z = match relative.anomaly_score {
        Some(value) if value.is_finite() => Some(value),
        Some(_) => return invalid(DiagnosticInvariant::CohortRelativeInvalid),
        None => None,
    };
    let percentile = match relative.percentile {
        Some(value) if value.is_finite() && (0.0..=100.0).contains(&value) => Some(value),
        Some(_) => return invalid(DiagnosticInvariant::CohortRelativeInvalid),
        None => None,
    };
    if relative.baseline.small_cohort_caveat && percentile.is_some() {
        return invalid(DiagnosticInvariant::CohortRelativeInvalid);
    }

    Ok(CohortRelative {
        baseline_id,
        baseline_kind,
        robust_z,
        percentile,
        small_cohort_caveat: relative.baseline.small_cohort_caveat,
        contaminated_fallback: relative.baseline.contaminated
            || relative.baseline.fallback.is_some(),
    })
}

fn project_risk_assessment(
    assessment: &CoreRiskAssessment,
    pair_handoff: Option<&CorePairHandoff>,
) -> Result<RiskAssessment, MappingFailure> {
    let review_priority_band = match &assessment.band {
        Some(band) => Some(non_empty(&band.label, DiagnosticInvariant::RiskVariantInvalid)?),
        None => None,
    };
    let threshold_version = non_empty(
        &assessment.threshold_policy_version,
        DiagnosticInvariant::VersionIncomplete,
    )?;

    match &assessment.estimate {
        RiskEstimate::Calibrated(calibrated) => {
            let calibration_version = match &assessment.calibration_version {
                Some(version) => non_empty(version, DiagnosticInvariant::VersionIncomplete)?,
                None => return invalid(DiagnosticInvariant::RiskVariantInvalid),
            };
            let handoff = pair_handoff
                .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::RiskVariantInvalid))?;
            let raw_score = handoff
                .raw_score
                .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::RiskVariantInvalid))?;
            if !raw_score.is_finite() {
                return invalid(DiagnosticInvariant::RiskVariantInvalid);
            }
            if calibrated.target != "copying_positive" {
                return invalid(DiagnosticInvariant::RiskVariantInvalid);
            }
            if calibrated.applicability != ApplicabilityDomain::InDomain {
                return invalid(DiagnosticInvariant::RiskVariantInvalid);
            }
            let reference_population = non_empty(
                &calibrated.reference_population,
                DiagnosticInvariant::RiskVariantInvalid,
            )?;
            let copying_positive_likelihood =
                unit(calibrated.value, DiagnosticInvariant::RiskVariantInvalid)?;
            let base_rate = unit(calibrated.base_rate, DiagnosticInvariant::RiskVariantInvalid)?;
            let uncertainty = match &calibrated.uncertainty {
                Uncertainty::Interval {
                    lower,
                    upper,
                    confidence_level,
                } => {
                    let lower = unit(*lower, DiagnosticInvariant::RiskVariantInvalid)?;
                    let upper = unit(*upper, DiagnosticInvariant::RiskVariantInvalid)?;
                    if lower.0 > upper.0
                        || !confidence_level.is_finite()
                        || *confidence_level <= 0.0
                        || *confidence_level > 1.0
                    {
                        return invalid(DiagnosticInvariant::RiskVariantInvalid);
                    }
                    RiskUncertainty::Interval(UncertaintyInterval {
                        lower,
                        upper,
                        level: *confidence_level,
                    })
                }
                Uncertainty::Band { label } => {
                    RiskUncertainty::Band(UncertaintyBand {
                        label: non_empty(label, DiagnosticInvariant::RiskVariantInvalid)?,
                    })
                }
                Uncertainty::Undefined { .. } => {
                    return invalid(DiagnosticInvariant::RiskVariantInvalid)
                }
            };
            let support_scope = project_support_scope(&calibrated.support, true)?;

            Ok(RiskAssessment::Calibrated(CalibratedRiskAssessment {
                status: CalibratedStatus::Calibrated,
                ordinal_score: raw_score,
                review_priority_band,
                calibration_version,
                threshold_version,
                copying_positive_likelihood,
                uncertainty,
                target: CopyingPositiveTarget::CopyingPositive,
                reference_population,
                base_rate,
                support_scope,
            }))
        }
        RiskEstimate::Uncalibrated(uncalibrated) => {
            if !uncalibrated.ordinal_score.is_finite() || uncalibrated.caveat.is_empty() {
                return invalid(DiagnosticInvariant::RiskVariantInvalid);
            }
            let calibration_version = match &assessment.calibration_version {
                Some(version) => Some(non_empty(version, DiagnosticInvariant::VersionIncomplete)?),
                None => None,
            };
            Ok(RiskAssessment::Uncalibrated(UncalibratedRiskAssessment {
                status: UncalibratedStatus::Uncalibrated,
                ordinal_score: uncalibrated.ordinal_score,
                review_priority_band,
                calibration_version,
                threshold_version,
                caveats: vec![uncalibrated.caveat.clone()],
            }))
        }
    }
}

fn project_support_scope(
    support: &CoreSupportScope,
    in_domain: bool,
) -> Result<SupportScope, MappingFailure> {
    let modality = support
        .modality
        .iter()
        .map(|media_type| project_media_type(*media_type))
        .collect();
    let languages = support
        .languages
        .iter()
        .map(|language| {
            if language.is_empty() {
                return invalid(DiagnosticInvariant::RiskVariantInvalid);
            }
            Ok(NonEmptyString(language.clone()))
        })
        .collect::<Result<Vec<_>, MappingFailure>>()?;
    let length_regime = match &support.length_regime {
        Some(value) => Some(non_empty(value, DiagnosticInvariant::RiskVariantInvalid)?),
        None => None,
    };
    let cohort_size_regime = match &support.cohort_size_regime {
        Some(value) => Some(non_empty(value, DiagnosticInvariant::RiskVariantInvalid)?),
        None => None,
    };
    let assignment_family = match &support.assignment_family {
        Some(value) => Some(non_empty(value, DiagnosticInvariant::RiskVariantInvalid)?),
        None => None,
    };

    Ok(SupportScope {
        in_domain,
        support_count: support.support_count,
        modality,
        languages,
        length_regime,
        cohort_size_regime,
        assignment_family,
    })
}

fn project_alternative_explanations(
    explanations: &[CoreAlternativeExplanation],
    not_evaluated: bool,
) -> Result<Vec<AlternativeExplanation>, MappingFailure> {
    if not_evaluated && !explanations.is_empty() {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    let mut projected = Vec::with_capacity(explanations.len());
    for explanation in explanations {
        let flag = match explanation.kind {
            ExplanationKind::SharedSource => ExplanationFlag::SharedSource,
            ExplanationKind::CommonBoilerplate => ExplanationFlag::Boilerplate,
            ExplanationKind::PermittedCollaboration => ExplanationFlag::PermittedCollaboration,
            ExplanationKind::RepeatedAcrossCohort => ExplanationFlag::RepeatedAcrossCohort,
        };
        if explanation.summary.is_empty() {
            return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
        }
        let cited_registry_id = match flag {
            ExplanationFlag::SharedSource => match &explanation.registry_id {
                Some(registry_id) => Some(non_empty(
                    registry_id,
                    DiagnosticInvariant::PayloadInvariantInvalid,
                )?),
                None => return invalid(DiagnosticInvariant::PayloadInvariantInvalid),
            },
            _ => {
                if explanation.registry_id.is_some() {
                    return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
                }
                None
            }
        };
        projected.push(AlternativeExplanation {
            flag,
            confidence: unit(explanation.confidence, DiagnosticInvariant::PayloadInvariantInvalid)?,
            cited_registry_id,
            summary: Id(explanation.summary.clone()),
        });
    }

    projected.sort_by(|left, right| {
        explanation_flag_rank(&left.flag)
            .cmp(&explanation_flag_rank(&right.flag))
            .then_with(|| compare_nullable_id_last(&left.cited_registry_id, &right.cited_registry_id))
    });

    if projected.windows(2).any(|window| {
        explanation_flag_rank(&window[0].flag) == explanation_flag_rank(&window[1].flag)
            && &window[0].cited_registry_id == &window[1].cited_registry_id
    }) {
        return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
    }

    Ok(projected)
}

fn project_evidence_match(evidence: &CoreEvidenceSpanPair) -> Result<EvidenceMatch, MappingFailure> {
    let evidence_id = non_empty(&evidence.evidence_id, DiagnosticInvariant::EvidenceSpanInvalid)?;
    let left = project_evidence_span(&evidence.left, CoreSide::Left)?;
    let right = project_evidence_span(&evidence.right, CoreSide::Right)?;
    let annotations = project_evidence_annotations(&evidence.annotations)?;

    Ok(EvidenceMatch {
        evidence_id,
        left,
        right,
        annotations,
    })
}

fn project_evidence_span(
    span: &CoreRawSpan,
    expected_side: CoreSide,
) -> Result<EvidenceSpan, MappingFailure> {
    if span.side != expected_side {
        return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
    }
    if span.view.view_id.is_empty() || span.view.view_version.is_empty() {
        return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
    }

    let (provenance, chunk_id) = match &span.provenance {
        CoreSpanProvenance::Chunk(chunk) => {
            if chunk.chunk_id.is_empty() || chunk.view_range.start >= chunk.view_range.end {
                return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
            }
            (
                EvidenceProvenance::Chunk,
                Some(Id(chunk.chunk_id.clone())),
            )
        }
        CoreSpanProvenance::RawFile(raw) => {
            if raw.file_id != span.file_id || raw.content_sha256 != span.content_sha256 {
                return invalid(DiagnosticInvariant::EvidenceSpanInvalid);
            }
            (EvidenceProvenance::ExactFile, None)
        }
    };

    let byte_length = span
        .end_byte
        .checked_sub(span.start_byte)
        .filter(|length| *length > 0)
        .ok_or_else(|| MappingFailure::new(DiagnosticInvariant::EvidenceSpanBounds))?;
    if span.excerpt_byte_length != byte_length {
        return invalid(DiagnosticInvariant::EvidenceLengthMismatch);
    }

    let (location_status, line_start, column_start, line_end, column_end) =
        match &span.line_column {
            CoreLineColumn::Available {
                start_line,
                start_column,
                end_line,
                end_column,
            } => {
                if *start_line == 0 || *start_column == 0 || *end_line == 0 || *end_column == 0 {
                    return invalid(DiagnosticInvariant::EvidenceLocationInvalid);
                }
                (
                    LocationStatus::Available,
                    Some(u64::from(*start_line)),
                    Some(u64::from(*start_column)),
                    Some(u64::from(*end_line)),
                    Some(u64::from(*end_column)),
                )
            }
            CoreLineColumn::Unavailable { .. } => {
                (LocationStatus::Unavailable, None, None, None, None)
            }
        };

    Ok(EvidenceSpan {
        side: match span.side {
            CoreSide::Left => EvidenceSide::Left,
            CoreSide::Right => EvidenceSide::Right,
        },
        provenance,
        file_id: non_empty(&span.file_id, DiagnosticInvariant::EvidenceSpanInvalid)?,
        content_sha256: sha256(
            &span.content_sha256,
            DiagnosticInvariant::EvidenceSpanInvalid,
        )?,
        start_byte: span.start_byte,
        end_byte: span.end_byte,
        byte_length,
        excerpt_sha256: sha256(
            &span.excerpt_sha256,
            DiagnosticInvariant::EvidenceSpanInvalid,
        )?,
        excerpt_length: span.excerpt_byte_length,
        location_status,
        line_start,
        column_start,
        line_end,
        column_end,
        view_id: non_empty(&span.view.view_id, DiagnosticInvariant::EvidenceSpanInvalid)?,
        chunk_id,
    })
}

fn project_evidence_annotations(
    annotations: &[CoreEvidenceAnnotation],
) -> Result<Vec<EvidenceAnnotation>, MappingFailure> {
    annotations
        .iter()
        .map(|annotation| match annotation {
            CoreEvidenceAnnotation::Boilerplate => Ok(EvidenceAnnotation {
                kind: EvidenceAnnotationKind::Boilerplate,
                registry_id: None,
                collaboration_id: None,
            }),
            CoreEvidenceAnnotation::SharedSource { registry_id } => Ok(EvidenceAnnotation {
                kind: EvidenceAnnotationKind::SharedSource,
                registry_id: Some(non_empty(
                    registry_id,
                    DiagnosticInvariant::EvidenceSpanInvalid,
                )?),
                collaboration_id: None,
            }),
            CoreEvidenceAnnotation::PermittedCollaboration { collaboration_id } => {
                Ok(EvidenceAnnotation {
                    kind: EvidenceAnnotationKind::PermittedCollaboration,
                    registry_id: None,
                    collaboration_id: Some(non_empty(
                        collaboration_id,
                        DiagnosticInvariant::EvidenceSpanInvalid,
                    )?),
                })
            }
            CoreEvidenceAnnotation::RepeatedAcrossCohort => Ok(EvidenceAnnotation {
                kind: EvidenceAnnotationKind::RepeatedAcrossCohort,
                registry_id: None,
                collaboration_id: None,
            }),
        })
        .collect()
}

fn project_exclusions(
    exclusions: &[CoreExclusion],
    request: Option<&RunCreateRequest>,
) -> Result<ExclusionLedger, MappingFailure> {
    let mut items = Vec::with_capacity(exclusions.len());
    for exclusion in exclusions {
        let (owner_kind, owner_id) = match &exclusion.owner {
            CoreExclusionOwner::Submission(owner_id) => {
                (ExclusionOwnerKind::Submission, &**owner_id)
            }
            CoreExclusionOwner::SharedSource(owner_id) => {
                (ExclusionOwnerKind::SharedSource, &**owner_id)
            }
        };
        let owner_id = non_empty(owner_id, DiagnosticInvariant::ExclusionInvalid)?;
        let file_id = match &exclusion.file_id {
            Some(file_id) => Some(non_empty(file_id, DiagnosticInvariant::ExclusionInvalid)?),
            None => None,
        };
        let path = declared_path(request, &owner_kind, &owner_id, file_id.as_ref());
        let (reason, code) = project_exclusion_reason(exclusion.reason);
        items.push(ExclusionEntry {
            owner_kind,
            owner_id,
            file_id,
            path,
            reason,
            code: Code(code.to_owned()),
        });
    }

    items.sort_by(|left, right| {
        exclusion_owner_kind_rank(&left.owner_kind)
            .cmp(&exclusion_owner_kind_rank(&right.owner_kind))
            .then_with(|| left.owner_id.0.as_bytes().cmp(right.owner_id.0.as_bytes()))
            .then_with(|| compare_nullable_id_last(&left.file_id, &right.file_id))
            .then_with(|| compare_nullable_safe_path_last(&left.path, &right.path))
            .then_with(|| exclusion_reason_rank(&left.reason).cmp(&exclusion_reason_rank(&right.reason)))
            .then_with(|| left.code.0.cmp(&right.code.0))
    });

    let total = u64::try_from(items.len())
        .map_err(|_| MappingFailure::new(DiagnosticInvariant::ExclusionInvalid))?;
    Ok(ExclusionLedger { items, total })
}

fn project_exclusion_reason(reason: CoreExclusionReason) -> (ExclusionReason, &'static str) {
    match reason {
        CoreExclusionReason::UnsupportedMedia => {
            (ExclusionReason::UnsupportedMedia, "unsupported_media")
        }
        CoreExclusionReason::Unreadable => (ExclusionReason::InvalidContent, "unreadable"),
        CoreExclusionReason::UnsafePath => (ExclusionReason::InvalidContent, "unsafe_path"),
        CoreExclusionReason::Undecodable => (ExclusionReason::InvalidContent, "undecodable"),
        CoreExclusionReason::HashMismatch => (ExclusionReason::InvalidContent, "hash_mismatch"),
        CoreExclusionReason::DuplicateSubmissionId => (
            ExclusionReason::InvalidContent,
            "duplicate_submission_id",
        ),
        CoreExclusionReason::DuplicateFileId => {
            (ExclusionReason::InvalidContent, "duplicate_file_id")
        }
        CoreExclusionReason::MissingScope => (ExclusionReason::ExcludedScope, "missing_scope"),
        CoreExclusionReason::UnauthorizedCrossCohort => {
            (ExclusionReason::ExcludedScope, "unauthorized_cross_cohort")
        }
        CoreExclusionReason::Oversized => (ExclusionReason::Other, "file_too_large"),
        CoreExclusionReason::Other => (ExclusionReason::Other, "other"),
    }
}

fn declared_path(
    request: Option<&RunCreateRequest>,
    owner_kind: &ExclusionOwnerKind,
    owner_id: &Id,
    file_id: Option<&Id>,
) -> Option<SafePath> {
    let request = request?;
    let file_id = file_id?;
    let files = match owner_kind {
        ExclusionOwnerKind::Submission => request
            .submissions
            .iter()
            .find(|submission| submission.submission_id.0 == owner_id.0)
            .map(|submission| submission.files.as_slice())?,
        ExclusionOwnerKind::SharedSource => request
            .manifest
            .shared_sources
            .as_ref()?
            .iter()
            .find(|source| source.registry_id.0 == owner_id.0)
            .map(|source| source.files.as_slice())?,
    };

    let mut matches = files
        .iter()
        .filter(|file| file.file_id.0 == file_id.0)
        .map(|file| &file.path);
    let path = matches.next()?;
    if matches.next().is_some() || !is_safe_path(path) {
        return None;
    }
    Some(SafePath(path.0.clone()))
}

fn is_safe_path(path: &SafePath) -> bool {
    !path.0.is_empty()
        && !path.0.starts_with('/')
        && path.0.split('/').all(|segment| segment != "..")
}

fn project_parameters(
    parameters: &[NamedParameter],
    invariant: DiagnosticInvariant,
) -> Result<ScalarMap, MappingFailure> {
    let mut map = BTreeMap::new();
    for parameter in parameters {
        if map
            .insert(
                parameter.name.clone(),
                ScalarValue::String(parameter.value.clone()),
            )
            .is_some()
        {
            return invalid(invariant);
        }
    }
    Ok(ScalarMap(map))
}

fn project_mode(mode: ComparisonMode) -> Mode {
    match mode {
        ComparisonMode::Exhaustive => Mode::Exhaustive,
        ComparisonMode::Candidate => Mode::Candidate,
    }
}

fn project_pair_status(status: CorePairStatus) -> PairStatus {
    match status {
        CorePairStatus::Evaluated => PairStatus::Evaluated,
        CorePairStatus::Partial => PairStatus::Partial,
        CorePairStatus::NotEvaluated => PairStatus::NotEvaluated,
    }
}

fn project_reason_codes(
    reasons: &[CoverageReason],
) -> Result<Vec<ReasonCode>, MappingFailure> {
    let mut seen = [false; 6];
    let mut projected = Vec::with_capacity(reasons.len());
    for reason in reasons {
        let rank = reason.rank();
        if rank >= seen.len() || seen[rank] {
            return invalid(DiagnosticInvariant::PayloadInvariantInvalid);
        }
        seen[rank] = true;
        projected.push(match reason {
            CoverageReason::Blocking => ReasonCode::Blocking,
            CoverageReason::Budget => ReasonCode::Budget,
            CoverageReason::InvalidContent => ReasonCode::InvalidContent,
            CoverageReason::ExcludedScope => ReasonCode::ExcludedScope,
            CoverageReason::UnsupportedMedia => ReasonCode::UnsupportedMedia,
            CoverageReason::Other => ReasonCode::Other,
        });
    }
    Ok(projected)
}

fn project_media_type(media_type: CoreMediaType) -> MediaType {
    match media_type {
        CoreMediaType::Text => MediaType::Text,
        CoreMediaType::Code => MediaType::Code,
        CoreMediaType::Mixed => MediaType::Mixed,
    }
}

fn project_loaded_artifact_role(role: CoreLoadedArtifactRole) -> LoadedArtifactRole {
    match role {
        CoreLoadedArtifactRole::Encoder => LoadedArtifactRole::Encoder,
        CoreLoadedArtifactRole::Scorer => LoadedArtifactRole::Scorer,
        CoreLoadedArtifactRole::Calibration => LoadedArtifactRole::Calibration,
        CoreLoadedArtifactRole::Threshold => LoadedArtifactRole::Threshold,
    }
}

fn loaded_artifact_role_rank(role: &LoadedArtifactRole) -> u8 {
    match role {
        LoadedArtifactRole::Encoder => 0,
        LoadedArtifactRole::Scorer => 1,
        LoadedArtifactRole::Calibration => 2,
        LoadedArtifactRole::Threshold => 3,
    }
}

fn explanation_flag_rank(flag: &ExplanationFlag) -> u8 {
    match flag {
        ExplanationFlag::SharedSource => 0,
        ExplanationFlag::Boilerplate => 1,
        ExplanationFlag::PermittedCollaboration => 2,
        ExplanationFlag::RepeatedAcrossCohort => 3,
    }
}

fn exclusion_owner_kind_rank(kind: &ExclusionOwnerKind) -> u8 {
    match kind {
        ExclusionOwnerKind::Submission => 0,
        ExclusionOwnerKind::SharedSource => 1,
    }
}

fn exclusion_reason_rank(reason: &ExclusionReason) -> u8 {
    match reason {
        ExclusionReason::InvalidContent => 0,
        ExclusionReason::UnsupportedMedia => 1,
        ExclusionReason::ExcludedScope => 2,
        ExclusionReason::Other => 3,
    }
}

fn compare_nullable_id_last(left: &Option<Id>, right: &Option<Id>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left.0.as_bytes().cmp(right.0.as_bytes()),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_nullable_safe_path_last(
    left: &Option<SafePath>,
    right: &Option<SafePath>,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left.0.as_bytes().cmp(right.0.as_bytes()),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn request_languages_match_accepted(
    request: &Option<Vec<NonEmptyString>>,
    accepted: &Option<Vec<String>>,
) -> bool {
    match (request, accepted) {
        (None, None) => true,
        (Some(request), Some(accepted)) => {
            request.len() == accepted.len()
                && request
                    .iter()
                    .zip(accepted)
                    .all(|(left, right)| left.0.as_str() == right.as_str())
        }
        _ => false,
    }
}

fn request_shared_sources_match_accepted(
    request: &Option<Vec<SharedSource>>,
    accepted: &Option<Vec<crate::queue::AcceptedSharedSource>>,
) -> bool {
    match (request, accepted) {
        (None, None) => true,
        (Some(request), Some(accepted)) => {
            request.len() == accepted.len()
                && request.iter().zip(accepted).all(|(left, right)| {
                    left.registry_id.0.as_str() == right.registry_id.as_str()
                        && shared_source_provenance_literal(left.provenance)
                            == right.provenance.as_str()
                        && left.files.len() == right.files.len()
                        && left.files.iter().zip(&right.files).all(|(file, accepted)| {
                            file.file_id.0.as_str() == accepted.file_id.as_str()
                                && file.path.0.as_str() == accepted.path.as_str()
                                && file.media_type == accepted.media_type
                                && file.content_sha256.0.as_str() == accepted.content_sha256.as_str()
                        })
                })
        }
        _ => false,
    }
}

fn request_submissions_match_accepted(
    request: &[SubmissionInput],
    accepted: &[crate::queue::AcceptedSubmission],
) -> bool {
    if request.len() != accepted.len() {
        return false;
    }
    let mut accepted_by_id = BTreeMap::new();
    for submission in accepted {
        if accepted_by_id
            .insert(
                submission.submission_id.as_str(),
                submission.author_key.as_deref(),
            )
            .is_some()
        {
            return false;
        }
    }
    request.iter().all(|submission| {
        accepted_by_id
            .get(submission.submission_id.0.as_str())
            .is_some_and(|author_key| {
                *author_key == submission.author_key.as_ref().map(|key| key.0.as_str())
            })
    })
}

fn prepared_submissions_match_accepted(
    prepared: &PreparedRun,
    accepted: &[crate::queue::AcceptedSubmission],
) -> bool {
    let submissions = prepared.submissions();
    if submissions.len() != accepted.len() {
        return false;
    }
    let mut accepted_by_id = BTreeMap::new();
    for submission in accepted {
        if accepted_by_id
            .insert(
                submission.submission_id.as_str(),
                submission.author_key.as_deref(),
            )
            .is_some()
        {
            return false;
        }
    }
    submissions.iter().all(|submission| {
        accepted_by_id
            .get(submission.submission_id())
            .is_some_and(|author_key| *author_key == submission.author_key())
    })
}

fn prepared_sources_match_accepted(
    prepared: &PreparedRun,
    accepted: &Option<Vec<crate::queue::AcceptedSharedSource>>,
) -> bool {
    let sources = prepared.sources();
    match accepted {
        None => sources.is_empty(),
        Some(accepted) => {
            sources.len() == accepted.len()
                && sources.iter().zip(accepted).all(|(source, accepted)| {
                    source.registry_id() == accepted.registry_id.as_str()
                        && source.provenance() == accepted.provenance.as_str()
                })
        }
    }
}

fn handoff_shared_sources_match_request(
    core_sources: &[CoreSharedSource],
    request_sources: Option<&[SharedSource]>,
    run_id: &str,
) -> bool {
    let Some(request_sources) = request_sources else {
        return core_sources.is_empty();
    };
    core_sources.len() == request_sources.len()
        && core_sources
            .iter()
            .zip(request_sources)
            .all(|(core, request)| {
                core.registry_id.as_str() == request.registry_id.0.as_str()
                    && core.provenance.as_str()
                        == shared_source_provenance_literal(request.provenance)
                    && core.assignment_id.as_str() == run_id
                    && core.cohort_id.as_str() == run_id
                    && core.files.len() == request.files.len()
                    && core.files.iter().zip(&request.files).all(|(file, request)| {
                        file.file_id.as_str() == request.file_id.0.as_str()
                            && file.filename.as_str() == request.path.0.as_str()
                            && project_media_type(file.media_type) == request.media_type
                            && file.content_base64.as_str() == request.content_base64.as_str()
                            && file.content_sha256.as_str() == request.content_sha256.0.as_str()
                    })
            })
}

fn shared_source_provenance_literal(provenance: SharedSourceProvenance) -> &'static str {
    match provenance {
        SharedSourceProvenance::StarterFile => "starter_file",
        SharedSourceProvenance::Template => "template",
        SharedSourceProvenance::LicensedSnippet => "licensed_snippet",
        SharedSourceProvenance::CommonLibrary => "common_library",
        SharedSourceProvenance::ApprovedPriorExample => "approved_prior_example",
    }
}

fn invalid<T>(invariant: DiagnosticInvariant) -> Result<T, MappingFailure> {
    Err(MappingFailure::new(invariant))
}

fn non_empty(value: &str, invariant: DiagnosticInvariant) -> Result<Id, MappingFailure> {
    if value.is_empty() {
        invalid(invariant)
    } else {
        Ok(Id(value.to_owned()))
    }
}

fn non_empty_value(value: &str) -> bool {
    !value.is_empty()
}

fn sha256(value: &str, invariant: DiagnosticInvariant) -> Result<Sha256, MappingFailure> {
    if is_lowercase_sha256(value) {
        Ok(Sha256(value.to_owned()))
    } else {
        invalid(invariant)
    }
}

fn unit(value: f64, invariant: DiagnosticInvariant) -> Result<Unit, MappingFailure> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(Unit(value))
    } else {
        invalid(invariant)
    }
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Hasher::digest(bytes);
    let mut rendered = String::with_capacity(digest.len() * 2);
    for &byte in digest.as_slice() {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}
