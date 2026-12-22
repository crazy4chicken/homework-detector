//! Deterministic canonical JSON digests for sealed evaluation artifacts and bundles.
//!
//! The encoding is versioned as `homework-datasets/canonical-json/v1`:
//! compact JSON with fixed field order, UTF-8 output, `BTreeMap` key order for
//! maps, and canonical sorting for exchange rows (by `example_id`) and content
//! manifest entries (by `example_id`, `side`, `file_id`). Object member order
//! inside each record is fixed below. Unknown fields cannot appear because the
//! records are typed. Digests are lowercase SHA-256 hex over these exact bytes.

use std::collections::BTreeMap;

use crate::sha256::sha256_hex;
use crate::{
    Adjudication, CalibrationPart, ContentManifest, DatasetScope, DatasetSplitExchange,
    EvaluationBundle, ExampleMetadata, ExampleStratum, ForcedConstraints, HardNegativeClass,
    HeldOutUnitKind, LeakageUnitKind, Side, Split, SplitProof,
};

/// SHA-256 digests recorded in `SplitProof`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationArtifactDigests {
    pub exchange_sha256: String,
    pub metadata_sha256: String,
    pub adjudication_sha256: String,
    pub content_manifest_sha256: String,
}

fn push_json_string(output: &mut String, value: &str) {
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                output.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => output.push(other),
        }
    }
    output.push('"');
}

fn push_optional_string(output: &mut String, value: Option<&str>) {
    match value {
        Some(text) => push_json_string(output, text),
        None => output.push_str("null"),
    }
}

fn push_bool(output: &mut String, value: bool) {
    output.push_str(if value { "true" } else { "false" });
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
    }
}

fn hard_negative_name(class: HardNegativeClass) -> &'static str {
    match class {
        HardNegativeClass::StarterFileOrTemplate => "StarterFileOrTemplate",
        HardNegativeClass::CommonLibraryOrBoilerplate => "CommonLibraryOrBoilerplate",
        HardNegativeClass::CitedOrLicensedMaterial => "CitedOrLicensedMaterial",
        HardNegativeClass::PermittedGroupWork => "PermittedGroupWork",
        HardNegativeClass::PriorYearAuthorizedReuse => "PriorYearAuthorizedReuse",
        HardNegativeClass::GeneratedCode => "GeneratedCode",
    }
}

fn leakage_unit_kind_name(kind: LeakageUnitKind) -> &'static str {
    match kind {
        LeakageUnitKind::Author => "Author",
        LeakageUnitKind::CopyingCluster => "CopyingCluster",
        LeakageUnitKind::NearDuplicateCluster => "NearDuplicateCluster",
        LeakageUnitKind::SharedSourceTemplate => "SharedSourceTemplate",
    }
}

fn held_out_kind_name(kind: HeldOutUnitKind) -> &'static str {
    match kind {
        HeldOutUnitKind::Time => "Time",
        HeldOutUnitKind::Offering => "Offering",
    }
}

fn exchange_json(exchange: &DatasetSplitExchange) -> String {
    let mut rows: Vec<_> = exchange.examples.iter().collect();
    rows.sort_by(|left, right| left.example_id.cmp(&right.example_id));

    let mut output = String::from("{\"examples\":[");
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        output.push_str("{\"example_id\":");
        push_json_string(&mut output, &row.example_id);
        output.push_str(",\"left_id\":");
        push_json_string(&mut output, &row.left_id);
        output.push_str(",\"right_id\":");
        push_json_string(&mut output, &row.right_id);
        output.push_str(",\"label\":");
        push_json_string(&mut output, row.label.as_str());
        output.push_str(",\"split\":");
        push_json_string(&mut output, row.split.as_str());
        output.push_str(",\"source_group_id\":");
        push_json_string(&mut output, &row.source_group_id);
        output.push('}');
    }
    output.push_str("]}");
    output
}

fn metadata_json(metadata: &BTreeMap<String, ExampleMetadata>) -> String {
    let mut output = String::from("{");
    for (index, (example_id, entry)) in metadata.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, example_id);
        output.push_str(":{\"hard_negative_class\":");
        match entry.hard_negative_class {
            Some(class) => push_json_string(&mut output, hard_negative_name(class)),
            None => output.push_str("null"),
        }
        output.push_str(",\"synthetic\":");
        push_bool(&mut output, entry.synthetic);
        output.push_str(",\"adjudication_id\":");
        push_json_string(&mut output, &entry.adjudication_id);
        output.push_str(",\"component_id\":");
        push_json_string(&mut output, &entry.component_id);
        output.push('}');
    }
    output.push('}');
    output
}

