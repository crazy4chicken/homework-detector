//! Replay provenance, deterministic artifact comparison, and dataset pair joins.
//!
//! The effective analysis-context digest deliberately excludes content bytes
//! and the declared input snapshot digest. Loaded artifact identities are
//! verified against the complete version manifest and bound into a separate
//! replay-provenance digest. Replay comparison refuses before inspecting run
//! outputs unless both provenance records verify and match.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256 as Hasher};

use crate::chunks::FILTERING_VERSION;
use crate::coverage::CandidateRecall;
use crate::detection::{DetectionError, PairRecord, RunArtifact};
use crate::evidence::{EvidenceSpanPair, RawSpan, Side, SpanProvenance};
use crate::input::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, CollaborationGroup, Exclusion, RunInput,
    RunManifest, VersionManifest,
};
use crate::model::EncodingResult;
use crate::pairs::{pair_id, scope_hash_state};
use crate::prepare::{PreparedRun, SnapshotSubmission};
use crate::review::Label;
use crate::risk::{
    AlternativeExplanation, CohortRelative, RawSimilarity, RiskAssessment, RiskEstimate,
    Uncertainty,
};
use crate::validation;
use crate::views::{VIEW_ID, VIEW_VERSION};
use crate::{ComparisonMode, Id, NamedParameter, Sha256};

/// Domain identifier for the effective analysis-context digest.
pub const ANALYSIS_CONTEXT_DOMAIN: &str = "homework-detector/analysis-context/v1";

/// Domain identifier for the replay-provenance digest.
pub const REPLAY_PROVENANCE_DOMAIN: &str = "homework-detector/replay-provenance/v1";

/// Frozen replay absolute tolerance.
pub const REPLAY_ATOL: f64 = 1e-6;

/// Frozen replay relative tolerance.
pub const REPLAY_RTOL: f64 = 1e-5;

fn replay_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn gate_error() -> DetectionError {
    replay_error(
        "replay_provenance_mismatch",
        "verified replay provenance or version manifest does not match",
    )
}

fn update_framed(hash: &mut Hasher, bytes: &[u8]) {
    update_u64(hash, bytes.len() as u64);
    hash.update(bytes);
}

fn update_u64(hash: &mut Hasher, value: u64) {
    hash.update(value.to_be_bytes());
}

fn update_optional_str(hash: &mut Hasher, value: Option<&str>) {
    match value {
        Some(value) => {
            update_u64(hash, 1);
            update_framed(hash, value.as_bytes());
        }
        None => update_u64(hash, 0),
    }
}

fn update_optional_u64(hash: &mut Hasher, value: Option<u64>) {
    match value {
        Some(value) => {
            update_u64(hash, 1);
            update_u64(hash, value);
        }
        None => update_u64(hash, 0),
    }
}

fn lowercase_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rendered = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn canonical_strings(values: &[String]) -> Vec<String> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    sorted
}

fn canonical_parameters(parameters: &[NamedParameter]) -> Vec<NamedParameter> {
    let mut sorted = parameters.to_vec();
    sorted.sort_by(|left, right| {
        left.name
            .as_bytes()
            .cmp(right.name.as_bytes())
            .then_with(|| left.value.as_bytes().cmp(right.value.as_bytes()))
    });
    sorted
}

fn candidate_signal_label(signal: CandidateSignal) -> &'static str {
    match signal {
        CandidateSignal::ExactHash => "exact_hash",
        CandidateSignal::LexicalFingerprint => "lexical_fingerprint",
        CandidateSignal::EncoderRetrieval => "encoder_retrieval",
    }
}

fn canonical_signals(signals: &[CandidateSignal]) -> Vec<CandidateSignal> {
    let mut sorted = signals.to_vec();
    sorted.sort_by(|left, right| {
        candidate_signal_label(*left)
            .as_bytes()
            .cmp(candidate_signal_label(*right).as_bytes())
    });
    sorted
}

fn canonical_candidate_policy(policy: &CandidatePolicy) -> CandidatePolicy {
    CandidatePolicy {
        signals: canonical_signals(&policy.signals),
        budget_pair_ceiling: policy.budget_pair_ceiling,
        blocking_policy_version: policy.blocking_policy_version.clone(),
        approximate_index: policy
            .approximate_index
            .as_ref()
            .map(|index| CandidateIndexSpec {
                version: index.version.clone(),
                parameters: canonical_parameters(&index.parameters),
            }),
    }
}

fn canonical_collaboration_groups(groups: &[CollaborationGroup]) -> Vec<CollaborationGroup> {
    let mut canonical: Vec<CollaborationGroup> = groups
        .iter()
        .map(|group| {
            let mut submission_ids = group.submission_ids.clone();
            submission_ids.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
            CollaborationGroup {
                collaboration_id: group.collaboration_id.clone(),
                submission_ids,
            }
        })
        .collect();
    canonical.sort_by(|left, right| {
        left.collaboration_id
            .as_bytes()
            .cmp(right.collaboration_id.as_bytes())
    });
    canonical
}

fn comparison_mode_label(mode: ComparisonMode) -> &'static str {
    match mode {
        ComparisonMode::Exhaustive => "exhaustive",
        ComparisonMode::Candidate => "candidate",
    }
}

/// Deterministic canonical grouping of submissions that share one non-empty
/// author key. Only the effective multi-submission member sets are retained.
fn canonical_author_groups<'a>(
    entries: impl IntoIterator<Item = (Option<&'a str>, &'a str)>,
) -> Vec<AuthorGroup> {
    let mut by_author: BTreeMap<&str, Vec<Id>> = BTreeMap::new();
    for (author_key, submission_id) in entries {
        if let Some(author_key) = author_key.filter(|key| !key.is_empty()) {
            by_author
                .entry(author_key)
                .or_default()
                .push(submission_id.to_owned());
        }
    }
    let mut groups: Vec<AuthorGroup> = by_author
        .into_values()
        .filter(|members| members.len() > 1)
        .map(|mut submission_ids| {
            submission_ids.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
            AuthorGroup { submission_ids }
        })
        .collect();
    groups.sort_by(|left, right| {
        left.submission_ids
            .iter()
            .map(String::as_str)
            .cmp(right.submission_ids.iter().map(String::as_str))
    });
    groups
}

/// Effective author grouping of one analysis context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorGroup {
    pub submission_ids: Vec<Id>,
}

/// Canonical effective version fields covered by the analysis-context digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisContextVersions {
    pub normalization_versions: Vec<String>,
    pub chunking_version: String,
    pub filtering_version: String,
    pub candidate_index_version: Option<String>,
    pub candidate_index_parameters: Vec<NamedParameter>,
    pub calibration_version: Option<String>,
    pub threshold_policy_version: String,
    pub configuration_version: String,
    pub random_seed: u64,
    pub pipeline_version: String,
    pub handoff_version: String,
    pub runtime_version: String,
}

impl AnalysisContextVersions {
    fn from_manifest(versions: &VersionManifest) -> Self {
        Self {
            normalization_versions: canonical_strings(&versions.normalization_versions),
            chunking_version: versions.chunking_version.clone(),
            filtering_version: FILTERING_VERSION.to_owned(),
            candidate_index_version: versions.candidate_index_version.clone(),
            candidate_index_parameters: canonical_parameters(&versions.candidate_index_parameters),
            calibration_version: versions.calibration_version.clone(),
            threshold_policy_version: versions.threshold_policy_version.clone(),
            configuration_version: versions.configuration_version.clone(),
            random_seed: versions.random_seed,
            pipeline_version: versions.pipeline_version.clone(),
            handoff_version: versions.handoff_version.clone(),
            runtime_version: versions.runtime_version.clone(),
        }
    }
}

/// Effective trusted membership and declared language tag of one submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionAnalysisContext {
    pub submission_id: Id,
    pub trusted_cohort_id: Id,
    pub declared_language: Option<String>,
}

/// Effective metadata of one in-scope shared source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedSourceAnalysisContext {
    pub registry_id: Id,
    pub provenance: String,
    pub assignment_id: Id,
    pub cohort_id: Id,
}

/// Canonical effective analysis context bound separately from content bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveAnalysisContext {
    pub schema_version: String,
    pub policy_version: String,
    pub run_id: Id,
    pub cohort_id: Id,
    pub assignment_id: Id,
    pub included_cohort_ids: Vec<Id>,
    pub cross_cohort_authorization_id: Option<Id>,
    pub submissions: Vec<SubmissionAnalysisContext>,
    pub author_groups: Vec<AuthorGroup>,
    pub collaboration_groups: Vec<CollaborationGroup>,
    pub shared_sources: Vec<SharedSourceAnalysisContext>,
    pub mode: ComparisonMode,
    pub candidate_policy: Option<CandidatePolicy>,
    pub versions: AnalysisContextVersions,
}

impl EffectiveAnalysisContext {
    /// Derive the effective context from a validated input without requiring
    /// the declared snapshot digest to be present or equal.
    pub fn from_input(input: &RunInput) -> Result<Self, DetectionError> {
        let scope = validation::validate(input, false)?;
        let manifest = &input.manifest;

        let mut submissions = Vec::with_capacity(input.submissions.len());
        for submission in &input.submissions {
            let trusted_cohort_id = input
                .trusted_context
                .submission_cohorts
                .get(&submission.submission_id)
                .cloned()
                .ok_or_else(|| {
                    replay_error(
                        "analysis_context_invalid",
                        "trusted submission membership is incomplete",
                    )
                })?;
            submissions.push(SubmissionAnalysisContext {
                submission_id: submission.submission_id.clone(),
                trusted_cohort_id,
                declared_language: submission.language.clone(),
            });
        }
        submissions.sort_by(|left, right| {
            left.submission_id
                .as_bytes()
                .cmp(right.submission_id.as_bytes())
        });

        let mut shared_sources: Vec<SharedSourceAnalysisContext> = manifest
            .shared_sources
            .iter()
            .map(|source| SharedSourceAnalysisContext {
                registry_id: source.registry_id.clone(),
                provenance: source.provenance.clone(),
                assignment_id: source.assignment_id.clone(),
                cohort_id: source.cohort_id.clone(),
            })
            .collect();
        shared_sources.sort_by(|left, right| {
            left.registry_id
                .as_bytes()
                .cmp(right.registry_id.as_bytes())
        });

        Ok(Self {
            schema_version: manifest.schema_version.clone(),
            policy_version: manifest.policy_version.clone(),
            run_id: manifest.run_id.clone(),
            cohort_id: scope.cohort_id,
            assignment_id: scope.assignment_id,
            included_cohort_ids: scope.included_cohort_ids,
            cross_cohort_authorization_id: scope.cross_cohort_authorization_id,
            submissions,
            author_groups: canonical_author_groups(input.submissions.iter().map(|submission| {
                (
                    submission.author_key.as_deref(),
                    submission.submission_id.as_str(),
                )
            })),
            collaboration_groups: canonical_collaboration_groups(&manifest.collaboration_groups),
            shared_sources,
            mode: manifest.mode,
            candidate_policy: manifest
                .candidate_policy
                .as_ref()
                .map(canonical_candidate_policy),
            versions: AnalysisContextVersions::from_manifest(&manifest.versions),
        })
    }

