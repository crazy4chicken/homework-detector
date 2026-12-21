use std::collections::BTreeSet;

use crate::detection::DetectionError;
use crate::input::{
    CandidatePolicy, CandidateSignal, CrossCohortAuthorization, RunInput, VersionManifest,
};
use crate::{ComparisonMode, DetectionScope};

/// Frozen v1 candidate blocking policy version.
const CANDIDATE_NOMINATION_POLICY_VERSION: &str = "candidate-nomination-v1";

/// Validate manifest, trusted authorization, versions, and declared references
/// before any file processing or scoring.
///
/// All returned diagnostics are static and contain no submission content or
/// caller-supplied identifiers.
pub(crate) fn validate(
    input: &RunInput,
    require_declared_snapshot_hash: bool,
) -> Result<DetectionScope, DetectionError> {
    let manifest = &input.manifest;

    if manifest.schema_version.is_empty()
        || manifest.policy_version.is_empty()
        || manifest.run_id.is_empty()
        || manifest.cohort_id.is_empty()
        || manifest.assignment_id.is_empty()
    {
        return Err(fail(
            "invalid_manifest",
            "manifest identifiers and schema versions must be non-empty",
        ));
    }

    let scope = &manifest.comparison_scope;
    if scope.cohort_ids.is_empty() {
        return Err(fail(
            "missing_scope",
            "comparison scope must declare at least one cohort",
        ));
    }

    let mut included_cohort_set = BTreeSet::new();
    for cohort_id in &scope.cohort_ids {
        if cohort_id.is_empty() {
            return Err(fail(
                "missing_scope",
                "comparison scope cohort identifiers must be non-empty",
            ));
        }
        if !included_cohort_set.insert(cohort_id.clone()) {
            return Err(fail(
                "invalid_scope",
                "comparison scope cohort identifiers must be unique",
            ));
        }
    }
    if !included_cohort_set.contains(&manifest.cohort_id) {
        return Err(fail(
            "missing_scope",
            "manifest cohort must belong to the declared comparison scope",
        ));
    }
    let included_cohort_ids: Vec<String> = included_cohort_set.iter().cloned().collect();

    validate_versions(
        &manifest.versions,
        manifest.mode,
        manifest.candidate_policy.as_ref(),
        require_declared_snapshot_hash,
    )?;

    if input.submissions.is_empty() {
        return Err(fail(
            "invalid_manifest",
            "manifest must declare at least one submission",
        ));
    }
    if input.submissions.len() > crate::MAX_SUBMISSIONS {
        return Err(fail(
            "submission_limit_exceeded",
            "declared submissions exceed the pinned per-run limit",
        ));
    }

    let mut submission_ids = BTreeSet::new();
    for submission in &input.submissions {
        if submission.submission_id.is_empty() {
            return Err(fail(
                "invalid_manifest",
                "submission identifiers must be non-empty",
            ));
        }
        if !submission_ids.insert(submission.submission_id.clone()) {
            return Err(fail(
                "duplicate_submission_id",
                "submission identifiers must be unique",
            ));
        }
    }

    validate_trusted_membership(input, &included_cohort_set)?;

    let cross_cohort_authorization_id = if included_cohort_ids.len() > 1 {
        let authorization = input
            .trusted_context
            .cross_cohort_authorization
            .as_ref()
            .ok_or_else(|| {
                fail(
                    "unauthorized_cross_cohort",
                    "cross-cohort comparison requires trusted approval",
                )
            })?;
        validate_cross_cohort_authorization(
            authorization,
            &manifest.assignment_id,
            &included_cohort_ids,
        )?;

        let mut covered_cohorts = BTreeSet::new();
        for submission in &input.submissions {
            if let Some(cohort_id) = input
                .trusted_context
                .submission_cohorts
                .get(&submission.submission_id)
            {
                covered_cohorts.insert(cohort_id.clone());
            }
        }
        if covered_cohorts.len() != included_cohort_ids.len() {
            return Err(fail(
                "unauthorized_cross_cohort",
                "trusted memberships must cover every declared cohort",
            ));
        }

        Some(authorization.authorization_id.clone())
    } else {
        None
    };

    validate_shared_sources(input, &included_cohort_set)?;
    validate_collaboration_groups(input, &submission_ids)?;

    Ok(DetectionScope {
        cohort_id: manifest.cohort_id.clone(),
        assignment_id: manifest.assignment_id.clone(),
        included_cohort_ids,
        cross_cohort_authorization_id,
    })
}