fn adjudications_json(adjudications: &BTreeMap<String, Adjudication>) -> String {
    let mut output = String::from("{");
    for (index, (key, adjudication)) in adjudications.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, key);
        output.push_str(":{\"adjudication_id\":");
        push_json_string(&mut output, &adjudication.adjudication_id);
        output.push_str(",\"adjudicator\":");
        push_json_string(&mut output, &adjudication.adjudicator);
        output.push_str(",\"adjudicated_on\":");
        push_json_string(&mut output, &adjudication.adjudicated_on);
        output.push_str(",\"definition_version\":");
        push_json_string(&mut output, &adjudication.definition_version);
        output.push_str(",\"rationale\":");
        push_json_string(&mut output, &adjudication.rationale);
        output.push_str(",\"supporting_spans\":[");
        for (span_index, span) in adjudication.supporting_spans.iter().enumerate() {
            if span_index > 0 {
                output.push(',');
            }
            output.push_str("{\"side\":");
            push_json_string(&mut output, side_name(span.side));
            output.push_str(",\"file_id\":");
            push_json_string(&mut output, &span.file_id);
            output.push_str(",\"content_sha256\":");
            push_json_string(&mut output, &span.content_sha256);
            output.push_str(&format!(
                ",\"start_byte\":{},\"end_byte\":{}}}",
                span.start_byte, span.end_byte
            ));
        }
        output.push_str("],\"group_id\":");
        push_optional_string(&mut output, adjudication.group_id.as_deref());
        output.push('}');
    }
    output.push('}');
    output
}

fn content_manifest_json(manifest: &ContentManifest) -> String {
    let mut entries: Vec<_> = manifest.entries.iter().collect();
    entries.sort_by(|left, right| {
        left.example_id
            .cmp(&right.example_id)
            .then_with(|| left.side.cmp(&right.side))
            .then_with(|| left.file_id.cmp(&right.file_id))
    });

    let mut output = String::from("{\"entries\":[");
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        output.push_str("{\"example_id\":");
        push_json_string(&mut output, &entry.example_id);
        output.push_str(",\"side\":");
        push_json_string(&mut output, side_name(entry.side));
        output.push_str(",\"file_id\":");
        push_json_string(&mut output, &entry.file_id);
        output.push_str(",\"cohort_id\":");
        push_json_string(&mut output, &entry.cohort_id);
        output.push_str(",\"content_sha256\":");
        push_json_string(&mut output, &entry.content_sha256);
        output.push_str(&format!(",\"byte_length\":{}}}", entry.byte_length));
    }
    output.push_str("]}");
    output
}

fn scope_json(scope: &DatasetScope) -> String {
    let mut output = String::from("{\"scope_id\":");
    push_json_string(&mut output, &scope.scope_id);
    output.push_str(",\"assignment_id\":");
    push_json_string(&mut output, &scope.assignment_id);
    output.push_str(",\"cohort_ids\":[");
    let mut cohorts: Vec<&String> = scope.cohort_ids.iter().collect();
    cohorts.sort();
    cohorts.dedup();
    for (index, cohort) in cohorts.into_iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, cohort);
    }
    output.push_str("],\"cross_cohort_authorized\":");
    push_bool(&mut output, scope.cross_cohort_authorized);
    output.push('}');
    output
}

fn strata_json(strata: &BTreeMap<String, ExampleStratum>) -> String {
    let mut output = String::from("{");
    for (index, (example_id, stratum)) in strata.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, example_id);
        output.push_str(":{\"modality\":");
        push_optional_string(&mut output, stratum.modality.as_deref());
        output.push_str(",\"language\":");
        push_optional_string(&mut output, stratum.language.as_deref());
        output.push_str(",\"length_regime\":");
        push_optional_string(&mut output, stratum.length_regime.as_deref());
        output.push_str(",\"cohort_size_regime\":");
        push_optional_string(&mut output, stratum.cohort_size_regime.as_deref());
        output.push_str(",\"group_size_regime\":");
        push_optional_string(&mut output, stratum.group_size_regime.as_deref());
        output.push_str(",\"assignment_family\":");
        push_optional_string(&mut output, stratum.assignment_family.as_deref());
        output.push('}');
    }
    output.push('}');
    output
}

fn calibration_partition_json(partition: &BTreeMap<String, CalibrationPart>) -> String {
    let mut output = String::from("{");
    for (index, (example_id, part)) in partition.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, example_id);
        output.push(':');
        push_json_string(
            &mut output,
            match part {
                CalibrationPart::Fit => "fit",
                CalibrationPart::Check => "check",
            },
        );
    }
    output.push('}');
    output
}