    /// Derive the effective context from an immutable prepared snapshot and
    /// its validated manifest, checking the manifest fields the snapshot
    /// retains.
    pub fn from_prepared(
        prepared: &PreparedRun,
        manifest: &RunManifest,
    ) -> Result<Self, DetectionError> {
        if manifest.schema_version.is_empty()
            || manifest.policy_version.is_empty()
            || manifest.run_id.is_empty()
        {
            return Err(replay_error(
                "analysis_context_invalid",
                "manifest identifiers and schema versions must be non-empty",
            ));
        }
        if *prepared.mode() != manifest.mode
            || !version_manifests_equivalent(prepared.versions(), &manifest.versions)
        {
            return Err(replay_error(
                "analysis_context_invalid",
                "prepared run does not match the manifest mode or versions",
            ));
        }
        let scope = prepared.scope();
        if scope.assignment_id != manifest.assignment_id || scope.cohort_id != manifest.cohort_id {
            return Err(replay_error(
                "analysis_context_invalid",
                "prepared run scope does not match the manifest",
            ));
        }
        let mut manifest_cohorts = BTreeSet::new();
        for cohort_id in &manifest.comparison_scope.cohort_ids {
            if cohort_id.is_empty() {
                return Err(replay_error(
                    "analysis_context_invalid",
                    "comparison scope cohort identifiers must be non-empty",
                ));
            }
            if !manifest_cohorts.insert(cohort_id.as_str()) {
                return Err(replay_error(
                    "analysis_context_invalid",
                    "comparison scope cohort identifiers must be unique",
                ));
            }
        }
        if !manifest_cohorts.contains(manifest.cohort_id.as_str()) {
            return Err(replay_error(
                "analysis_context_invalid",
                "manifest cohort must belong to the declared comparison scope",
            ));
        }
        let included_cohort_set: BTreeSet<&str> = scope
            .included_cohort_ids
            .iter()
            .map(String::as_str)
            .collect();
        if manifest_cohorts != included_cohort_set {
            return Err(replay_error(
                "analysis_context_invalid",
                "prepared run cohort scope does not match the manifest",
            ));
        }
        let mut prepared_cohorts = scope.included_cohort_ids.clone();
        prepared_cohorts.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        prepared_cohorts.dedup();

        let mut manifest_sources: Vec<SharedSourceAnalysisContext> = manifest
            .shared_sources
            .iter()
            .map(|source| SharedSourceAnalysisContext {
                registry_id: source.registry_id.clone(),
                provenance: source.provenance.clone(),
                assignment_id: source.assignment_id.clone(),
                cohort_id: source.cohort_id.clone(),
            })
            .collect();
        manifest_sources.sort_by(|left, right| {
            left.registry_id
                .as_bytes()
                .cmp(right.registry_id.as_bytes())
        });
        let mut prepared_sources: Vec<SharedSourceAnalysisContext> = prepared
            .sources()
            .iter()
            .map(|source| SharedSourceAnalysisContext {
                registry_id: source.registry_id().to_owned(),
                provenance: source.provenance().to_owned(),
                assignment_id: source.assignment_id().to_owned(),
                cohort_id: source.cohort_id().to_owned(),
            })
            .collect();
        prepared_sources.sort_by(|left, right| {
            left.registry_id
                .as_bytes()
                .cmp(right.registry_id.as_bytes())
        });
        if manifest_sources != prepared_sources {
            return Err(replay_error(
                "analysis_context_invalid",
                "shared-source metadata does not match the prepared snapshot",
            ));
        }

        let mut submission_cohorts = BTreeSet::new();
        for submission in prepared.submissions() {
            let cohort_id = submission.cohort_id();
            if cohort_id.is_empty() || !included_cohort_set.contains(cohort_id) {
                return Err(replay_error(
                    "analysis_context_invalid",
                    "prepared submission membership is outside the prepared cohort scope",
                ));
            }
            submission_cohorts.insert(cohort_id);
        }
        if submission_cohorts != included_cohort_set {
            return Err(replay_error(
                "analysis_context_invalid",
                "prepared submission membership must cover the declared cohort scope",
            ));
        }

        let submission_ids: BTreeSet<&str> = prepared
            .submissions()
            .iter()
            .map(SnapshotSubmission::submission_id)
            .collect();
        let mut collaboration_ids = BTreeSet::new();
        for group in &manifest.collaboration_groups {
            if group.collaboration_id.is_empty()
                || !collaboration_ids.insert(group.collaboration_id.as_str())
                || group.submission_ids.len() < 2
            {
                return Err(replay_error(
                    "analysis_context_invalid",
                    "collaboration group is malformed",
                ));
            }
            let mut members = BTreeSet::new();
            for member in &group.submission_ids {
                if member.is_empty()
                    || !submission_ids.contains(member.as_str())
                    || !members.insert(member.as_str())
                {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "collaboration group references an invalid submission",
                    ));
                }
            }
        }
        let canonical_manifest_groups =
            canonical_collaboration_groups(&manifest.collaboration_groups);
        if canonical_manifest_groups
            != canonical_collaboration_groups(prepared.collaboration_groups())
        {
            return Err(replay_error(
                "analysis_context_invalid",
                "collaboration groups do not match the prepared snapshot",
            ));
        }

        match manifest.mode {
            ComparisonMode::Exhaustive => {
                if manifest.candidate_policy.is_some()
                    || manifest.versions.candidate_index_version.is_some()
                    || !manifest.versions.candidate_index_parameters.is_empty()
                {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "exhaustive mode cannot carry candidate configuration",
                    ));
                }
            }
            ComparisonMode::Candidate => {
                let Some(policy) = manifest.candidate_policy.as_ref() else {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "candidate mode requires a candidate policy",
                    ));
                };
                let mut signals = BTreeSet::new();
                if policy.signals.len() < 2
                    || policy
                        .signals
                        .iter()
                        .any(|signal| !signals.insert(candidate_signal_label(*signal)))
                    || policy.blocking_policy_version.is_empty()
                {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "candidate policy is malformed",
                    ));
                }
                if manifest
                    .versions
                    .candidate_index_version
                    .as_deref()
                    .is_none_or(|version| version.is_empty())
                {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "candidate mode requires a candidate index version",
                    ));
                }
                if policy
                    .approximate_index
                    .as_ref()
                    .is_some_and(|index| index.version.is_empty())
                {
                    return Err(replay_error(
                        "analysis_context_invalid",
                        "candidate approximate index is malformed",
                    ));
                }
            }
        }

        let canonical_manifest_policy = manifest
            .candidate_policy
            .as_ref()
            .map(canonical_candidate_policy);
        if canonical_manifest_policy != prepared.candidate_policy().map(canonical_candidate_policy)
        {
            return Err(replay_error(
                "analysis_context_invalid",
                "candidate policy does not match the prepared snapshot",
            ));
        }

        let mut submissions: Vec<SubmissionAnalysisContext> = prepared
            .submissions()
            .iter()
            .map(|submission| SubmissionAnalysisContext {
                submission_id: submission.submission_id().to_owned(),
                trusted_cohort_id: submission.cohort_id().to_owned(),
                declared_language: submission.language().map(str::to_owned),
            })
            .collect();
        submissions.sort_by(|left, right| {
            left.submission_id
                .as_bytes()
                .cmp(right.submission_id.as_bytes())
        });

        Ok(Self {
            schema_version: manifest.schema_version.clone(),
            policy_version: manifest.policy_version.clone(),
            run_id: manifest.run_id.clone(),
            cohort_id: scope.cohort_id.clone(),
            assignment_id: scope.assignment_id.clone(),
            included_cohort_ids: prepared_cohorts,
            cross_cohort_authorization_id: scope.cross_cohort_authorization_id.clone(),
            submissions,
            author_groups: canonical_author_groups(
                prepared
                    .submissions()
                    .iter()
                    .map(|submission| (submission.author_key(), submission.submission_id())),
            ),
            collaboration_groups: canonical_manifest_groups,
            shared_sources: manifest_sources,
            mode: manifest.mode,
            candidate_policy: canonical_manifest_policy,
            versions: AnalysisContextVersions::from_manifest(&manifest.versions),
        })
    }

    /// Compute the canonical lowercase analysis-context digest.
    pub fn digest(&self) -> Sha256 {
        let mut hash = Hasher::new();
        update_framed(&mut hash, ANALYSIS_CONTEXT_DOMAIN.as_bytes());

        update_framed(&mut hash, b"scope");
        update_framed(&mut hash, self.schema_version.as_bytes());
        update_framed(&mut hash, self.policy_version.as_bytes());
        update_framed(&mut hash, self.run_id.as_bytes());
        update_framed(&mut hash, self.cohort_id.as_bytes());
        update_framed(&mut hash, self.assignment_id.as_bytes());
        update_u64(&mut hash, self.included_cohort_ids.len() as u64);
        for cohort_id in &self.included_cohort_ids {
            update_framed(&mut hash, cohort_id.as_bytes());
        }
        update_optional_str(&mut hash, self.cross_cohort_authorization_id.as_deref());

        update_framed(&mut hash, b"submissions");
        update_u64(&mut hash, self.submissions.len() as u64);
        for submission in &self.submissions {
            update_framed(&mut hash, b"submission");
            update_framed(&mut hash, submission.submission_id.as_bytes());
            update_framed(&mut hash, submission.trusted_cohort_id.as_bytes());
            update_optional_str(&mut hash, submission.declared_language.as_deref());
        }

        update_framed(&mut hash, b"author_groups");
        update_u64(&mut hash, self.author_groups.len() as u64);
        for group in &self.author_groups {
            update_framed(&mut hash, b"author_group");
            update_u64(&mut hash, group.submission_ids.len() as u64);
            for submission_id in &group.submission_ids {
                update_framed(&mut hash, submission_id.as_bytes());
            }
        }

        update_framed(&mut hash, b"collaboration_groups");
        update_u64(&mut hash, self.collaboration_groups.len() as u64);
        for group in &self.collaboration_groups {
            update_framed(&mut hash, b"collaboration_group");
            update_framed(&mut hash, group.collaboration_id.as_bytes());
            update_u64(&mut hash, group.submission_ids.len() as u64);
            for submission_id in &group.submission_ids {
                update_framed(&mut hash, submission_id.as_bytes());
            }
        }

        update_framed(&mut hash, b"shared_sources");
        update_u64(&mut hash, self.shared_sources.len() as u64);
        for source in &self.shared_sources {
            update_framed(&mut hash, b"shared_source");
            update_framed(&mut hash, source.registry_id.as_bytes());
            update_framed(&mut hash, source.provenance.as_bytes());
            update_framed(&mut hash, source.assignment_id.as_bytes());
            update_framed(&mut hash, source.cohort_id.as_bytes());
        }

        update_framed(&mut hash, b"versions");
        update_u64(&mut hash, self.versions.normalization_versions.len() as u64);
        for version in &self.versions.normalization_versions {
            update_framed(&mut hash, version.as_bytes());
        }
        update_framed(&mut hash, self.versions.chunking_version.as_bytes());
        update_framed(&mut hash, self.versions.filtering_version.as_bytes());
        update_optional_str(&mut hash, self.versions.candidate_index_version.as_deref());
        update_u64(
            &mut hash,
            self.versions.candidate_index_parameters.len() as u64,
        );
        for parameter in &self.versions.candidate_index_parameters {
            update_framed(&mut hash, parameter.name.as_bytes());
            update_framed(&mut hash, parameter.value.as_bytes());
        }
        update_optional_str(&mut hash, self.versions.calibration_version.as_deref());
        update_framed(&mut hash, self.versions.threshold_policy_version.as_bytes());
        update_framed(&mut hash, self.versions.configuration_version.as_bytes());
        update_u64(&mut hash, self.versions.random_seed);
        update_framed(&mut hash, self.versions.pipeline_version.as_bytes());
        update_framed(&mut hash, self.versions.handoff_version.as_bytes());
        update_framed(&mut hash, self.versions.runtime_version.as_bytes());

        update_framed(&mut hash, b"candidate_mode");
        update_framed(&mut hash, comparison_mode_label(self.mode).as_bytes());
        match &self.candidate_policy {
            Some(policy) => {
                update_u64(&mut hash, 1);
                update_framed(&mut hash, b"candidate_policy");
                update_u64(&mut hash, policy.signals.len() as u64);
                for signal in &policy.signals {
                    update_framed(&mut hash, candidate_signal_label(*signal).as_bytes());
                }
                update_optional_u64(&mut hash, policy.budget_pair_ceiling);
                update_framed(&mut hash, policy.blocking_policy_version.as_bytes());
                match &policy.approximate_index {
                    Some(index) => {
                        update_u64(&mut hash, 1);
                        update_framed(&mut hash, index.version.as_bytes());
                        update_u64(&mut hash, index.parameters.len() as u64);
                        for parameter in &index.parameters {
                            update_framed(&mut hash, parameter.name.as_bytes());
                            update_framed(&mut hash, parameter.value.as_bytes());
                        }
                    }
                    None => update_u64(&mut hash, 0),
                }
            }
            None => update_u64(&mut hash, 0),
        }

        lowercase_hex(hash.finalize().as_slice())
    }

    /// Build the analysis-context provenance record.
    pub fn provenance(&self) -> AnalysisContextProvenance {
        AnalysisContextProvenance::from_context(self)
    }
}

