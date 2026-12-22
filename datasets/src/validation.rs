//! Shared validation for the authorized-ingestion and grouping boundaries.
//!
//! Every rejection uses a static reason code and never includes submission
//! content or identifying values.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Adjudication, DatasetError, IngestedDataset, IngestionAuthorization, Label, LabeledExample,
    SupportingSpan,
};

pub(crate) fn is_present(value: &str) -> bool {
    !value.trim().is_empty()
}

pub(crate) fn require_present(value: &str, reason: &'static str) -> Result<(), DatasetError> {
    if is_present(value) {
        Ok(())
    } else {
        Err(DatasetError::InvalidInput(reason))
    }
}

/// An authorization is usable only when its scope record is complete.
///
/// Missing, blank, or absent authorization data is treated as unauthorized:
/// it cannot establish any scope over data.
pub(crate) fn validate_authorization(
    authorization: &IngestionAuthorization,
) -> Result<(), DatasetError> {
    let complete = is_present(&authorization.authorization_id)
        && is_present(&authorization.policy_version)
        && is_present(&authorization.assignment_id)
        && is_present(&authorization.authorized_by)
        && is_present(&authorization.authorized_on)
        && !authorization.cohort_ids.is_empty()
        && authorization
            .cohort_ids
            .iter()
            .all(|cohort| is_present(cohort));

    if complete {
        Ok(())
    } else {
        Err(DatasetError::Unauthorized)
    }
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn validate_span(span: &SupportingSpan) -> Result<(), DatasetError> {
    require_present(&span.file_id, "missing_span_file_id")?;
    if !is_sha256_hex(&span.content_sha256) {
        return Err(DatasetError::InvalidInput("invalid_span_content_hash"));
    }
    if span.start_byte >= span.end_byte {
        return Err(DatasetError::InvalidInput("invalid_span_offsets"));
    }
    Ok(())
}

pub(crate) fn validate_adjudication(adjudication: &Adjudication) -> Result<(), DatasetError> {
    require_present(&adjudication.adjudication_id, "missing_adjudication_id")?;
    require_present(&adjudication.adjudicator, "missing_adjudicator")?;
    require_present(&adjudication.adjudicated_on, "missing_adjudicated_on")?;
    require_present(
        &adjudication.definition_version,
        "missing_definition_version",
    )?;
    require_present(&adjudication.rationale, "missing_rationale")?;

    if adjudication.supporting_spans.is_empty() {
        return Err(DatasetError::InvalidInput("missing_supporting_spans"));
    }
    for span in &adjudication.supporting_spans {
        validate_span(span)?;
    }
    Ok(())
}

/// Validate a batch against the authorization scope and the label ontology.
///
/// Validation covers traceable human adjudication, resolvable raw-span
/// references, scope enforcement, and rejection of conflicting labels for the
/// same unordered pair or adjudication group before acceptance.
pub(crate) fn validate_batch(
    authorization: &IngestionAuthorization,
    ontology_version: &str,
    examples: &[LabeledExample],
) -> Result<(), DatasetError> {
    validate_authorization(authorization)?;
    require_present(ontology_version, "missing_ontology_version")?;
    if examples.is_empty() {
        return Err(DatasetError::InvalidInput("empty_examples"));
    }

    let authorized_cohorts: BTreeSet<&str> = authorization
        .cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut example_ids: BTreeSet<&str> = BTreeSet::new();
    let mut pair_labels: BTreeMap<(&str, &str), Label> = BTreeMap::new();
    let mut group_labels: BTreeMap<&str, Label> = BTreeMap::new();

    for example in examples {
        require_present(&example.example_id, "missing_example_id")?;
        require_present(&example.left_id, "missing_left_id")?;
        require_present(&example.right_id, "missing_right_id")?;
        require_present(&example.left_cohort_id, "missing_left_cohort_id")?;
        require_present(&example.right_cohort_id, "missing_right_cohort_id")?;
        require_present(&example.source_group_id, "missing_source_group_id")?;

        if !example_ids.insert(example.example_id.as_str()) {
            return Err(DatasetError::InvalidInput("duplicate_example_id"));
        }
        if example.left_id == example.right_id {
            return Err(DatasetError::InvalidInput("self_pair"));
        }

        if !authorized_cohorts.contains(example.left_cohort_id.as_str())
            || !authorized_cohorts.contains(example.right_cohort_id.as_str())
        {
            return Err(DatasetError::Unauthorized);
        }
        if example.left_cohort_id != example.right_cohort_id
            && !authorization.cross_cohort_authorized
        {
            return Err(DatasetError::Unauthorized);
        }

        validate_adjudication(&example.adjudication)?;
        if example.hard_negative.is_some()
            && matches!(example.label, Label::CopyingPositive | Label::Uncertain)
        {
            return Err(DatasetError::InvalidInput(
                "hard_negative_on_positive_or_uncertain",
            ));
        }
        for unit in &example.leakage_units {
            require_present(&unit.id, "empty_leakage_unit_id")?;
        }

        let pair_key = if example.left_id <= example.right_id {
            (example.left_id.as_str(), example.right_id.as_str())
        } else {
            (example.right_id.as_str(), example.left_id.as_str())
        };
        match pair_labels.get(&pair_key) {
            Some(existing) if *existing != example.label => {
                return Err(DatasetError::InvalidInput("conflicting_pair_labels"));
            }
            Some(_) => {}
            None => {
                pair_labels.insert(pair_key, example.label);
            }
        }

        if let Some(group_id) = example.adjudication.group_id.as_deref()
            && is_present(group_id)
        {
            match group_labels.get(group_id) {
                Some(existing) if *existing != example.label => {
                    return Err(DatasetError::InvalidInput("conflicting_group_labels"));
                }
                Some(_) => {}
                None => {
                    group_labels.insert(group_id, example.label);
                }
            }
        }
    }

    Ok(())
}

/// Re-run boundary validation for a dataset before it is split. `IngestedDataset`
/// records can be constructed directly, so splitting cannot assume ingestion
/// already accepted them.
pub(crate) fn validate_ingested(dataset: &IngestedDataset) -> Result<(), DatasetError> {
    validate_batch(
        &dataset.authorization,
        &dataset.ontology_version,
        &dataset.examples,
    )
}