fn package_proof_binding_json(binding: &crate::PackageProofBinding) -> String {
    let mut output = String::from("{\"package_id\":");
    push_json_string(&mut output, &binding.package_id);
    output.push_str(",\"package_version\":");
    push_json_string(&mut output, &binding.package_version);
    output.push_str(",\"package_kind\":");
    push_json_string(&mut output, binding.package_kind.as_str());
    output.push_str(",\"package_sha256\":");
    push_json_string(&mut output, &binding.package_sha256);
    output.push_str(",\"split_proof_sha256\":");
    push_json_string(&mut output, &binding.split_proof_sha256);
    output.push_str(",\"exchange_sha256\":");
    push_json_string(&mut output, &binding.artifact_digests.exchange_sha256);
    output.push_str(",\"metadata_sha256\":");
    push_json_string(&mut output, &binding.artifact_digests.metadata_sha256);
    output.push_str(",\"adjudication_sha256\":");
    push_json_string(&mut output, &binding.artifact_digests.adjudication_sha256);
    output.push_str(",\"content_manifest_sha256\":");
    push_json_string(
        &mut output,
        &binding.artifact_digests.content_manifest_sha256,
    );
    output.push_str(",\"source_package_sha256\":");
    push_optional_string(&mut output, binding.source_package_sha256.as_deref());
    output.push_str(",\"source_split_proof_sha256\":");
    push_optional_string(&mut output, binding.source_split_proof_sha256.as_deref());
    output.push('}');
    output
}

fn package_projection_json(projection: &crate::PackageProjection) -> String {
    let mut output = String::from("{\"projection_version\":");
    push_json_string(&mut output, &projection.projection_version);
    output.push_str(",\"projection_sha256\":");
    push_json_string(&mut output, &projection.projection_sha256);
    output.push_str(",\"package_binding\":");
    output.push_str(&package_proof_binding_json(&projection.package_binding));
    output.push('}');
    output
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn linked_projection_sha256(
    bundle_id: &str,
    bundle_version: &str,
    scope: &DatasetScope,
    ontology_version: &str,
    policy_version: &str,
    seed: &str,
    exchange: &DatasetSplitExchange,
    metadata: &BTreeMap<String, ExampleMetadata>,
    adjudications: &BTreeMap<String, Adjudication>,
    strata: &BTreeMap<String, ExampleStratum>,
    calibration_partition: &BTreeMap<String, CalibrationPart>,
    content_manifest: &ContentManifest,
    binding: &crate::PackageProofBinding,
) -> String {
    let mut preimage = String::from(crate::bundle::PACKAGE_PROJECTION_DOMAIN);
    preimage.push_str("{\"projection_version\":");
    push_json_string(&mut preimage, crate::PACKAGE_PROJECTION_VERSION);
    preimage.push_str(",\"bundle_id\":");
    push_json_string(&mut preimage, bundle_id);
    preimage.push_str(",\"bundle_version\":");
    push_json_string(&mut preimage, bundle_version);
    preimage.push_str(",\"scope\":");
    preimage.push_str(&scope_json(scope));
    preimage.push_str(",\"ontology_version\":");
    push_json_string(&mut preimage, ontology_version);
    preimage.push_str(",\"policy_version\":");
    push_json_string(&mut preimage, policy_version);
    preimage.push_str(",\"seed\":");
    push_json_string(&mut preimage, seed);
    preimage.push_str(",\"original_package\":");
    preimage.push_str(&package_proof_binding_json(binding));
    preimage.push_str(",\"exchange\":");
    preimage.push_str(&exchange_json(exchange));
    preimage.push_str(",\"metadata\":");
    preimage.push_str(&metadata_json(metadata));
    preimage.push_str(",\"adjudications\":");
    preimage.push_str(&adjudications_json(adjudications));
    preimage.push_str(",\"strata\":");
    preimage.push_str(&strata_json(strata));
    preimage.push_str(",\"calibration_partition\":");
    preimage.push_str(&calibration_partition_json(calibration_partition));
    preimage.push_str(",\"content_manifest\":");
    preimage.push_str(&content_manifest_json(content_manifest));
    preimage.push('}');
    hash_canonical_json(&preimage)
}

fn split_u64_map_json(output: &mut String, counts: &BTreeMap<crate::Split, u64>) {
    output.push('{');
    for (index, (split, count)) in counts.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(output, split.as_str());
        output.push(':');
        output.push_str(&count.to_string());
    }
    output.push('}');
}