/// Effective analysis-context provenance carrying the v1 domain and digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisContextProvenance {
    pub version: Id,
    pub sha256: Sha256,
}

impl AnalysisContextProvenance {
    pub fn from_context(context: &EffectiveAnalysisContext) -> Self {
        Self {
            version: ANALYSIS_CONTEXT_DOMAIN.to_owned(),
            sha256: context.digest(),
        }
    }

    pub fn verify(&self, context: &EffectiveAnalysisContext) -> Result<(), DetectionError> {
        let expected = Self::from_context(context);
        if self != &expected {
            return Err(replay_error(
                "analysis_context_mismatch",
                "analysis context provenance does not match the effective context",
            ));
        }
        Ok(())
    }
}

fn validate_version_manifest_completeness(
    manifest: &VersionManifest,
    verified_snapshot_sha256: &str,
) -> Result<(), DetectionError> {
    if !is_lowercase_sha256(verified_snapshot_sha256)
        || manifest.input_snapshot_sha256 != verified_snapshot_sha256
    {
        return Err(replay_error(
            "replay_snapshot_mismatch",
            "verified snapshot digest does not match the version manifest",
        ));
    }
    if !is_lowercase_sha256(&manifest.encoder_artifact_sha256) {
        return Err(replay_error(
            "version_manifest_incomplete",
            "version manifest encoder artifact hash is invalid",
        ));
    }
    let required = [
        manifest.pipeline_version.as_str(),
        manifest.chunking_version.as_str(),
        manifest.encoder_artifact_id.as_str(),
        manifest.tokenizer_revision.as_str(),
        manifest.threshold_policy_version.as_str(),
        manifest.configuration_version.as_str(),
        manifest.runtime_version.as_str(),
        manifest.handoff_version.as_str(),
    ];
    if required.iter().any(|value| value.is_empty())
        || manifest.normalization_versions.is_empty()
        || manifest
            .normalization_versions
            .iter()
            .any(|version| version.is_empty())
        || manifest
            .calibration_version
            .as_deref()
            .is_some_and(|version| version.is_empty())
        || manifest
            .candidate_index_version
            .as_deref()
            .is_some_and(|version| version.is_empty())
    {
        return Err(replay_error(
            "version_manifest_incomplete",
            "version manifest is incomplete",
        ));
    }
    Ok(())
}

fn version_manifests_equivalent(left: &VersionManifest, right: &VersionManifest) -> bool {
    left.input_snapshot_sha256 == right.input_snapshot_sha256
        && left.pipeline_version == right.pipeline_version
        && canonical_strings(&left.normalization_versions)
            == canonical_strings(&right.normalization_versions)
        && left.chunking_version == right.chunking_version
        && left.candidate_index_version == right.candidate_index_version
        && canonical_parameters(&left.candidate_index_parameters)
            == canonical_parameters(&right.candidate_index_parameters)
        && left.encoder_artifact_id == right.encoder_artifact_id
        && left.encoder_artifact_sha256 == right.encoder_artifact_sha256
        && left.tokenizer_revision == right.tokenizer_revision
        && left.calibration_version == right.calibration_version
        && left.threshold_policy_version == right.threshold_policy_version
        && left.configuration_version == right.configuration_version
        && left.random_seed == right.random_seed
        && left.runtime_version == right.runtime_version
        && left.handoff_version == right.handoff_version
}

fn update_version_manifest(hash: &mut Hasher, manifest: &VersionManifest) {
    update_framed(hash, b"version_manifest");
    update_framed(hash, manifest.input_snapshot_sha256.as_bytes());
    update_framed(hash, manifest.pipeline_version.as_bytes());
    update_u64(hash, manifest.normalization_versions.len() as u64);
    for version in canonical_strings(&manifest.normalization_versions) {
        update_framed(hash, version.as_bytes());
    }
    update_framed(hash, manifest.chunking_version.as_bytes());
    update_optional_str(hash, manifest.candidate_index_version.as_deref());
    update_u64(hash, manifest.candidate_index_parameters.len() as u64);
    for parameter in canonical_parameters(&manifest.candidate_index_parameters) {
        update_framed(hash, parameter.name.as_bytes());
        update_framed(hash, parameter.value.as_bytes());
    }
    update_framed(hash, manifest.encoder_artifact_id.as_bytes());
    update_framed(hash, manifest.encoder_artifact_sha256.as_bytes());
    update_framed(hash, manifest.tokenizer_revision.as_bytes());
    update_optional_str(hash, manifest.calibration_version.as_deref());
    update_framed(hash, manifest.threshold_policy_version.as_bytes());
    update_framed(hash, manifest.configuration_version.as_bytes());
    update_u64(hash, manifest.random_seed);
    update_framed(hash, manifest.runtime_version.as_bytes());
    update_framed(hash, manifest.handoff_version.as_bytes());
}

/// Loaded artifact role. Canonical order is encoder, scorer, calibration,
/// threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LoadedArtifactRole {
    Encoder,
    Scorer,
    Calibration,
    Threshold,
}

impl LoadedArtifactRole {
    pub fn as_str(self) -> &'static str {
        match self {
            LoadedArtifactRole::Encoder => "encoder",
            LoadedArtifactRole::Scorer => "scorer",
            LoadedArtifactRole::Calibration => "calibration",
            LoadedArtifactRole::Threshold => "threshold",
        }
    }

    pub fn rank(self) -> usize {
        match self {
            LoadedArtifactRole::Encoder => 0,
            LoadedArtifactRole::Scorer => 1,
            LoadedArtifactRole::Calibration => 2,
            LoadedArtifactRole::Threshold => 3,
        }
    }
}

/// Identity and content hash of one artifact actually loaded for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedArtifact {
    pub role: LoadedArtifactRole,
    pub artifact_id: Id,
    pub artifact_sha256: Sha256,
    pub version: Id,
    /// Explicit verified encoder preprocessing metadata when declared by a
    /// pretrained snapshot encoder; absent for other encoders and roles.
    pub preprocessing: Option<String>,
    /// Explicit verified encoder pooling metadata when declared by a
    /// pretrained snapshot encoder; absent for other encoders and roles.
    pub pooling: Option<String>,
    /// Resolved pretrained runtime device (`cpu`, `cuda`, or `mps`) carried as
    /// runtime provenance; absent for non-pretrained encoders and other roles.
    /// This is not part of the encoder artifact identity or hash.
    pub device: Option<String>,
}

fn validate_loaded_artifact_fields(artifact: &LoadedArtifact) -> Result<(), DetectionError> {
    if artifact.artifact_id.is_empty()
        || artifact.version.is_empty()
        || !is_lowercase_sha256(&artifact.artifact_sha256)
    {
        return Err(replay_error(
            "replay_artifact_invalid",
            "loaded artifact identity, version, or hash is invalid",
        ));
    }
    let has_encoder_metadata = match (&artifact.preprocessing, &artifact.pooling) {
        (Some(preprocessing), Some(pooling))
            if !preprocessing.is_empty() && !pooling.is_empty() =>
        {
            true
        }
        (None, None) => false,
        _ => {
            return Err(replay_error(
                "replay_artifact_invalid",
                "loaded artifact preprocessing/pooling metadata is invalid",
            ));
        }
    };
    if has_encoder_metadata && artifact.role != LoadedArtifactRole::Encoder {
        return Err(replay_error(
            "replay_artifact_invalid",
            "only the encoder artifact may carry preprocessing/pooling metadata",
        ));
    }
    if let Some(device) = &artifact.device {
        if artifact.role != LoadedArtifactRole::Encoder
            || !crate::model::is_resolved_runtime_device(device)
        {
            return Err(replay_error(
                "replay_artifact_invalid",
                "resolved pretrained runtime device is invalid for this artifact role",
            ));
        }
    }
    Ok(())
}

fn canonical_artifacts(
    artifacts: &[LoadedArtifact],
) -> Result<Vec<LoadedArtifact>, DetectionError> {
    let mut roles = BTreeSet::new();
    for artifact in artifacts {
        validate_loaded_artifact_fields(artifact)?;
        if !roles.insert(artifact.role) {
            return Err(replay_error(
                "replay_artifact_duplicate_role",
                "loaded artifact roles must be unique",
            ));
        }
    }
    let mut sorted = artifacts.to_vec();
    sorted.sort_by_key(|artifact| artifact.role.rank());
    Ok(sorted)
}

fn verify_artifacts_against_manifest(
    artifacts: &[LoadedArtifact],
    manifest: &VersionManifest,
) -> Result<(), DetectionError> {
    let mut calibration: Option<&LoadedArtifact> = None;
    for artifact in artifacts {
        match artifact.role {
            LoadedArtifactRole::Encoder => {
                if artifact.artifact_id != manifest.encoder_artifact_id
                    || artifact.artifact_sha256 != manifest.encoder_artifact_sha256
                {
                    return Err(replay_error(
                        "replay_artifact_mismatch",
                        "encoder artifact does not match the version manifest",
                    ));
                }
            }
            LoadedArtifactRole::Scorer => {}
            LoadedArtifactRole::Calibration => {
                calibration = Some(artifact);
            }
            LoadedArtifactRole::Threshold => {
                if artifact.version != manifest.threshold_policy_version {
                    return Err(replay_error(
                        "replay_artifact_mismatch",
                        "threshold artifact version does not match the version manifest",
                    ));
                }
            }
        }
    }
    match (manifest.calibration_version.as_deref(), calibration) {
        (Some(version), Some(artifact)) => {
            if version.is_empty() || artifact.version.as_str() != version {
                return Err(replay_error(
                    "replay_artifact_mismatch",
                    "calibration artifact version does not match the version manifest",
                ));
            }
        }
        (Some(_), None) => {
            return Err(replay_error(
                "replay_artifact_mismatch",
                "declared calibration artifact is not loaded",
            ));
        }
        (None, Some(_)) => {
            return Err(replay_error(
                "replay_artifact_mismatch",
                "calibration artifact is loaded without a declared version",
            ));
        }
        (None, None) => {}
    }
    Ok(())
}

/// Replay provenance binding snapshot, effective analysis context, complete
/// version manifest, canonical loaded artifact identities, and the bound
/// runtime identity when supplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayProvenance {
    pub context: AnalysisContextProvenance,
    pub artifacts: Vec<LoadedArtifact>,
    pub replay_provenance_sha256: Sha256,
    pub runtime: Option<String>,
}

fn compute_replay_provenance_sha256(
    verified_snapshot_sha256: &str,
    manifest: &VersionManifest,
    context_sha256: &str,
    sorted_artifacts: &[LoadedArtifact],
) -> Sha256 {
    let mut hash = Hasher::new();
    update_framed(&mut hash, REPLAY_PROVENANCE_DOMAIN.as_bytes());
    update_framed(&mut hash, b"input_snapshot_sha256");
    update_framed(&mut hash, verified_snapshot_sha256.as_bytes());
    update_framed(&mut hash, b"analysis_context_sha256");
    update_framed(&mut hash, context_sha256.as_bytes());
    update_version_manifest(&mut hash, manifest);
    update_framed(&mut hash, b"loaded_artifacts");
    update_u64(&mut hash, sorted_artifacts.len() as u64);
    for artifact in sorted_artifacts {
        update_framed(&mut hash, artifact.role.as_str().as_bytes());
        update_framed(&mut hash, artifact.artifact_id.as_bytes());
        update_framed(&mut hash, artifact.artifact_sha256.as_bytes());
        update_framed(&mut hash, artifact.version.as_bytes());
        if let Some(preprocessing) = &artifact.preprocessing {
            update_framed(&mut hash, b"encoder_preprocessing");
            update_framed(&mut hash, preprocessing.as_bytes());
        }
        if let Some(pooling) = &artifact.pooling {
            update_framed(&mut hash, b"encoder_pooling");
            update_framed(&mut hash, pooling.as_bytes());
        }
        if let Some(device) = &artifact.device {
            update_framed(&mut hash, b"encoder_device");
            update_framed(&mut hash, device.as_bytes());
        }
    }
    lowercase_hex(hash.finalize().as_slice())
}