fn validate_versions(
    versions: &VersionManifest,
    mode: ComparisonMode,
    candidate_policy: Option<&CandidatePolicy>,
    require_declared_snapshot_hash: bool,
) -> Result<(), DetectionError> {
    if require_declared_snapshot_hash && !is_lowercase_sha256(&versions.input_snapshot_sha256) {
        return Err(fail(
            "invalid_version_hash",
            "input snapshot hash must be a lowercase SHA-256 digest",
        ));
    }
    if !is_lowercase_sha256(&versions.encoder_artifact_sha256) {
        return Err(fail(
            "invalid_version_hash",
            "encoder artifact hash must be a lowercase SHA-256 digest",
        ));
    }

    let required_versions = [
        versions.pipeline_version.as_str(),
        versions.chunking_version.as_str(),
        versions.encoder_artifact_id.as_str(),
        versions.tokenizer_revision.as_str(),
        versions.threshold_policy_version.as_str(),
        versions.configuration_version.as_str(),
        versions.runtime_version.as_str(),
        versions.handoff_version.as_str(),
    ];
    if required_versions.iter().any(|version| version.is_empty()) {
        return Err(fail(
            "missing_version",
            "version manifest is missing a required version field",
        ));
    }
    if versions.normalization_versions.is_empty()
        || versions
            .normalization_versions
            .iter()
            .any(|version| version.is_empty())
    {
        return Err(fail(
            "missing_version",
            "version manifest must declare at least one non-empty normalization version",
        ));
    }
    if versions
        .calibration_version
        .as_ref()
        .is_some_and(|version| version.is_empty())
    {
        return Err(fail(
            "missing_version",
            "declared calibration version must be non-empty",
        ));
    }

    match mode {
        ComparisonMode::Exhaustive => {
            if candidate_policy.is_some()
                || versions.candidate_index_version.is_some()
                || !versions.candidate_index_parameters.is_empty()
            {
                return Err(fail(
                    "incoherent_candidate_mode",
                    "candidate configuration must be absent in exhaustive mode",
                ));
            }
        }
        ComparisonMode::Candidate => {
            let Some(policy) = candidate_policy else {
                return Err(fail(
                    "incoherent_candidate_mode",
                    "candidate mode requires a candidate policy",
                ));
            };
            if policy.signals.len() < 2 || has_duplicate_signals(&policy.signals) {
                return Err(fail(
                    "incoherent_candidate_mode",
                    "candidate policy requires at least two distinct signals",
                ));
            }
            if policy.blocking_policy_version.is_empty() {
                return Err(fail(
                    "missing_version",
                    "candidate blocking policy version must be non-empty",
                ));
            }
            if policy.blocking_policy_version != CANDIDATE_NOMINATION_POLICY_VERSION {
                return Err(fail(
                    "incoherent_candidate_mode",
                    "candidate blocking policy version must be candidate-nomination-v1",
                ));
            }
            if versions
                .candidate_index_version
                .as_ref()
                .is_none_or(|version| version.is_empty())
            {
                return Err(fail(
                    "missing_version",
                    "candidate mode requires a candidate index version",
                ));
            }
            if let Some(index) = &policy.approximate_index {
                if index.version.is_empty() {
                    return Err(fail(
                        "missing_version",
                        "approximate index version must be non-empty",
                    ));
                }
            }
        }
    }

    Ok(())
}

fn has_duplicate_signals(signals: &[CandidateSignal]) -> bool {
    signals
        .iter()
        .enumerate()
        .any(|(index, signal)| signals[..index].contains(signal))
}