fn split_i64_map_json(output: &mut String, counts: &BTreeMap<crate::Split, i64>) {
    output.push('{');
    for (index, (split, count)) in counts.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(output, split.as_str());
        output.push(':');
        output.push_str(&count.to_string());
    }
    output.push('}');
}

fn string_array_json(values: &[String]) -> String {
    let mut output = String::from("[");
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, value);
    }
    output.push(']');
    output
}

fn forced_constraints_json(forced: &ForcedConstraints) -> String {
    format!(
        "{{\"synthetic_components_to_train\":{},\"held_out_components_to_test\":{}}}",
        forced.synthetic_components_to_train, forced.held_out_components_to_test
    )
}

pub(crate) fn split_proof_json(proof: &SplitProof) -> String {
    let mut output = String::from("{\"policy_version\":");
    push_json_string(&mut output, &proof.policy_version);
    output.push_str(",\"seed\":");
    push_json_string(&mut output, &proof.seed);
    output.push_str(",\"ontology_version\":");
    push_json_string(&mut output, &proof.ontology_version);
    output.push_str(",\"near_duplicate_version\":");
    push_json_string(&mut output, &proof.near_duplicate_version);

    output.push_str(",\"counts_by_split\":{");
    for (index, (split, count)) in proof.counts_by_split.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, split.as_str());
        output.push(':');
        output.push_str(&count.to_string());
    }
    output.push_str("},\"unit_assignments\":{");
    for (index, (split, units)) in proof.unit_assignments.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, split.as_str());
        output.push_str(":[");
        for (unit_index, unit) in units.iter().enumerate() {
            if unit_index > 0 {
                output.push(',');
            }
            output.push_str("{\"kind\":");
            push_json_string(&mut output, leakage_unit_kind_name(unit.kind));
            output.push_str(",\"id\":");
            push_json_string(&mut output, &unit.id);
            output.push('}');
        }
        output.push(']');
    }

    output.push_str("},\"target_group_counts\":");
    split_u64_map_json(&mut output, &proof.target_group_counts);
    output.push_str(",\"actual_group_counts\":");
    split_u64_map_json(&mut output, &proof.actual_group_counts);
    output.push_str(",\"target_example_counts\":");
    split_u64_map_json(&mut output, &proof.target_example_counts);
    output.push_str(",\"group_count_deviations\":");
    split_i64_map_json(&mut output, &proof.group_count_deviations);
    output.push_str(",\"forced_constraints\":");
    output.push_str(&forced_constraints_json(&proof.forced_constraints));
    output.push_str(",\"hard_negative_class_counts\":{");
    for (class_index, class) in HardNegativeClass::ALL.iter().enumerate() {
        if class_index > 0 {
            output.push(',');
        }
        push_json_string(&mut output, hard_negative_name(*class));
        output.push_str(":{");
        let mut first_split = true;
        for split in [Split::Train, Split::Calibration, Split::Test] {
            let Some(count) = proof
                .hard_negative_class_counts
                .get(class)
                .and_then(|counts| counts.get(&split))
            else {
                continue;
            };
            if !first_split {
                output.push(',');
            }
            first_split = false;
            push_json_string(&mut output, split.as_str());
            output.push(':');
            output.push_str(&count.to_string());
        }
        output.push('}');
    }
    output.push('}');
    output.push_str(",\"calibration_fit_component_ids\":");
    output.push_str(&string_array_json(&proof.calibration_fit_component_ids));
    output.push_str(",\"calibration_check_component_ids\":");
    output.push_str(&string_array_json(&proof.calibration_check_component_ids));
    output.push_str(&format!(
        ",\"calibration_fit_group_count\":{},\"calibration_check_group_count\":{},\"calibration_fit_example_count\":{},\"calibration_check_example_count\":{}",
        proof.calibration_fit_group_count,
        proof.calibration_check_group_count,
        proof.calibration_fit_example_count,
        proof.calibration_check_example_count
    ));
    output.push_str(",\"blocked_or_unsupported_strata\":");
    output.push_str(&string_array_json(&proof.blocked_or_unsupported_strata));
    output.push_str(",\"zero_crossing_verified\":");
    push_bool(&mut output, proof.zero_crossing_verified);
    output.push_str(",\"near_duplicate_edges_crossing_splits\":");
    output.push_str(&proof.near_duplicate_edges_crossing_splits.to_string());
    output.push_str(",\"synthetic_train_only_verified\":");
    push_bool(&mut output, proof.synthetic_train_only_verified);
    output.push_str(",\"held_out_unit_kind\":");
    match proof.held_out_unit_kind {
        Some(kind) => push_json_string(&mut output, held_out_kind_name(kind)),
        None => output.push_str("null"),
    }
    output.push_str(",\"exchange_sha256\":");
    push_json_string(&mut output, &proof.exchange_sha256);
    output.push_str(",\"metadata_sha256\":");
    push_json_string(&mut output, &proof.metadata_sha256);
    output.push_str(",\"adjudication_sha256\":");
    push_json_string(&mut output, &proof.adjudication_sha256);
    output.push_str(",\"content_manifest_sha256\":");
    push_json_string(&mut output, &proof.content_manifest_sha256);
    output.push_str(",\"immutable_version\":");
    push_json_string(&mut output, &proof.immutable_version);
    output.push_str(",\"package_kind\":");
    push_json_string(&mut output, proof.package_kind.as_str());
    for (name, value) in [
        ("source_package_sha256", &proof.source_package_sha256),
        (
            "source_split_proof_sha256",
            &proof.source_split_proof_sha256,
        ),
    ] {
        output.push_str(&format!(",\"{name}\":"));
        match value {
            Some(digest) => push_json_string(&mut output, digest),
            None => output.push_str("null"),
        }
    }
    output.push('}');
    output
}