/// Chain an optional bound runtime identity into an already computed replay
/// provenance digest so runtime binding is covered without retaining the
/// snapshot or manifest. An unbound provenance keeps the base digest unchanged.
fn apply_replay_runtime_binding(base_sha256: &str, runtime: Option<&str>) -> Sha256 {
    let Some(runtime) = runtime else {
        return base_sha256.to_owned();
    };
    let mut hash = Hasher::new();
    update_framed(&mut hash, REPLAY_PROVENANCE_DOMAIN.as_bytes());
    update_framed(&mut hash, b"runtime_bound");
    update_framed(&mut hash, base_sha256.as_bytes());
    update_framed(&mut hash, b"runtime_version");
    update_framed(&mut hash, runtime.as_bytes());
    lowercase_hex(hash.finalize().as_slice())
}

/// Compute the canonical replay-provenance digest after verifying the
/// snapshot, context hash format, manifest completeness, and loaded artifacts.
pub fn replay_provenance_sha256(
    verified_snapshot_sha256: &str,
    manifest: &VersionManifest,
    context_sha256: &str,
    loaded_artifacts: &[LoadedArtifact],
) -> Result<Sha256, DetectionError> {
    validate_version_manifest_completeness(manifest, verified_snapshot_sha256)?;
    if !is_lowercase_sha256(context_sha256) {
        return Err(replay_error(
            "analysis_context_mismatch",
            "analysis context digest must be a lowercase SHA-256 digest",
        ));
    }
    let artifacts = canonical_artifacts(loaded_artifacts)?;
    verify_artifacts_against_manifest(&artifacts, manifest)?;
    Ok(compute_replay_provenance_sha256(
        verified_snapshot_sha256,
        manifest,
        context_sha256,
        &artifacts,
    ))
}

impl ReplayProvenance {
    /// Build verified replay provenance from a prepared run and artifact manifest.
    pub fn from_prepared(
        prepared: &PreparedRun,
        manifest: &RunManifest,
        loaded_artifacts: &[LoadedArtifact],
    ) -> Result<Self, DetectionError> {
        let snapshot = prepared
            .verify_input_snapshot_sha256()
            .map_err(|_| gate_error())?;
        if manifest.versions.input_snapshot_sha256 != snapshot {
            return Err(gate_error());
        }
        let context = EffectiveAnalysisContext::from_prepared(prepared, manifest)
            .map_err(|_| gate_error())?;
        Self::from_verified_parts(&snapshot, &manifest.versions, &context, loaded_artifacts)
    }

    /// Build verified replay provenance from already verified snapshot and
    /// effective analysis-context inputs.
    pub fn from_verified_parts(
        verified_snapshot_sha256: &str,
        manifest: &VersionManifest,
        context: &EffectiveAnalysisContext,
        loaded_artifacts: &[LoadedArtifact],
    ) -> Result<Self, DetectionError> {
        validate_version_manifest_completeness(manifest, verified_snapshot_sha256)?;
        if context.versions != AnalysisContextVersions::from_manifest(manifest) {
            return Err(replay_error(
                "analysis_context_mismatch",
                "effective analysis context versions do not match the version manifest",
            ));
        }
        let artifacts = canonical_artifacts(loaded_artifacts)?;
        verify_artifacts_against_manifest(&artifacts, manifest)?;
        let context_provenance = AnalysisContextProvenance::from_context(context);
        let replay_sha = compute_replay_provenance_sha256(
            verified_snapshot_sha256,
            manifest,
            &context_provenance.sha256,
            &artifacts,
        );
        Ok(Self {
            context: context_provenance,
            artifacts,
            replay_provenance_sha256: replay_sha,
            runtime: None,
        })
    }

    /// Bind the actual runtime identity into this provenance and its digest.
    /// Binding is accepted once for a verified provenance; an empty runtime and
    /// a second rebinding are rejected.
    pub fn bind_runtime(&mut self, runtime: &str) -> Result<(), DetectionError> {
        if runtime.is_empty() {
            return Err(replay_error(
                "replay_artifact_invalid",
                "runtime identity must be non-empty",
            ));
        }
        if self.runtime.is_some() {
            return Err(replay_error(
                "replay_provenance_mismatch",
                "runtime identity is already bound",
            ));
        }
        if !is_lowercase_sha256(&self.replay_provenance_sha256) {
            return Err(replay_error(
                "replay_provenance_mismatch",
                "replay provenance digest is malformed",
            ));
        }
        let bound = apply_replay_runtime_binding(&self.replay_provenance_sha256, Some(runtime));
        self.runtime = Some(runtime.to_owned());
        self.replay_provenance_sha256 = bound;
        Ok(())
    }

    /// Verify this replay provenance against a verified snapshot digest, a
    /// complete version manifest, and the artifacts actually loaded.
    pub fn verify(
        &self,
        verified_snapshot_sha256: &str,
        manifest: &VersionManifest,
        actually_loaded_artifacts: &[LoadedArtifact],
    ) -> Result<(), DetectionError> {
        validate_version_manifest_completeness(manifest, verified_snapshot_sha256)?;
        if self.context.version != ANALYSIS_CONTEXT_DOMAIN
            || !is_lowercase_sha256(&self.context.sha256)
        {
            return Err(replay_error(
                "analysis_context_mismatch",
                "analysis context provenance is malformed",
            ));
        }
        let canonical_loaded = canonical_artifacts(actually_loaded_artifacts)?;
        if self.artifacts != canonical_loaded {
            return Err(replay_error(
                "replay_artifact_mismatch",
                "loaded artifact identities do not match replay provenance",
            ));
        }
        verify_artifacts_against_manifest(&self.artifacts, manifest)?;
        if !is_lowercase_sha256(&self.replay_provenance_sha256) {
            return Err(replay_error(
                "replay_provenance_mismatch",
                "replay provenance digest is malformed",
            ));
        }
        let base = compute_replay_provenance_sha256(
            verified_snapshot_sha256,
            manifest,
            &self.context.sha256,
            &self.artifacts,
        );
        let expected = apply_replay_runtime_binding(&base, self.runtime.as_deref());
        if self.replay_provenance_sha256 != expected {
            return Err(replay_error(
                "replay_provenance_mismatch",
                "replay provenance digest does not verify",
            ));
        }
        Ok(())
    }

    /// Verify both the recorded context digest and the replay binding.
    pub fn verify_with_context(
        &self,
        verified_snapshot_sha256: &str,
        manifest: &VersionManifest,
        context: &EffectiveAnalysisContext,
        actually_loaded_artifacts: &[LoadedArtifact],
    ) -> Result<(), DetectionError> {
        self.context.verify(context).map_err(|_| gate_error())?;
        self.verify(
            verified_snapshot_sha256,
            manifest,
            actually_loaded_artifacts,
        )
        .map_err(|_| gate_error())
    }

    /// Verify replay provenance against an immutable prepared run.
    pub fn verify_for_prepared(
        &self,
        prepared: &PreparedRun,
        manifest: &RunManifest,
        actually_loaded_artifacts: &[LoadedArtifact],
    ) -> Result<(), DetectionError> {
        let snapshot = prepared
            .verify_input_snapshot_sha256()
            .map_err(|_| gate_error())?;
        if manifest.versions.input_snapshot_sha256 != snapshot {
            return Err(gate_error());
        }
        let context = EffectiveAnalysisContext::from_prepared(prepared, manifest)
            .map_err(|_| gate_error())?;
        self.context.verify(&context).map_err(|_| gate_error())?;
        self.verify(&snapshot, &manifest.versions, actually_loaded_artifacts)
            .map_err(|_| gate_error())
    }
}

/// Numeric comparison state for one replay value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumericStatus {
    Match,
    OutsideTolerance,
    NonFinite,
}

fn numeric_f64_status(left: f64, right: f64) -> NumericStatus {
    if !left.is_finite() || !right.is_finite() {
        return NumericStatus::NonFinite;
    }
    let difference = (left - right).abs();
    let bound = REPLAY_ATOL + REPLAY_RTOL * left.abs().max(right.abs());
    if difference <= bound {
        NumericStatus::Match
    } else {
        NumericStatus::OutsideTolerance
    }
}

fn numeric_f32_status(left: f32, right: f32) -> NumericStatus {
    if !left.is_finite() || !right.is_finite() {
        return NumericStatus::NonFinite;
    }
    numeric_f64_status(f64::from(left), f64::from(right))
}

fn combine_numeric(statuses: impl IntoIterator<Item = NumericStatus>) -> NumericStatus {
    let mut combined = NumericStatus::Match;
    for status in statuses {
        match status {
            NumericStatus::Match => {}
            NumericStatus::NonFinite => return NumericStatus::NonFinite,
            NumericStatus::OutsideTolerance => combined = NumericStatus::OutsideTolerance,
        }
    }
    combined
}

fn optional_numeric_status(left: Option<f64>, right: Option<f64>) -> NumericStatus {
    match (left, right) {
        (None, None) => NumericStatus::Match,
        (Some(left), Some(right)) => numeric_f64_status(left, right),
        _ => NumericStatus::OutsideTolerance,
    }
}

/// Exact structural comparison helper: equality is required without tolerance.
pub fn exact_equal<T: PartialEq + ?Sized>(left: &T, right: &T) -> bool {
    left == right
}

/// Check a finite f64 value using `atol = 1e-6` and `rtol = 1e-5`.
/// Non-finite values never match.
pub fn f64_within_tolerance(left: f64, right: f64) -> bool {
    numeric_f64_status(left, right) == NumericStatus::Match
}

/// Check a finite f32 value using the same combined tolerance rule.
/// Non-finite values never match.
pub fn f32_within_tolerance(left: f32, right: f32) -> bool {
    numeric_f32_status(left, right) == NumericStatus::Match
}

/// Compare ordered finite f64 slices with the combined tolerance rule.
pub fn f64_slice_within_tolerance(left: &[f64], right: &[f64]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(&left, &right)| f64_within_tolerance(left, right))
}

/// Compare ordered finite f32 slices with the combined tolerance rule.
pub fn f32_slice_within_tolerance(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(&left, &right)| f32_within_tolerance(left, right))
}

/// Compare optional finite f64 values; presence must match exactly.
pub fn optional_f64_within_tolerance(left: Option<f64>, right: Option<f64>) -> bool {
    optional_numeric_status(left, right) == NumericStatus::Match
}

/// Compare ordered embedding vectors with finite tolerance and exact length.
pub fn embedding_vectors_match(left: &[f32], right: &[f32]) -> bool {
    f32_slice_within_tolerance(left, right)
}

/// Comparison checks for ordered encoding results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodingComparison {
    pub artifact_identity_match: bool,
    pub chunk_identifiers_match: bool,
    pub vector_lengths_match: bool,
    pub numeric_values_match: bool,
    pub invalid_non_finite: bool,
    pub matched: bool,
    pub mismatched_chunk_id: Option<Id>,
}

