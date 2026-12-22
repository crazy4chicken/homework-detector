//! Shared validation for the authorized-ingestion and grouping boundaries.
//!
//! Every rejection uses a static reason code and never includes submission
//! content or identifying values.

use std::collections::{BTreeMap, BTreeSet};

use crate::sha256::sha256_hex;
use crate::{
    Adjudication, DatasetError, DatasetScope, IngestedDataset, Label, LabeledExample,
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

/// A dataset scope is usable only when its fields are complete.
///
/// Missing, blank, or absent scope data is treated as unauthorized:
/// it cannot establish any scope over data.
pub(crate) fn validate_scope(authorization: &DatasetScope) -> Result<(), DatasetError> {
    let complete = is_present(&authorization.scope_id)
        && is_present(&authorization.assignment_id)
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

pub(crate) fn is_lower_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// True when a string contains any Unicode `White_Space` scalar.
pub(crate) fn contains_unicode_whitespace(value: &str) -> bool {
    value.chars().any(char::is_whitespace)
}

pub(crate) fn validate_token(value: &str, reason: &'static str) -> Result<(), DatasetError> {
    if value.trim().is_empty() || contains_unicode_whitespace(value) {
        return Err(DatasetError::InvalidInput(reason));
    }
    Ok(())
}

pub(crate) fn component_id_for_members(members: &BTreeSet<&str>) -> String {
    let mut sorted: Vec<&str> = members.iter().copied().collect();
    sorted.sort_unstable();
    let mut bytes = b"homework-datasets/component-id/v1\n".to_vec();
    for id in sorted {
        bytes.extend_from_slice(id.len().to_string().as_bytes());
        bytes.push(b':');
        bytes.extend_from_slice(id.as_bytes());
        bytes.push(b'\n');
    }
    format!("component-{}", sha256_hex(&bytes))
}

/// Validate an ISO calendar date in the exact `YYYY-MM-DD` form.
pub(crate) fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let Ok(year) = value[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<u32>() else {
        return false;
    };
    if year == 0 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days_in_month).contains(&day)
}

pub(crate) fn validate_span(span: &SupportingSpan) -> Result<(), DatasetError> {
    require_present(&span.file_id, "missing_span_file_id")?;
    if !is_lower_sha256_hex(&span.content_sha256) {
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
    if !is_iso_date(&adjudication.adjudicated_on) {
        return Err(DatasetError::InvalidInput("invalid_adjudicated_on"));
    }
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
    authorization: &DatasetScope,
    ontology_version: &str,
    examples: &[LabeledExample],
) -> Result<(), DatasetError> {
    validate_scope(authorization)?;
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
    let mut adjudication_ids: BTreeSet<&str> = BTreeSet::new();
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
        if example.adjudication.definition_version != ontology_version {
            return Err(DatasetError::InvalidInput(
                "adjudication_definition_version_mismatch",
            ));
        }
        if !adjudication_ids.insert(example.adjudication.adjudication_id.as_str()) {
            return Err(DatasetError::InvalidInput("duplicate_adjudication_id"));
        }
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
    validate_batch(&dataset.scope, &dataset.ontology_version, &dataset.examples)
}