fn bundle_json(bundle: &EvaluationBundle) -> String {
    let mut output = String::from("{\"bundle_id\":");
    push_json_string(&mut output, &bundle.bundle_id);
    output.push_str(",\"bundle_version\":");
    push_json_string(&mut output, &bundle.bundle_version);
    output.push_str(",\"scope\":");
    output.push_str(&scope_json(&bundle.scope));
    output.push_str(",\"ontology_version\":");
    push_json_string(&mut output, &bundle.ontology_version);
    output.push_str(",\"policy_version\":");
    push_json_string(&mut output, &bundle.policy_version);
    output.push_str(",\"seed\":");
    push_json_string(&mut output, &bundle.seed);
    output.push_str(",\"exchange\":");
    output.push_str(&exchange_json(&bundle.exchange));
    output.push_str(",\"metadata\":");
    output.push_str(&metadata_json(&bundle.metadata));
    output.push_str(",\"adjudications\":");
    output.push_str(&adjudications_json(&bundle.adjudications));
    output.push_str(",\"strata\":");
    output.push_str(&strata_json(&bundle.strata));
    output.push_str(",\"calibration_partition\":");
    output.push_str(&calibration_partition_json(&bundle.calibration_partition));
    output.push_str(",\"split_proof\":");
    output.push_str(&split_proof_json(&bundle.split_proof));
    output.push_str(r#","content_manifest":"#);
    output.push_str(&content_manifest_json(&bundle.content_manifest));
    output.push_str(r#","package_projection":"#);
    match &bundle.package_projection {
        Some(projection) => output.push_str(&package_projection_json(projection)),
        None => output.push_str("null"),
    }
    output.push('}');
    output
}

fn hash_canonical_json(json: &str) -> String {
    sha256_hex(json.as_bytes())
}

pub(crate) fn exchange_sha256(exchange: &DatasetSplitExchange) -> String {
    hash_canonical_json(&exchange_json(exchange))
}

pub(crate) fn metadata_sha256(metadata: &BTreeMap<String, ExampleMetadata>) -> String {
    hash_canonical_json(&metadata_json(metadata))
}

pub(crate) fn adjudication_sha256(adjudications: &BTreeMap<String, Adjudication>) -> String {
    hash_canonical_json(&adjudications_json(adjudications))
}

pub(crate) fn content_manifest_sha256(manifest: &ContentManifest) -> String {
    hash_canonical_json(&content_manifest_json(manifest))
}

pub(crate) fn artifact_digests(bundle: &EvaluationBundle) -> EvaluationArtifactDigests {
    EvaluationArtifactDigests {
        exchange_sha256: exchange_sha256(&bundle.exchange),
        metadata_sha256: metadata_sha256(&bundle.metadata),
        adjudication_sha256: adjudication_sha256(&bundle.adjudications),
        content_manifest_sha256: content_manifest_sha256(&bundle.content_manifest),
    }
}

/// SHA-256 over the entire canonical bundle, including its sealed split proof.
pub(crate) fn bundle_sha256(bundle: &EvaluationBundle) -> String {
    hash_canonical_json(&bundle_json(bundle))
}

#[cfg(test)]
mod tests {
    use super::push_json_string;

    #[test]
    fn json_string_escaping_is_stable_for_quotes_newlines_and_unicode() {
        let mut output = String::new();
        push_json_string(&mut output, "a\"b\\c\nd\te\u{0001}f中文");
        assert_eq!(output, "\"a\\\"b\\\\c\\nd\\te\\u0001f中文\"");
    }
}