/// Compare encoder artifact provenance, chunk IDs/order, vector lengths, and
/// finite vector values under the combined tolerance rule.
pub fn compare_encoding_results(
    left: &EncodingResult,
    right: &EncodingResult,
) -> EncodingComparison {
    let artifact_identity_match = left.artifact_id == right.artifact_id
        && left.artifact_sha256 == right.artifact_sha256
        && !left.artifact_id.is_empty()
        && is_lowercase_sha256(&left.artifact_sha256)
        && is_lowercase_sha256(&right.artifact_sha256);
    let same_count = left.embeddings.len() == right.embeddings.len();
    let mut chunk_identifiers_match = same_count;
    let mut vector_lengths_match = same_count;
    let mut numeric_values_match = same_count;
    let mut invalid_non_finite = false;
    let mut mismatched_chunk_id: Option<Id> = None;
    let shared = left.embeddings.len().min(right.embeddings.len());
    for index in 0..shared {
        let left_embedding = &left.embeddings[index];
        let right_embedding = &right.embeddings[index];
        if left_embedding.chunk_id != right_embedding.chunk_id {
            chunk_identifiers_match = false;
            if mismatched_chunk_id.is_none() {
                mismatched_chunk_id = Some(left_embedding.chunk_id.clone());
            }
        }
        if left_embedding.vector.len() != right_embedding.vector.len() {
            vector_lengths_match = false;
            numeric_values_match = false;
            continue;
        }
        for (&left_value, &right_value) in left_embedding.vector.iter().zip(&right_embedding.vector)
        {
            match numeric_f32_status(left_value, right_value) {
                NumericStatus::Match => {}
                NumericStatus::OutsideTolerance => numeric_values_match = false,
                NumericStatus::NonFinite => {
                    invalid_non_finite = true;
                    numeric_values_match = false;
                }
            }
        }
    }
    if !same_count && mismatched_chunk_id.is_none() {
        mismatched_chunk_id = left
            .embeddings
            .get(shared)
            .map(|embedding| embedding.chunk_id.clone())
            .or_else(|| {
                right
                    .embeddings
                    .get(shared)
                    .map(|embedding| embedding.chunk_id.clone())
            });
    }
    let matched = artifact_identity_match
        && chunk_identifiers_match
        && vector_lengths_match
        && numeric_values_match
        && !invalid_non_finite;
    EncodingComparison {
        artifact_identity_match,
        chunk_identifiers_match,
        vector_lengths_match,
        numeric_values_match,
        invalid_non_finite,
        matched,
        mismatched_chunk_id,
    }
}

/// Mismatch classes reported by replay comparison diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayMismatchClass {
    SnapshotDigest,
    AnalysisContextDigest,
    VersionManifest,
    ConfigurationVersion,
    LoadedArtifacts,
    CoverageCounts,
    CoverageReasonBreakdown,
    CoverageMetadata,
    PairSetOrdering,
    PairIdentifiers,
    PairScopeMode,
    PairRank,
    PairTieBreaker,
    PairStatus,
    PairReasonCodes,
    RawSimilarityExact,
    RawSimilarityNumeric,
    CohortRelativeBaseline,
    CohortRelativeNumeric,
    RiskExact,
    RiskNumeric,
    ExplanationExact,
    ExplanationNumeric,
    ExplanationStatus,
    Evidence,
    VersionReferences,
    BaselineMetadata,
    GroupSummary,
    Exclusions,
    AuditSequence,
    AuditActor,
    AuditActionTarget,
    HandoffMetadata,
    HandoffComponents,
    PairHandoff,
    InvalidNumericValue,
}

/// Mismatch diagnostic with a typed class, IDs, and a static detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayMismatch {
    pub class: ReplayMismatchClass,
    pub pair_id: Option<Id>,
    pub evidence_id: Option<Id>,
    pub group_id: Option<Id>,
    pub audit_sequence: Option<u64>,
    pub detail: &'static str,
}

impl ReplayMismatch {
    pub fn plain(class: ReplayMismatchClass, detail: &'static str) -> Self {
        Self {
            class,
            pair_id: None,
            evidence_id: None,
            group_id: None,
            audit_sequence: None,
            detail,
        }
    }

    pub fn pair(class: ReplayMismatchClass, pair_id: &str, detail: &'static str) -> Self {
        Self {
            class,
            pair_id: Some(pair_id.to_owned()),
            evidence_id: None,
            group_id: None,
            audit_sequence: None,
            detail,
        }
    }

    fn evidence(
        class: ReplayMismatchClass,
        pair_id: &str,
        evidence_id: Option<&str>,
        detail: &'static str,
    ) -> Self {
        Self {
            class,
            pair_id: Some(pair_id.to_owned()),
            evidence_id: evidence_id.map(str::to_owned),
            group_id: None,
            audit_sequence: None,
            detail,
        }
    }

    fn group(class: ReplayMismatchClass, group_id: Option<&str>, detail: &'static str) -> Self {
        Self {
            class,
            pair_id: None,
            evidence_id: None,
            group_id: group_id.map(str::to_owned),
            audit_sequence: None,
            detail,
        }
    }

    fn audit(class: ReplayMismatchClass, sequence: Option<u64>, detail: &'static str) -> Self {
        Self {
            class,
            pair_id: None,
            evidence_id: None,
            group_id: None,
            audit_sequence: sequence,
            detail,
        }
    }
}

/// Result of comparing two artifacts whose replay provenance already matched.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayComparison {
    pub matched: bool,
    pub snapshot_digest_match: bool,
    pub analysis_context_digest_match: bool,
    pub version_manifest_match: bool,
    pub configuration_version_match: bool,
    pub loaded_artifact_identity_match: bool,
    pub coverage_counts_match: bool,
    pub coverage_reason_breakdown_match: bool,
    pub coverage_metadata_match: bool,
    pub pair_set_and_ordering_match: bool,
    pub pair_identifiers_match: bool,
    pub pair_scope_and_mode_match: bool,
    pub pair_ranks_match: bool,
    pub pair_tie_breakers_match: bool,
    pub pair_statuses_match: bool,
    pub pair_reason_codes_match: bool,
    pub pair_raw_similarity_match: bool,
    pub pair_cohort_relative_and_baseline_match: bool,
    pub pair_risk_match: bool,
    pub pair_explanations_match: bool,
    pub pair_explanation_status_match: bool,
    pub pair_evidence_match: bool,
    pub pair_version_references_match: bool,
    pub baseline_metadata_match: bool,
    pub group_summary_match: bool,
    pub exclusions_match: bool,
    pub audit_sequence_match: bool,
    pub audit_actor_match: bool,
    pub audit_action_and_target_match: bool,
    pub handoff_metadata_match: bool,
    pub handoff_components_match: bool,
    pub pair_handoffs_match: bool,
    pub mismatches: Vec<ReplayMismatch>,
}

impl ReplayComparison {
    fn matched_provenance() -> Self {
        Self {
            matched: false,
            snapshot_digest_match: true,
            analysis_context_digest_match: true,
            version_manifest_match: true,
            configuration_version_match: true,
            loaded_artifact_identity_match: true,
            coverage_counts_match: true,
            coverage_reason_breakdown_match: true,
            coverage_metadata_match: true,
            pair_set_and_ordering_match: true,
            pair_identifiers_match: true,
            pair_scope_and_mode_match: true,
            pair_ranks_match: true,
            pair_tie_breakers_match: true,
            pair_statuses_match: true,
            pair_reason_codes_match: true,
            pair_raw_similarity_match: true,
            pair_cohort_relative_and_baseline_match: true,
            pair_risk_match: true,
            pair_explanations_match: true,
            pair_explanation_status_match: true,
            pair_evidence_match: true,
            pair_version_references_match: true,
            baseline_metadata_match: true,
            group_summary_match: true,
            exclusions_match: true,
            audit_sequence_match: true,
            audit_actor_match: true,
            audit_action_and_target_match: true,
            handoff_metadata_match: true,
            handoff_components_match: true,
            pair_handoffs_match: true,
            mismatches: Vec::new(),
        }
    }

    fn all_checks_match(&self) -> bool {
        self.snapshot_digest_match
            && self.analysis_context_digest_match
            && self.version_manifest_match
            && self.configuration_version_match
            && self.loaded_artifact_identity_match
            && self.coverage_counts_match
            && self.coverage_reason_breakdown_match
            && self.coverage_metadata_match
            && self.pair_set_and_ordering_match
            && self.pair_identifiers_match
            && self.pair_scope_and_mode_match
            && self.pair_ranks_match
            && self.pair_tie_breakers_match
            && self.pair_statuses_match
            && self.pair_reason_codes_match
            && self.pair_raw_similarity_match
            && self.pair_cohort_relative_and_baseline_match
            && self.pair_risk_match
            && self.pair_explanations_match
            && self.pair_explanation_status_match
            && self.pair_evidence_match
            && self.pair_version_references_match
            && self.baseline_metadata_match
            && self.group_summary_match
            && self.exclusions_match
            && self.audit_sequence_match
            && self.audit_actor_match
            && self.audit_action_and_target_match
            && self.handoff_metadata_match
            && self.handoff_components_match
            && self.pair_handoffs_match
    }

    pub fn finalize(mut self) -> Self {
        self.matched = self.all_checks_match() && self.mismatches.is_empty();
        self
    }
}

/// Input side for gated artifact replay comparison.
#[derive(Clone, Copy, Debug)]
pub struct ReplayRunInput<'a> {
    pub prepared: &'a PreparedRun,
    pub artifact: &'a RunArtifact,
    pub provenance: &'a ReplayProvenance,
    pub loaded_artifacts: &'a [LoadedArtifact],
}

impl<'a> ReplayRunInput<'a> {
    pub fn new(
        prepared: &'a PreparedRun,
        artifact: &'a RunArtifact,
        provenance: &'a ReplayProvenance,
        loaded_artifacts: &'a [LoadedArtifact],
    ) -> Self {
        Self {
            prepared,
            artifact,
            provenance,
            loaded_artifacts,
        }
    }
}

fn verified_run_snapshot(input: ReplayRunInput<'_>) -> Result<String, DetectionError> {
    let snapshot = input
        .prepared
        .verify_input_snapshot_sha256()
        .map_err(|_| gate_error())?;
    if input.artifact.manifest.versions.input_snapshot_sha256 != snapshot {
        return Err(gate_error());
    }
    let context = EffectiveAnalysisContext::from_prepared(input.prepared, &input.artifact.manifest)
        .map_err(|_| gate_error())?;
    input
        .provenance
        .context
        .verify(&context)
        .map_err(|_| gate_error())?;
    input
        .provenance
        .verify(
            &snapshot,
            &input.artifact.manifest.versions,
            input.loaded_artifacts,
        )
        .map_err(|_| gate_error())?;
    Ok(snapshot)
}

fn candidate_recall_matches(left: &CandidateRecall, right: &CandidateRecall) -> bool {
    match (left, right) {
        (
            CandidateRecall::Validated {
                estimate: left_estimate,
                lower: left_lower,
                upper: left_upper,
                confidence_level: left_confidence,
                reference: left_reference,
            },
            CandidateRecall::Validated {
                estimate: right_estimate,
                lower: right_lower,
                upper: right_upper,
                confidence_level: right_confidence,
                reference: right_reference,
            },
        ) => {
            f64_within_tolerance(*left_estimate, *right_estimate)
                && f64_within_tolerance(*left_lower, *right_lower)
                && f64_within_tolerance(*left_upper, *right_upper)
                && f64_within_tolerance(*left_confidence, *right_confidence)
                && left_reference == right_reference
        }
        (
            CandidateRecall::Unknown {
                method_version: left_method,
                blind_spots: left_blind_spots,
            },
            CandidateRecall::Unknown {
                method_version: right_method,
                blind_spots: right_blind_spots,
            },
        ) => left_method == right_method && left_blind_spots == right_blind_spots,
        _ => false,
    }
}

fn compare_raw_similarity(
    left: Option<&RawSimilarity>,
    right: Option<&RawSimilarity>,
) -> (bool, NumericStatus) {
    match (left, right) {
        (None, None) => (true, NumericStatus::Match),
        (Some(left), Some(right)) => {
            let exact = left.matched_chunk_pairs == right.matched_chunk_pairs
                && left.exact_match == right.exact_match;
            let numeric = combine_numeric([
                numeric_f64_status(
                    left.localized_match_strength,
                    right.localized_match_strength,
                ),
                optional_numeric_status(left.left_matched_coverage, right.left_matched_coverage),
                optional_numeric_status(left.right_matched_coverage, right.right_matched_coverage),
                numeric_f64_status(left.spatial_distribution, right.spatial_distribution),
            ]);
            (exact, numeric)
        }
        _ => (false, NumericStatus::Match),
    }
}

fn compare_cohort_relative(
    left: Option<&CohortRelative>,
    right: Option<&CohortRelative>,
) -> (bool, NumericStatus, bool) {
    match (left, right) {
        (None, None) => (true, NumericStatus::Match, false),
        (Some(left), Some(right)) => {
            let baseline_differs = left.baseline != right.baseline;
            let exact = !baseline_differs && left.leave_cluster_out == right.leave_cluster_out;
            let numeric = combine_numeric([
                optional_numeric_status(left.anomaly_score, right.anomaly_score),
                optional_numeric_status(left.percentile, right.percentile),
            ]);
            (exact, numeric, baseline_differs)
        }
        _ => (false, NumericStatus::Match, true),
    }
}