fn validate_trusted_membership(
    input: &RunInput,
    included_cohort_set: &BTreeSet<String>,
) -> Result<(), DetectionError> {
    for (submission_id, cohort_id) in &input.trusted_context.submission_cohorts {
        if submission_id.is_empty() {
            return Err(fail(
                "invalid_manifest",
                "trusted membership submission identifiers must be non-empty",
            ));
        }
        if cohort_id.is_empty() || !included_cohort_set.contains(cohort_id) {
            return Err(fail(
                "cohort_out_of_scope",
                "trusted cohort membership is outside the declared comparison scope",
            ));
        }
    }

    for submission in &input.submissions {
        if !input
            .trusted_context
            .submission_cohorts
            .contains_key(&submission.submission_id)
        {
            return Err(fail(
                "missing_trusted_membership",
                "every submission requires trusted cohort membership",
            ));
        }
    }

    Ok(())
}

fn validate_cross_cohort_authorization(
    authorization: &CrossCohortAuthorization,
    assignment_id: &str,
    included_cohort_ids: &[String],
) -> Result<(), DetectionError> {
    if authorization.authorization_id.is_empty()
        || authorization.assignment_id.is_empty()
        || authorization.authorized_by.is_empty()
        || authorization.recorded_at.is_empty()
        || authorization.cohort_ids.is_empty()
    {
        return Err(fail(
            "unauthorized_cross_cohort",
            "cross-cohort approval record is incomplete",
        ));
    }
    if authorization.assignment_id != assignment_id {
        return Err(fail(
            "unauthorized_cross_cohort",
            "cross-cohort approval does not match the run assignment",
        ));
    }

    let mut approved_cohorts = BTreeSet::new();
    for cohort_id in &authorization.cohort_ids {
        if cohort_id.is_empty() || !approved_cohorts.insert(cohort_id.clone()) {
            return Err(fail(
                "unauthorized_cross_cohort",
                "cross-cohort approval cohort set is invalid",
            ));
        }
    }
    let approved_cohort_ids: Vec<String> = approved_cohorts.into_iter().collect();
    if approved_cohort_ids.as_slice() != included_cohort_ids {
        return Err(fail(
            "unauthorized_cross_cohort",
            "cross-cohort approval does not match the declared cohort scope",
        ));
    }

    Ok(())
}

fn validate_shared_sources(
    input: &RunInput,
    included_cohort_set: &BTreeSet<String>,
) -> Result<(), DetectionError> {
    let manifest = &input.manifest;
    let mut registry_ids = BTreeSet::new();
    for source in &manifest.shared_sources {
        if source.registry_id.is_empty() || source.provenance.is_empty() {
            return Err(fail(
                "invalid_shared_source",
                "shared-source registry entries require a non-empty identifier and provenance",
            ));
        }
        if !registry_ids.insert(source.registry_id.clone()) {
            return Err(fail(
                "duplicate_shared_source",
                "shared-source registry identifiers must be unique",
            ));
        }
        if source.assignment_id.is_empty() || source.assignment_id != manifest.assignment_id {
            return Err(fail(
                "shared_source_out_of_scope",
                "shared-source registry entry does not match the run assignment",
            ));
        }
        if source.cohort_id.is_empty() || !included_cohort_set.contains(&source.cohort_id) {
            return Err(fail(
                "shared_source_out_of_scope",
                "shared-source registry entry is outside the declared cohort scope",
            ));
        }
    }
    Ok(())
}

fn validate_collaboration_groups(
    input: &RunInput,
    submission_ids: &BTreeSet<String>,
) -> Result<(), DetectionError> {
    let mut collaboration_ids = BTreeSet::new();
    for group in &input.manifest.collaboration_groups {
        if group.collaboration_id.is_empty() {
            return Err(fail(
                "invalid_collaboration_group",
                "collaboration group identifier must be non-empty",
            ));
        }
        if !collaboration_ids.insert(group.collaboration_id.clone()) {
            return Err(fail(
                "duplicate_collaboration_group",
                "collaboration group identifiers must be unique",
            ));
        }
        if group.submission_ids.len() < 2 {
            return Err(fail(
                "invalid_collaboration_group",
                "collaboration group must reference at least two submissions",
            ));
        }
        let mut members = BTreeSet::new();
        for submission_id in &group.submission_ids {
            if submission_id.is_empty()
                || !submission_ids.contains(submission_id)
                || !members.insert(submission_id.clone())
            {
                return Err(fail(
                    "invalid_collaboration_group",
                    "collaboration group references an invalid or duplicate submission",
                ));
            }
        }
    }
    Ok(())
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn fail(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}