fn compare_uncertainty(left: &Uncertainty, right: &Uncertainty) -> (bool, NumericStatus) {
    match (left, right) {
        (
            Uncertainty::Interval {
                lower: left_lower,
                upper: left_upper,
                confidence_level: left_confidence,
            },
            Uncertainty::Interval {
                lower: right_lower,
                upper: right_upper,
                confidence_level: right_confidence,
            },
        ) => (
            true,
            combine_numeric([
                numeric_f64_status(*left_lower, *right_lower),
                numeric_f64_status(*left_upper, *right_upper),
                numeric_f64_status(*left_confidence, *right_confidence),
            ]),
        ),
        (Uncertainty::Band { label: left_label }, Uncertainty::Band { label: right_label }) => {
            (left_label == right_label, NumericStatus::Match)
        }
        (
            Uncertainty::Undefined {
                reason: left_reason,
            },
            Uncertainty::Undefined {
                reason: right_reason,
            },
        ) => (left_reason == right_reason, NumericStatus::Match),
        _ => (false, NumericStatus::Match),
    }
}

fn compare_risk_assessment(
    left: Option<&RiskAssessment>,
    right: Option<&RiskAssessment>,
) -> (bool, NumericStatus) {
    match (left, right) {
        (None, None) => (true, NumericStatus::Match),
        (Some(left), Some(right)) => {
            let mut exact = left.band == right.band
                && left.calibration_version == right.calibration_version
                && left.threshold_policy_version == right.threshold_policy_version
                && left.small_cohort_caveat == right.small_cohort_caveat;
            let mut numeric_statuses = Vec::new();
            match (&left.estimate, &right.estimate) {
                (RiskEstimate::Calibrated(left_est), RiskEstimate::Calibrated(right_est)) => {
                    exact &= left_est.target == right_est.target
                        && left_est.reference_population == right_est.reference_population
                        && left_est.applicability == right_est.applicability
                        && left_est.support == right_est.support;
                    numeric_statuses
                        .push(numeric_f64_status(left_est.base_rate, right_est.base_rate));
                    numeric_statuses.push(numeric_f64_status(left_est.value, right_est.value));
                    let (uncertainty_exact, uncertainty_numeric) =
                        compare_uncertainty(&left_est.uncertainty, &right_est.uncertainty);
                    exact &= uncertainty_exact;
                    numeric_statuses.push(uncertainty_numeric);
                }
                (RiskEstimate::Uncalibrated(left_est), RiskEstimate::Uncalibrated(right_est)) => {
                    exact &= left_est.caveat == right_est.caveat
                        && left_est.small_cohort_caveat == right_est.small_cohort_caveat;
                    numeric_statuses.push(numeric_f64_status(
                        left_est.ordinal_score,
                        right_est.ordinal_score,
                    ));
                }
                _ => {
                    exact = false;
                }
            }
            (exact, combine_numeric(numeric_statuses))
        }
        _ => (false, NumericStatus::Match),
    }
}

fn compare_explanations(
    left: &[AlternativeExplanation],
    right: &[AlternativeExplanation],
) -> (bool, NumericStatus) {
    let mut exact = left.len() == right.len();
    let mut numeric_statuses = Vec::new();
    for (left_item, right_item) in left.iter().zip(right) {
        exact &= left_item.kind == right_item.kind
            && left_item.registry_id == right_item.registry_id
            && left_item.collaboration_id == right_item.collaboration_id
            && left_item.evidence_ids == right_item.evidence_ids
            && left_item.summary == right_item.summary;
        numeric_statuses.push(numeric_f64_status(
            left_item.confidence,
            right_item.confidence,
        ));
    }
    (exact, combine_numeric(numeric_statuses))
}

fn exclusions_match(left: &[Exclusion], right: &[Exclusion]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left_item, right_item)| {
            left_item.owner == right_item.owner
                && left_item.file_id == right_item.file_id
                && left_item.reason == right_item.reason
        })
}

fn compare_verified_artifacts(left: &RunArtifact, right: &RunArtifact) -> ReplayComparison {
    let mut comparison = ReplayComparison::matched_provenance();

    let left_coverage = &left.coverage;
    let right_coverage = &right.coverage;
    if left_coverage.eligible_pairs != right_coverage.eligible_pairs
        || left_coverage.candidate_pairs != right_coverage.candidate_pairs
        || left_coverage.evaluated_pairs != right_coverage.evaluated_pairs
        || left_coverage.partial_pairs != right_coverage.partial_pairs
        || left_coverage.not_evaluated_pairs != right_coverage.not_evaluated_pairs
    {
        comparison.coverage_counts_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::CoverageCounts,
            "coverage counts differ",
        ));
    }
    if left_coverage.not_evaluated_by_reason != right_coverage.not_evaluated_by_reason {
        comparison.coverage_reason_breakdown_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::CoverageReasonBreakdown,
            "coverage reason breakdown differs",
        ));
    }
    let coverage_metadata_ok = left_coverage.scope == right_coverage.scope
        && left_coverage.mode == right_coverage.mode
        && left_coverage.complete == right_coverage.complete
        && left_coverage.inclusion_rules == right_coverage.inclusion_rules
        && left_coverage.enumeration_rule == right_coverage.enumeration_rule
        && left_coverage.approximation == right_coverage.approximation
        && candidate_recall_matches(&left_coverage.recall, &right_coverage.recall);
    if !coverage_metadata_ok {
        comparison.coverage_metadata_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::CoverageMetadata,
            "coverage metadata or recall differs",
        ));
    }

    let left_order: Vec<&str> = left
        .pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect();
    let right_order: Vec<&str> = right
        .pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect();
    if left_order != right_order {
        comparison.pair_set_and_ordering_match = false;
        let differing_id = left_order
            .iter()
            .zip(&right_order)
            .find(|(left_id, right_id)| left_id != right_id)
            .and_then(|(left_id, _)| Some(*left_id))
            .or_else(|| left_order.get(right_order.len()).copied())
            .or_else(|| right_order.get(left_order.len()).copied());
        let mismatch = match differing_id {
            Some(pair_id) => ReplayMismatch::pair(
                ReplayMismatchClass::PairSetOrdering,
                pair_id,
                "pair set or ordering differs",
            ),
            None => ReplayMismatch::plain(
                ReplayMismatchClass::PairSetOrdering,
                "pair set or ordering differs",
            ),
        };
        comparison.mismatches.push(mismatch);
    }
    let mut left_sorted = left_order.clone();
    left_sorted.sort_by(|left_id, right_id| left_id.as_bytes().cmp(right_id.as_bytes()));
    let mut right_sorted = right_order.clone();
    right_sorted.sort_by(|left_id, right_id| left_id.as_bytes().cmp(right_id.as_bytes()));
    if left_sorted != right_sorted {
        comparison.pair_identifiers_match = false;
        let differing_id = left_sorted
            .iter()
            .zip(&right_sorted)
            .find(|(left_id, right_id)| left_id != right_id)
            .and_then(|(left_id, _)| Some(*left_id))
            .or_else(|| left_sorted.get(right_sorted.len()).copied())
            .or_else(|| right_sorted.get(left_sorted.len()).copied());
        let mismatch = match differing_id {
            Some(pair_id) => ReplayMismatch::pair(
                ReplayMismatchClass::PairIdentifiers,
                pair_id,
                "pair identifiers differ",
            ),
            None => ReplayMismatch::plain(
                ReplayMismatchClass::PairIdentifiers,
                "pair identifiers differ",
            ),
        };
        comparison.mismatches.push(mismatch);
    }
    let mut left_by_id: BTreeMap<&str, &PairRecord> = BTreeMap::new();
    let mut duplicate_left = false;
    for pair in &left.pairs {
        if left_by_id.insert(pair.pair_id.as_str(), pair).is_some() {
            duplicate_left = true;
        }
    }
    let mut right_by_id: BTreeMap<&str, &PairRecord> = BTreeMap::new();
    let mut duplicate_right = false;
    for pair in &right.pairs {
        if right_by_id.insert(pair.pair_id.as_str(), pair).is_some() {
            duplicate_right = true;
        }
    }
    if duplicate_left || duplicate_right {
        comparison.pair_identifiers_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::PairIdentifiers,
            "duplicate pair identifiers",
        ));
    }
    for (pair_id, left_pair) in &left_by_id {
        let Some(right_pair) = right_by_id.get(pair_id) else {
            continue;
        };
        if left_pair.scope != right_pair.scope || left_pair.mode != right_pair.mode {
            comparison.pair_scope_and_mode_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairScopeMode,
                pair_id,
                "pair scope or mode differs",
            ));
        }
        if left_pair.rank != right_pair.rank {
            comparison.pair_ranks_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairRank,
                pair_id,
                "pair rank differs",
            ));
        }
        if left_pair.tie_breaker != right_pair.tie_breaker {
            comparison.pair_tie_breakers_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairTieBreaker,
                pair_id,
                "pair tie-breaker differs",
            ));
        }
        if left_pair.status != right_pair.status {
            comparison.pair_statuses_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairStatus,
                pair_id,
                "pair status differs",
            ));
        }
        if left_pair.reason_codes != right_pair.reason_codes {
            comparison.pair_reason_codes_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::PairReasonCodes,
                pair_id,
                "pair reason codes differ",
            ));
        }
        let (raw_exact, raw_numeric) = compare_raw_similarity(
            left_pair.raw_similarity.as_ref(),
            right_pair.raw_similarity.as_ref(),
        );
        if !raw_exact {
            comparison.pair_raw_similarity_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::RawSimilarityExact,
                pair_id,
                "raw similarity exact fields differ",
            ));
        }
        if raw_numeric != NumericStatus::Match {
            comparison.pair_raw_similarity_match = false;
            let class = if raw_numeric == NumericStatus::NonFinite {
                ReplayMismatchClass::InvalidNumericValue
            } else {
                ReplayMismatchClass::RawSimilarityNumeric
            };
            comparison.mismatches.push(ReplayMismatch::pair(
                class,
                pair_id,
                "raw similarity numeric value differs",
            ));
        }
        let (cohort_exact, cohort_numeric, baseline_differs) = compare_cohort_relative(
            left_pair.cohort_relative.as_ref(),
            right_pair.cohort_relative.as_ref(),
        );
        if baseline_differs {
            comparison.baseline_metadata_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::BaselineMetadata,
                pair_id,
                "baseline metadata differs",
            ));
        }
        if !cohort_exact {
            comparison.pair_cohort_relative_and_baseline_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::CohortRelativeBaseline,
                pair_id,
                "cohort-relative exact metadata differs",
            ));
        }
        if cohort_numeric != NumericStatus::Match {
            comparison.pair_cohort_relative_and_baseline_match = false;
            let class = if cohort_numeric == NumericStatus::NonFinite {
                ReplayMismatchClass::InvalidNumericValue
            } else {
                ReplayMismatchClass::CohortRelativeNumeric
            };
            comparison.mismatches.push(ReplayMismatch::pair(
                class,
                pair_id,
                "cohort-relative numeric value differs",
            ));
        }
        let (risk_exact, risk_numeric) =
            compare_risk_assessment(left_pair.risk.as_ref(), right_pair.risk.as_ref());
        if !risk_exact {
            comparison.pair_risk_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::RiskExact,
                pair_id,
                "risk exact fields differ",
            ));
        }
        if risk_numeric != NumericStatus::Match {
            comparison.pair_risk_match = false;
            let class = if risk_numeric == NumericStatus::NonFinite {
                ReplayMismatchClass::InvalidNumericValue
            } else {
                ReplayMismatchClass::RiskNumeric
            };
            comparison.mismatches.push(ReplayMismatch::pair(
                class,
                pair_id,
                "risk numeric value differs",
            ));
        }
        let (explanations_exact, explanations_numeric) =
            compare_explanations(&left_pair.explanations, &right_pair.explanations);
        if !explanations_exact {
            comparison.pair_explanations_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::ExplanationExact,
                pair_id,
                "explanation exact fields differ",
            ));
        }
        if explanations_numeric != NumericStatus::Match {
            comparison.pair_explanations_match = false;
            let class = if explanations_numeric == NumericStatus::NonFinite {
                ReplayMismatchClass::InvalidNumericValue
            } else {
                ReplayMismatchClass::ExplanationNumeric
            };
            comparison.mismatches.push(ReplayMismatch::pair(
                class,
                pair_id,
                "explanation confidence differs",
            ));
        }
        if left_pair.explanation_status != right_pair.explanation_status {
            comparison.pair_explanation_status_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::ExplanationStatus,
                pair_id,
                "explanation status differs",
            ));
        }
        if left_pair.evidence != right_pair.evidence {
            comparison.pair_evidence_match = false;
            let differing_index = left_pair
                .evidence
                .iter()
                .zip(&right_pair.evidence)
                .position(|(left_evidence, right_evidence)| left_evidence != right_evidence)
                .unwrap_or(left_pair.evidence.len().min(right_pair.evidence.len()));
            let evidence_id = left_pair
                .evidence
                .get(differing_index)
                .map(|evidence| evidence.evidence_id.as_str())
                .or_else(|| {
                    right_pair
                        .evidence
                        .get(differing_index)
                        .map(|evidence| evidence.evidence_id.as_str())
                });
            comparison.mismatches.push(ReplayMismatch::evidence(
                ReplayMismatchClass::Evidence,
                pair_id,
                evidence_id,
                "pair evidence differs",
            ));
        }
        if left_pair.versions != right_pair.versions {
            comparison.pair_version_references_match = false;
            comparison.mismatches.push(ReplayMismatch::pair(
                ReplayMismatchClass::VersionReferences,
                pair_id,
                "pair version references differ",
            ));
        }
    }

    if left.groups != right.groups {
        comparison.group_summary_match = false;
        let differing_group_id = if left.groups.len() == right.groups.len() {
            left.groups
                .iter()
                .zip(&right.groups)
                .find(|(left_group, right_group)| left_group != right_group)
                .map(|(left_group, _)| left_group.group_id.as_str())
        } else {
            left.groups
                .get(left.groups.len().min(right.groups.len()))
                .or_else(|| right.groups.get(left.groups.len().min(right.groups.len())))
                .map(|group| group.group_id.as_str())
        };
        comparison.mismatches.push(ReplayMismatch::group(
            ReplayMismatchClass::GroupSummary,
            differing_group_id,
            "group summary differs",
        ));
    }

    if !exclusions_match(&left.exclusions, &right.exclusions) {
        comparison.exclusions_match = false;
        comparison.mismatches.push(ReplayMismatch::plain(
            ReplayMismatchClass::Exclusions,
            "exclusions differ",
        ));
    }

    let same_audit_length = left.audit_log.len() == right.audit_log.len();
    let mut audit_sequence_ok = same_audit_length;
    let mut audit_actor_ok = same_audit_length;
    let mut audit_action_ok = same_audit_length;
    let mut first_sequence_mismatch: Option<u64> = None;
    let mut first_actor_mismatch: Option<u64> = None;
    let mut first_action_mismatch: Option<u64> = None;
    for (left_entry, right_entry) in left.audit_log.iter().zip(&right.audit_log) {
        if left_entry.sequence != right_entry.sequence {
            audit_sequence_ok = false;
            if first_sequence_mismatch.is_none() {
                first_sequence_mismatch = Some(left_entry.sequence);
            }
        }
        if left_entry.actor_id != right_entry.actor_id {
            audit_actor_ok = false;
            if first_actor_mismatch.is_none() {
                first_actor_mismatch = Some(left_entry.sequence);
            }
        }
        if left_entry.action != right_entry.action || left_entry.target_id != right_entry.target_id
        {
            audit_action_ok = false;
            if first_action_mismatch.is_none() {
                first_action_mismatch = Some(left_entry.sequence);
            }
        }
    }
    if !same_audit_length {
        let shared = left.audit_log.len().min(right.audit_log.len());
        let extra_sequence = left
            .audit_log
            .get(shared)
            .map(|entry| entry.sequence)
            .or_else(|| right.audit_log.get(shared).map(|entry| entry.sequence));
        first_sequence_mismatch = extra_sequence;
        first_actor_mismatch = extra_sequence;
        first_action_mismatch = extra_sequence;
    }
    if !audit_sequence_ok || !same_audit_length {
        comparison.audit_sequence_match = false;
        comparison.mismatches.push(ReplayMismatch::audit(
            ReplayMismatchClass::AuditSequence,
            first_sequence_mismatch,
            "audit sequence differs",
        ));
    }
    if !audit_actor_ok || !same_audit_length {
        comparison.audit_actor_match = false;
        comparison.mismatches.push(ReplayMismatch::audit(
            ReplayMismatchClass::AuditActor,
            first_actor_mismatch,
            "audit actor differs",
        ));
    }
    if !audit_action_ok || !same_audit_length {
        comparison.audit_action_and_target_match = false;
        comparison.mismatches.push(ReplayMismatch::audit(
            ReplayMismatchClass::AuditActionTarget,
            first_action_mismatch,
            "audit action or target differs",
        ));
    }

    comparison.finalize()
}

/// Compare two run artifacts only after both replay provenances verify and
/// their snapshot, context, version manifest, and artifact identities match.
pub fn compare_run_artifacts(
    left: ReplayRunInput<'_>,
    right: ReplayRunInput<'_>,
) -> Result<ReplayComparison, DetectionError> {
    let left_snapshot = verified_run_snapshot(left)?;
    let right_snapshot = verified_run_snapshot(right)?;
    if left_snapshot != right_snapshot
        || left.provenance.context != right.provenance.context
        || !version_manifests_equivalent(
            &left.artifact.manifest.versions,
            &right.artifact.manifest.versions,
        )
        || left.artifact.manifest.versions.configuration_version
            != right.artifact.manifest.versions.configuration_version
        || left.provenance.artifacts != right.provenance.artifacts
        || left.provenance.replay_provenance_sha256 != right.provenance.replay_provenance_sha256
        || left.provenance.runtime != right.provenance.runtime
    {
        return Err(gate_error());
    }
    Ok(compare_verified_artifacts(left.artifact, right.artifact))
}

/// Dataset split labels in the unchanged six-field exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatasetSplit {
    Train,
    Calibration,
    Test,
}

impl DatasetSplit {
    pub fn as_str(self) -> &'static str {
        match self {
            DatasetSplit::Train => "train",
            DatasetSplit::Calibration => "calibration",
            DatasetSplit::Test => "test",
        }
    }
}

/// One unchanged six-field dataset exchange row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetExchangeRow {
    pub example_id: Id,
    pub left_id: Id,
    pub right_id: Id,
    pub label: Label,
    pub split: DatasetSplit,
    pub source_group_id: Id,
}

/// Verified run scope bound into a dataset pair join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetJoinScope {
    pub input_snapshot_sha256: Sha256,
    pub assignment_id: Id,
    pub included_cohort_ids: Vec<Id>,
}

/// Mapping of one exchange example to its canonical scoped pair and sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetPairJoinEntry {
    pub example_id: Id,
    pub pair_id: Id,
    pub exchange_left_id: Id,
    pub exchange_right_id: Id,
    pub canonical_left_submission_id: Id,
    pub canonical_right_submission_id: Id,
    /// Canonical side corresponding to the exchange's left side label.
    pub exchange_left_side: Side,
    /// Canonical side corresponding to the exchange's right side label.
    pub exchange_right_side: Side,
}

impl DatasetPairJoinEntry {
    pub fn reversed(&self) -> bool {
        self.exchange_left_side == Side::Right
    }

    pub fn canonical_side_for_exchange_side(&self, exchange_side: Side) -> Side {
        match exchange_side {
            Side::Left => self.exchange_left_side,
            Side::Right => self.exchange_right_side,
        }
    }

    pub fn exchange_side_for_canonical_side(&self, canonical_side: Side) -> Side {
        if canonical_side == self.exchange_left_side {
            Side::Left
        } else {
            Side::Right
        }
    }

    pub fn exchange_submission_id(&self, exchange_side: Side) -> &str {
        match exchange_side {
            Side::Left => &self.exchange_left_id,
            Side::Right => &self.exchange_right_id,
        }
    }

    pub fn canonical_submission_id(&self, canonical_side: Side) -> &str {
        match canonical_side {
            Side::Left => &self.canonical_left_submission_id,
            Side::Right => &self.canonical_right_submission_id,
        }
    }
}

/// Resolved file-aware side of one joined span after verifying the snapshot file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedJoinSpan {
    pub example_id: Id,
    pub pair_id: Id,
    pub exchange_side: Side,
    pub canonical_side: Side,
    pub submission_id: Id,
    pub file_id: Id,
    pub content_sha256: Sha256,
    pub file_byte_length: u64,
}

/// Verified canonical evidence pair resolved through a dataset join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedJoinedEvidence {
    pub example_id: Id,
    pub pair_id: Id,
    pub left: ResolvedJoinSpan,
    pub right: ResolvedJoinSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SnapshotFileIdentity {
    content_sha256: Sha256,
    decoded_byte_length: u64,
}

/// File-aware join from six-field exchange rows to canonical scoped pairs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetPairJoin {
    scope: DatasetJoinScope,
    entries: BTreeMap<Id, DatasetPairJoinEntry>,
    files: BTreeMap<Id, BTreeMap<Id, SnapshotFileIdentity>>,
}

fn build_file_index(prepared: &PreparedRun) -> BTreeMap<Id, BTreeMap<Id, SnapshotFileIdentity>> {
    let mut files = BTreeMap::new();
    for submission in prepared.submissions() {
        let mut submission_files = BTreeMap::new();
        for file in submission.files() {
            submission_files.insert(
                file.file_id().to_owned(),
                SnapshotFileIdentity {
                    content_sha256: file.content_sha256().to_owned(),
                    decoded_byte_length: file.decoded_byte_length() as u64,
                },
            );
        }
        files.insert(submission.submission_id().to_owned(), submission_files);
    }
    files
}

impl DatasetPairJoin {
    /// Build a join from verified prepared snapshot rows and six-field exchange rows.
    pub fn from_prepared(
        prepared: &PreparedRun,
        exchange: &[DatasetExchangeRow],
    ) -> Result<Self, DetectionError> {
        let snapshot = prepared.verify_input_snapshot_sha256()?;
        let run_scope = prepared.scope();
        let mut included_cohort_ids = run_scope.included_cohort_ids.clone();
        included_cohort_ids.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        included_cohort_ids.dedup();
        let scope = DatasetJoinScope {
            input_snapshot_sha256: snapshot,
            assignment_id: run_scope.assignment_id.clone(),
            included_cohort_ids,
        };
        let scope_hasher = scope_hash_state(run_scope);
        let submission_ids: BTreeSet<&str> = prepared
            .submissions()
            .iter()
            .map(SnapshotSubmission::submission_id)
            .collect();
        let mut entries = BTreeMap::new();
        for row in exchange {
            if row.example_id.is_empty()
                || row.left_id.is_empty()
                || row.right_id.is_empty()
                || row.source_group_id.is_empty()
            {
                return Err(replay_error(
                    "dataset_join_invalid_row",
                    "dataset exchange row identifiers must be non-empty",
                ));
            }
            if row.left_id == row.right_id {
                return Err(replay_error(
                    "dataset_join_self_pair",
                    "dataset exchange row must reference two distinct submissions",
                ));
            }
            if !submission_ids.contains(row.left_id.as_str())
                || !submission_ids.contains(row.right_id.as_str())
            {
                return Err(replay_error(
                    "dataset_join_submission_not_found",
                    "dataset exchange row references a submission outside the verified run",
                ));
            }
            if entries.contains_key(&row.example_id) {
                return Err(replay_error(
                    "dataset_join_duplicate_example",
                    "dataset exchange example identifiers must be unique",
                ));
            }
            let joined_pair_id = pair_id(&scope_hasher, &row.left_id, &row.right_id);
            let (canonical_left_submission_id, canonical_right_submission_id) =
                if row.left_id.as_bytes() <= row.right_id.as_bytes() {
                    (row.left_id.clone(), row.right_id.clone())
                } else {
                    (row.right_id.clone(), row.left_id.clone())
                };
            let exchange_left_side = if row.left_id == canonical_left_submission_id {
                Side::Left
            } else {
                Side::Right
            };
            let exchange_right_side = match exchange_left_side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            };
            let entry = DatasetPairJoinEntry {
                example_id: row.example_id.clone(),
                pair_id: joined_pair_id,
                exchange_left_id: row.left_id.clone(),
                exchange_right_id: row.right_id.clone(),
                canonical_left_submission_id,
                canonical_right_submission_id,
                exchange_left_side,
                exchange_right_side,
            };
            entries.insert(row.example_id.clone(), entry);
        }
        let files = build_file_index(prepared);
        Ok(Self {
            scope,
            entries,
            files,
        })
    }

    pub fn scope(&self) -> &DatasetJoinScope {
        &self.scope
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> impl Iterator<Item = &DatasetPairJoinEntry> + '_ {
        self.entries.values()
    }

    pub fn entry(&self, example_id: &str) -> Result<&DatasetPairJoinEntry, DetectionError> {
        self.entries.get(example_id).ok_or_else(|| {
            replay_error(
                "dataset_join_example_not_found",
                "dataset example is not part of the verified join",
            )
        })
    }

    pub fn pair_id_for_example(&self, example_id: &str) -> Result<&str, DetectionError> {
        Ok(self.entry(example_id)?.pair_id.as_str())
    }

    pub fn verify_scope(
        &self,
        input_snapshot_sha256: &str,
        assignment_id: &str,
        included_cohort_ids: &[Id],
    ) -> Result<(), DetectionError> {
        if !is_lowercase_sha256(input_snapshot_sha256)
            || input_snapshot_sha256 != self.scope.input_snapshot_sha256
        {
            return Err(replay_error(
                "dataset_join_scope_mismatch",
                "dataset join snapshot digest does not match",
            ));
        }
        if assignment_id.is_empty() || assignment_id != self.scope.assignment_id {
            return Err(replay_error(
                "dataset_join_scope_mismatch",
                "dataset join assignment does not match",
            ));
        }
        if included_cohort_ids.is_empty()
            || included_cohort_ids
                .iter()
                .any(|cohort_id| cohort_id.is_empty())
        {
            return Err(replay_error(
                "dataset_join_scope_mismatch",
                "dataset join cohort set is invalid",
            ));
        }
        let mut canonical: Vec<&str> = included_cohort_ids.iter().map(String::as_str).collect();
        canonical.sort_unstable();
        canonical.dedup();
        let expected: Vec<&str> = self
            .scope
            .included_cohort_ids
            .iter()
            .map(String::as_str)
            .collect();
        if canonical != expected {
            return Err(replay_error(
                "dataset_join_scope_mismatch",
                "dataset join cohort set does not match",
            ));
        }
        Ok(())
    }

    pub fn verify_prepared_scope(&self, prepared: &PreparedRun) -> Result<(), DetectionError> {
        let snapshot = prepared.verify_input_snapshot_sha256()?;
        self.verify_scope(
            &snapshot,
            &prepared.scope().assignment_id,
            &prepared.scope().included_cohort_ids,
        )
    }

    pub fn canonical_side_for_exchange_side(
        &self,
        example_id: &str,
        exchange_side: Side,
    ) -> Result<Side, DetectionError> {
        Ok(self
            .entry(example_id)?
            .canonical_side_for_exchange_side(exchange_side))
    }

    pub fn exchange_side_for_canonical_side(
        &self,
        example_id: &str,
        canonical_side: Side,
    ) -> Result<Side, DetectionError> {
        Ok(self
            .entry(example_id)?
            .exchange_side_for_canonical_side(canonical_side))
    }

    pub fn presentation_submission_id(
        &self,
        example_id: &str,
        exchange_side: Side,
    ) -> Result<&str, DetectionError> {
        Ok(self
            .entry(example_id)?
            .exchange_submission_id(exchange_side))
    }

    pub fn canonical_submission_id(
        &self,
        example_id: &str,
        canonical_side: Side,
    ) -> Result<&str, DetectionError> {
        Ok(self
            .entry(example_id)?
            .canonical_submission_id(canonical_side))
    }

    fn verified_file_identity(
        &self,
        submission_id: &str,
        file_id: &str,
        content_sha256: &str,
    ) -> Result<(Sha256, u64), DetectionError> {
        if file_id.is_empty() || !is_lowercase_sha256(content_sha256) {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "evidence requires a file identifier and verified lowercase content hash",
            ));
        }
        let files = self.files.get(submission_id).ok_or_else(|| {
            replay_error(
                "dataset_join_evidence_rejected",
                "evidence side submission is not in the verified snapshot",
            )
        })?;
        let identity = files.get(file_id).ok_or_else(|| {
            replay_error(
                "dataset_join_evidence_rejected",
                "evidence file is not in the verified snapshot for that side",
            )
        })?;
        if identity.content_sha256 != content_sha256 {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "evidence content hash does not match the verified snapshot file",
            ));
        }
        Ok((
            identity.content_sha256.clone(),
            identity.decoded_byte_length,
        ))
    }

    fn resolve_span(
        &self,
        entry: &DatasetPairJoinEntry,
        exchange_side: Side,
        canonical_side: Side,
        file_id: &str,
        content_sha256: &str,
    ) -> Result<ResolvedJoinSpan, DetectionError> {
        let submission_id = entry.canonical_submission_id(canonical_side);
        let (verified_sha256, decoded_byte_length) =
            self.verified_file_identity(submission_id, file_id, content_sha256)?;
        Ok(ResolvedJoinSpan {
            example_id: entry.example_id.clone(),
            pair_id: entry.pair_id.clone(),
            exchange_side,
            canonical_side,
            submission_id: submission_id.to_owned(),
            file_id: file_id.to_owned(),
            content_sha256: verified_sha256,
            file_byte_length: decoded_byte_length,
        })
    }

    /// Resolve an exchange-oriented span file reference to its canonical side
    /// and owning submission after verifying the file hash against the snapshot.
    pub fn resolve_exchange_span(
        &self,
        example_id: &str,
        exchange_side: Side,
        file_id: &str,
        content_sha256: &str,
    ) -> Result<ResolvedJoinSpan, DetectionError> {
        let entry = self.entry(example_id)?;
        let canonical_side = entry.canonical_side_for_exchange_side(exchange_side);
        self.resolve_span(
            entry,
            exchange_side,
            canonical_side,
            file_id,
            content_sha256,
        )
    }

    /// Resolve a canonical-oriented span file reference through the join.
    pub fn resolve_canonical_span(
        &self,
        example_id: &str,
        canonical_side: Side,
        file_id: &str,
        content_sha256: &str,
    ) -> Result<ResolvedJoinSpan, DetectionError> {
        let entry = self.entry(example_id)?;
        let exchange_side = entry.exchange_side_for_canonical_side(canonical_side);
        self.resolve_span(
            entry,
            exchange_side,
            canonical_side,
            file_id,
            content_sha256,
        )
    }

    /// Verify a canonical evidence pair against the joined pair and snapshot
    /// files before any evidence-offset comparison or IoU calculation.
    pub fn verify_canonical_evidence(
        &self,
        example_id: &str,
        evidence: &EvidenceSpanPair,
    ) -> Result<VerifiedJoinedEvidence, DetectionError> {
        let entry = self.entry(example_id)?;
        if evidence.left.side != Side::Left || evidence.right.side != Side::Right {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "canonical evidence spans must carry left and right sides",
            ));
        }
        if evidence.evidence_id
            != crate::evidence::evidence_id(&entry.pair_id, &evidence.left, &evidence.right)
        {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "evidence identifier does not match the joined pair and spans",
            ));
        }
        let left = self.resolve_canonical_span(
            example_id,
            Side::Left,
            &evidence.left.file_id,
            &evidence.left.content_sha256,
        )?;
        let right = self.resolve_canonical_span(
            example_id,
            Side::Right,
            &evidence.right.file_id,
            &evidence.right.content_sha256,
        )?;
        if evidence.left.view != evidence.right.view
            || evidence.left.view.view_id != VIEW_ID
            || evidence.left.view.view_version != VIEW_VERSION
        {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "canonical evidence spans must carry the current matching view",
            ));
        }
        validate_joined_span(&evidence.left, left.file_byte_length)?;
        validate_joined_span(&evidence.right, right.file_byte_length)?;
        match (&evidence.left.provenance, &evidence.right.provenance) {
            (SpanProvenance::Chunk(left_provenance), SpanProvenance::Chunk(right_provenance)) => {
                if left_provenance.chunk_id.is_empty()
                    || right_provenance.chunk_id.is_empty()
                    || left_provenance.view_range.start >= left_provenance.view_range.end
                    || right_provenance.view_range.start >= right_provenance.view_range.end
                {
                    return Err(replay_error(
                        "dataset_join_evidence_rejected",
                        "canonical chunk evidence provenance is malformed",
                    ));
                }
            }
            (
                SpanProvenance::RawFile(left_provenance),
                SpanProvenance::RawFile(right_provenance),
            ) => {
                if left_provenance.file_id != evidence.left.file_id
                    || left_provenance.content_sha256 != evidence.left.content_sha256
                    || right_provenance.file_id != evidence.right.file_id
                    || right_provenance.content_sha256 != evidence.right.content_sha256
                    || evidence.left.content_sha256 != evidence.right.content_sha256
                {
                    return Err(replay_error(
                        "dataset_join_evidence_rejected",
                        "canonical full-file evidence provenance does not match",
                    ));
                }
            }
            _ => {
                return Err(replay_error(
                    "dataset_join_evidence_rejected",
                    "canonical evidence provenance kinds must match",
                ));
            }
        }
        Ok(VerifiedJoinedEvidence {
            example_id: entry.example_id.clone(),
            pair_id: entry.pair_id.clone(),
            left,
            right,
        })
    }

    /// Remap canonical evidence left/right presentation labels through the
    /// join. When the exchange row is reversed, spans swap presentation sides
    /// while canonical evidence identity, file references, and offsets remain
    /// unchanged.
    pub fn remap_canonical_evidence_for_presentation(
        &self,
        example_id: &str,
        evidence: &EvidenceSpanPair,
    ) -> Result<EvidenceSpanPair, DetectionError> {
        let verified = self.verify_canonical_evidence(example_id, evidence)?;
        let entry = self.entry(example_id)?;
        if verified.example_id != entry.example_id {
            return Err(replay_error(
                "dataset_join_example_not_found",
                "dataset example is not part of the verified join",
            ));
        }
        if !entry.reversed() {
            return Ok(evidence.clone());
        }
        let mut left = evidence.right.clone();
        left.side = Side::Left;
        let mut right = evidence.left.clone();
        right.side = Side::Right;
        Ok(EvidenceSpanPair {
            evidence_id: evidence.evidence_id.clone(),
            left,
            right,
            annotations: evidence.annotations.clone(),
        })
    }
}

fn validate_joined_span(span: &RawSpan, file_byte_length: u64) -> Result<(), DetectionError> {
    if span.start_byte >= span.end_byte || span.end_byte > file_byte_length {
        return Err(replay_error(
            "dataset_join_evidence_rejected",
            "evidence offsets are invalid for the verified joined file",
        ));
    }
    if span.excerpt_byte_length != span.end_byte - span.start_byte
        || !is_lowercase_sha256(&span.excerpt_sha256)
    {
        return Err(replay_error(
            "dataset_join_evidence_rejected",
            "evidence excerpt metadata is invalid for the verified joined span",
        ));
    }
    if let SpanProvenance::RawFile(provenance) = &span.provenance {
        if provenance.file_id != span.file_id
            || provenance.content_sha256 != span.content_sha256
            || span.start_byte != 0
            || span.end_byte != file_byte_length
        {
            return Err(replay_error(
                "dataset_join_evidence_rejected",
                "evidence full-file provenance does not cover the verified joined file",
            ));
        }
    }
    Ok(())
}
