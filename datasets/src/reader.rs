//! Independent JSON decoding of canonical package artifacts.

use std::collections::{BTreeMap, BTreeSet};

use crate::json::{JsonValue, parse_json_bytes};
use crate::sha256::sha256_hex;
use crate::{
    CalibrationPart, ConflictResolutionRecord, ContentManifest, ContentManifestEntry, DatasetError,
    DatasetScope, DatasetSplitExchange, ExampleStratum, ForcedConstraints, GenerationProvenance,
    HardNegativeClass, HeldOutUnitKind, Label, LeakageUnit, LeakageUnitKind,
    PackageAnnotationRecord, PackageCompanionRecord, PackageDigestManifest, PackageFileReference,
    PackageKind, PackageManifest, PackageSubmission, Side, Split, SplitExample, SplitProof,
    SupportingSpan, annotations_to_json_string, companion_metadata_to_json_string,
    validate_conflict_resolutions, verify_package_digests,
};

fn malformed() -> DatasetError {
    DatasetError::InvalidInput("malformed_package_manifest")
}

fn as_object(value: &JsonValue) -> Result<&BTreeMap<String, JsonValue>, DatasetError> {
    value.as_object().ok_or_else(malformed)
}

fn field<'a>(
    object: &'a BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<&'a JsonValue, DatasetError> {
    object.get(name).ok_or_else(malformed)
}

fn string_field(object: &BTreeMap<String, JsonValue>, name: &str) -> Result<String, DatasetError> {
    field(object, name)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(malformed)
}

fn optional_string_field(
    object: &BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<Option<String>, DatasetError> {
    match object.get(name) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(malformed()),
    }
}

fn bool_field(object: &BTreeMap<String, JsonValue>, name: &str) -> Result<bool, DatasetError> {
    match field(object, name)? {
        JsonValue::Bool(value) => Ok(*value),
        _ => Err(malformed()),
    }
}

fn u64_field(object: &BTreeMap<String, JsonValue>, name: &str) -> Result<u64, DatasetError> {
    match field(object, name)? {
        JsonValue::Number(value) => value.parse().map_err(|_| malformed()),
        _ => Err(malformed()),
    }
}

fn string_array(value: &JsonValue) -> Result<Vec<String>, DatasetError> {
    match value {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or_else(malformed))
            .collect(),
        _ => Err(malformed()),
    }
}

fn file_reference(value: &JsonValue) -> Result<PackageFileReference, DatasetError> {
    let object = as_object(value)?;
    Ok(PackageFileReference {
        file_id: string_field(object, "file_id")?,
        path: string_field(object, "path")?,
        media_type: string_field(object, "media_type")?,
        encoding: string_field(object, "encoding")?,
        byte_length: u64_field(object, "byte_length")?,
        content_sha256: string_field(object, "content_sha256")?,
    })
}

/// Decode `manifest.json` and require the exact canonical serialization.
pub fn decode_package_manifest(raw: &[u8]) -> Result<PackageManifest, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    let package_kind = match string_field(object, "package_kind")?.as_str() {
        "full" => PackageKind::Full,
        "development_subset" => PackageKind::DevelopmentSubset,
        _ => return Err(malformed()),
    };
    let scope = as_object(field(object, "scope")?)?;
    let submissions = match field(object, "submissions")? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let submission = as_object(item)?;
                let files = match field(submission, "files")? {
                    JsonValue::Array(files) => files
                        .iter()
                        .map(file_reference)
                        .collect::<Result<Vec<_>, _>>()?,
                    _ => return Err(malformed()),
                };
                Ok(PackageSubmission {
                    submission_id: string_field(submission, "submission_id")?,
                    author_key: optional_string_field(submission, "author_key")?,
                    cohort_id: string_field(submission, "cohort_id")?,
                    assignment_id: string_field(submission, "assignment_id")?,
                    files,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(malformed()),
    };
    let manifest = PackageManifest {
        package_id: string_field(object, "package_id")?,
        package_version: string_field(object, "package_version")?,
        schema_version: string_field(object, "schema_version")?,
        package_kind,
        ontology_version: string_field(object, "ontology_version")?,
        scope: DatasetScope {
            scope_id: string_field(scope, "scope_id")?,
            assignment_id: string_field(scope, "assignment_id")?,
            cohort_ids: string_array(field(scope, "cohort_ids")?)?,
            cross_cohort_authorized: bool_field(scope, "cross_cohort_authorized")?,
        },
        submissions,
    };
    manifest.validate()?;
    if manifest.to_json_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_package_manifest"));
    }
    Ok(manifest)
}

fn decode_side(value: &JsonValue, malformed_error: DatasetError) -> Result<Side, DatasetError> {
    match value.as_str() {
        Some("left") => Ok(Side::Left),
        Some("right") => Ok(Side::Right),
        _ => Err(malformed_error),
    }
}

fn decode_label(value: &JsonValue) -> Result<Label, DatasetError> {
    let value = value.as_str().ok_or_else(malformed)?;
    Label::ALL
        .into_iter()
        .find(|label| label.as_str() == value)
        .ok_or_else(malformed)
}

fn decode_hard_negative(value: &JsonValue) -> Result<Option<HardNegativeClass>, DatasetError> {
    match value {
        JsonValue::Null => Ok(None),
        JsonValue::String(value) => HardNegativeClass::ALL
            .into_iter()
            .find(|class| class.as_str() == value)
            .map(Some)
            .ok_or_else(malformed),
        _ => Err(malformed()),
    }
}

fn decode_calibration_part(value: &JsonValue) -> Result<Option<CalibrationPart>, DatasetError> {
    match value.as_str() {
        None if matches!(value, JsonValue::Null) => Ok(None),
        Some("fit") => Ok(Some(CalibrationPart::Fit)),
        Some("check") => Ok(Some(CalibrationPart::Check)),
        _ => Err(malformed()),
    }
}

fn decode_split(value: &JsonValue) -> Result<Split, DatasetError> {
    let value = value.as_str().ok_or_else(malformed)?;
    match value {
        "train" => Ok(Split::Train),
        "calibration" => Ok(Split::Calibration),
        "test" => Ok(Split::Test),
        _ => Err(malformed()),
    }
}

/// Decode `exchange.json` and require the exact canonical serialization.
pub fn decode_exchange_json(raw: &[u8]) -> Result<DatasetSplitExchange, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    let rows = match field(object, "examples")? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let row = as_object(item)?;
                Ok(SplitExample {
                    example_id: string_field(row, "example_id")?,
                    left_id: string_field(row, "left_id")?,
                    right_id: string_field(row, "right_id")?,
                    label: decode_label(field(row, "label")?)?,
                    split: decode_split(field(row, "split")?)?,
                    source_group_id: string_field(row, "source_group_id")?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(malformed()),
    };
    let exchange = DatasetSplitExchange { examples: rows };
    if exchange.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_exchange_json"));
    }
    Ok(exchange)
}

/// Decode `content_manifest.json` and require the exact canonical serialization.
pub fn decode_content_manifest_json(raw: &[u8]) -> Result<ContentManifest, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    let error = malformed();
    let entries = match field(object, "entries")? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let entry = as_object(item)?;
                Ok(ContentManifestEntry {
                    example_id: string_field(entry, "example_id")?,
                    side: decode_side(field(entry, "side")?, error.clone())?,
                    file_id: string_field(entry, "file_id")?,
                    cohort_id: string_field(entry, "cohort_id")?,
                    content_sha256: string_field(entry, "content_sha256")?,
                    byte_length: u64_field(entry, "byte_length")?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(malformed()),
    };
    let manifest = ContentManifest { entries };
    if manifest.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput(
            "non_canonical_content_manifest_json",
        ));
    }
    Ok(manifest)
}

fn decode_supporting_span(value: &JsonValue) -> Result<SupportingSpan, DatasetError> {
    let span = as_object(value)?;
    let error = malformed();
    Ok(SupportingSpan {
        side: decode_side(field(span, "side")?, error)?,
        file_id: string_field(span, "file_id")?,
        content_sha256: string_field(span, "content_sha256")?,
        start_byte: u64_field(span, "start_byte")?,
        end_byte: u64_field(span, "end_byte")?,
    })
}

/// Decode `annotations.json` and require canonical serialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedAnnotations {
    pub ontology_version: String,
    pub annotations: BTreeMap<String, PackageAnnotationRecord>,
    pub conflict_resolutions: Vec<ConflictResolutionRecord>,
}

pub fn decode_annotations_json(raw: &[u8]) -> Result<DecodedAnnotations, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    if string_field(object, "schema_version")? != "1" {
        return Err(malformed());
    }
    let ontology_version = string_field(object, "ontology_version")?;
    let annotation_values = as_object(field(object, "annotations")?)?;
    let mut annotations = BTreeMap::new();
    for (key, value) in annotation_values {
        let record = as_object(value)?;
        let spans = match field(record, "supporting_spans")? {
            JsonValue::Array(items) => items
                .iter()
                .map(decode_supporting_span)
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(malformed()),
        };
        annotations.insert(
            key.clone(),
            PackageAnnotationRecord {
                adjudication_id: string_field(record, "adjudication_id")?,
                left_id: string_field(record, "left_id")?,
                right_id: string_field(record, "right_id")?,
                group_id: optional_string_field(record, "group_id")?,
                label: decode_label(field(record, "label")?)?,
                hard_negative_class: decode_hard_negative(field(record, "hard_negative_class")?)?,
                adjudicator: string_field(record, "adjudicator")?,
                adjudicated_on: string_field(record, "adjudicated_on")?,
                definition_version: string_field(record, "definition_version")?,
                rationale: string_field(record, "rationale")?,
                supporting_spans: spans,
            },
        );
    }
    let resolutions = match field(object, "conflict_resolutions")? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let record = as_object(item)?;
                Ok(ConflictResolutionRecord {
                    conflict_key: string_field(record, "conflict_key")?,
                    prior_adjudication_ids: string_array(field(record, "prior_adjudication_ids")?)?,
                    resolved_adjudication_id: string_field(record, "resolved_adjudication_id")?,
                    resolved_label: decode_label(field(record, "resolved_label")?)?,
                    resolving_adjudicator: string_field(record, "resolving_adjudicator")?,
                    resolved_on: string_field(record, "resolved_on")?,
                    definition_version: string_field(record, "definition_version")?,
                    rationale: string_field(record, "rationale")?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(malformed()),
    };
    validate_conflict_resolutions(&resolutions, &annotations)?;
    if annotations_to_json_string(&ontology_version, &annotations, &resolutions).as_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_annotations_json"));
    }
    Ok(DecodedAnnotations {
        ontology_version,
        annotations,
        conflict_resolutions: resolutions,
    })
}

fn decode_stratum(value: &JsonValue) -> Result<ExampleStratum, DatasetError> {
    let object = as_object(value)?;
    Ok(ExampleStratum {
        modality: optional_string_field(object, "modality")?,
        language: optional_string_field(object, "language")?,
        length_regime: optional_string_field(object, "length_regime")?,
        cohort_size_regime: optional_string_field(object, "cohort_size_regime")?,
        group_size_regime: optional_string_field(object, "group_size_regime")?,
        assignment_family: optional_string_field(object, "assignment_family")?,
    })
}

fn decode_provenance(value: &JsonValue) -> Result<GenerationProvenance, DatasetError> {
    let object = as_object(value)?;
    Ok(GenerationProvenance {
        generator_name: string_field(object, "generator_name")?,
        generator_source: string_field(object, "generator_source")?,
        generator_source_sha256: string_field(object, "generator_source_sha256")?,
        command: string_field(object, "command")?,
        deterministic: bool_field(object, "deterministic")?,
        seed: optional_string_field(object, "seed")?,
        generated_on: string_field(object, "generated_on")?,
        method: string_field(object, "method")?,
    })
}

/// Decode `companion_metadata.json` and require canonical serialization.
pub fn decode_companion_metadata_json(
    raw: &[u8],
) -> Result<BTreeMap<String, PackageCompanionRecord>, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    let mut companion = BTreeMap::new();
    for (example_id, value) in object {
        let record = as_object(value)?;
        let generation_provenance = match field(record, "generation_provenance")? {
            JsonValue::Null => None,
            value => Some(decode_provenance(value)?),
        };
        companion.insert(
            example_id.clone(),
            PackageCompanionRecord {
                hard_negative_class: decode_hard_negative(field(record, "hard_negative_class")?)?,
                synthetic: bool_field(record, "synthetic")?,
                adjudication_id: string_field(record, "adjudication_id")?,
                component_id: string_field(record, "component_id")?,
                stratum: decode_stratum(field(record, "stratum")?)?,
                calibration_part: decode_calibration_part(field(record, "calibration_part")?)?,
                generation_provenance,
            },
        );
    }
    if companion_metadata_to_json_string(&companion).as_bytes() != raw {
        return Err(DatasetError::InvalidInput(
            "non_canonical_companion_metadata_json",
        ));
    }
    Ok(companion)
}

fn decode_split_u64_map(value: &JsonValue) -> Result<BTreeMap<Split, u64>, DatasetError> {
    let object = as_object(value)?;
    let mut map = BTreeMap::new();
    for (key, value) in object {
        let split = match key.as_str() {
            "train" => Split::Train,
            "calibration" => Split::Calibration,
            "test" => Split::Test,
            _ => return Err(malformed()),
        };
        let JsonValue::Number(number) = value else {
            return Err(malformed());
        };
        map.insert(split, number.parse().map_err(|_| malformed())?);
    }
    Ok(map)
}

fn decode_split_i64_map(value: &JsonValue) -> Result<BTreeMap<Split, i64>, DatasetError> {
    let object = as_object(value)?;
    let mut map = BTreeMap::new();
    for (key, value) in object {
        let split = match key.as_str() {
            "train" => Split::Train,
            "calibration" => Split::Calibration,
            "test" => Split::Test,
            _ => return Err(malformed()),
        };
        let JsonValue::Number(number) = value else {
            return Err(malformed());
        };
        map.insert(split, number.parse().map_err(|_| malformed())?);
    }
    Ok(map)
}

fn decode_unit_kind(value: &str) -> Result<LeakageUnitKind, DatasetError> {
    match value {
        "Author" => Ok(LeakageUnitKind::Author),
        "CopyingCluster" => Ok(LeakageUnitKind::CopyingCluster),
        "NearDuplicateCluster" => Ok(LeakageUnitKind::NearDuplicateCluster),
        "SharedSourceTemplate" => Ok(LeakageUnitKind::SharedSourceTemplate),
        _ => Err(malformed()),
    }
}

/// Decode `split_proof.json` and require canonical serialization.
pub fn decode_split_proof_json(raw: &[u8]) -> Result<SplitProof, DatasetError> {
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value)?;
    let mut unit_assignments: BTreeMap<Split, Vec<LeakageUnit>> = BTreeMap::new();
    for (key, value) in as_object(field(object, "unit_assignments")?)? {
        let split = match key.as_str() {
            "train" => Split::Train,
            "calibration" => Split::Calibration,
            "test" => Split::Test,
            _ => return Err(malformed()),
        };
        let JsonValue::Array(items) = value else {
            return Err(malformed());
        };
        let mut units = Vec::new();
        for item in items {
            let unit = as_object(item)?;
            units.push(LeakageUnit {
                kind: decode_unit_kind(&string_field(unit, "kind")?)?,
                id: string_field(unit, "id")?,
            });
        }
        unit_assignments.insert(split, units);
    }
    let forced = as_object(field(object, "forced_constraints")?)?;
    let forced_constraints = ForcedConstraints {
        synthetic_components_to_train: u64_field(forced, "synthetic_components_to_train")?,
        held_out_components_to_test: u64_field(forced, "held_out_components_to_test")?,
    };
    let mut hard_negative_class_counts = BTreeMap::new();
    for class in HardNegativeClass::ALL {
        let counts = field(object, "hard_negative_class_counts")?;
        let class_value = field(as_object(counts)?, class.as_str())?;
        hard_negative_class_counts.insert(class, decode_split_u64_map(class_value)?);
    }
    let package_kind = match string_field(object, "package_kind")?.as_str() {
        "full" => PackageKind::Full,
        "development_subset" => PackageKind::DevelopmentSubset,
        _ => return Err(malformed()),
    };
    let optional_hash = |name: &str| -> Result<Option<String>, DatasetError> {
        optional_string_field(object, name)
    };
    let held_out_unit_kind = match field(object, "held_out_unit_kind")? {
        JsonValue::Null => None,
        JsonValue::String(value) => Some(match value.as_str() {
            "Time" => HeldOutUnitKind::Time,
            "Offering" => HeldOutUnitKind::Offering,
            _ => return Err(malformed()),
        }),
        _ => return Err(malformed()),
    };
    let proof = SplitProof {
        policy_version: string_field(object, "policy_version")?,
        seed: string_field(object, "seed")?,
        ontology_version: string_field(object, "ontology_version")?,
        near_duplicate_version: string_field(object, "near_duplicate_version")?,
        counts_by_split: decode_split_u64_map(field(object, "counts_by_split")?)?,
        unit_assignments,
        target_group_counts: decode_split_u64_map(field(object, "target_group_counts")?)?,
        actual_group_counts: decode_split_u64_map(field(object, "actual_group_counts")?)?,
        target_example_counts: decode_split_u64_map(field(object, "target_example_counts")?)?,
        group_count_deviations: decode_split_i64_map(field(object, "group_count_deviations")?)?,
        forced_constraints,
        hard_negative_class_counts,
        calibration_fit_component_ids: string_array(field(
            object,
            "calibration_fit_component_ids",
        )?)?,
        calibration_check_component_ids: string_array(field(
            object,
            "calibration_check_component_ids",
        )?)?,
        calibration_fit_group_count: u64_field(object, "calibration_fit_group_count")?,
        calibration_check_group_count: u64_field(object, "calibration_check_group_count")?,
        calibration_fit_example_count: u64_field(object, "calibration_fit_example_count")?,
        calibration_check_example_count: u64_field(object, "calibration_check_example_count")?,
        blocked_or_unsupported_strata: string_array(field(
            object,
            "blocked_or_unsupported_strata",
        )?)?,
        zero_crossing_verified: bool_field(object, "zero_crossing_verified")?,
        near_duplicate_edges_crossing_splits: u64_field(
            object,
            "near_duplicate_edges_crossing_splits",
        )?,
        synthetic_train_only_verified: bool_field(object, "synthetic_train_only_verified")?,
        held_out_unit_kind,
        exchange_sha256: string_field(object, "exchange_sha256")?,
        metadata_sha256: string_field(object, "metadata_sha256")?,
        adjudication_sha256: string_field(object, "adjudication_sha256")?,
        content_manifest_sha256: string_field(object, "content_manifest_sha256")?,
        immutable_version: string_field(object, "immutable_version")?,
        package_kind,
        source_package_sha256: optional_hash("source_package_sha256")?,
        source_split_proof_sha256: optional_hash("source_split_proof_sha256")?,
    };
    proof.validate()?;
    if proof.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_split_proof_json"));
    }
    Ok(proof)
}

/// Fully decoded and independently validated full package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPackage {
    pub manifest: PackageManifest,
    pub annotations: BTreeMap<String, PackageAnnotationRecord>,
    pub conflict_resolutions: Vec<ConflictResolutionRecord>,
    pub companion: BTreeMap<String, PackageCompanionRecord>,
    pub content_manifest: ContentManifest,
    pub exchange: DatasetSplitExchange,
    pub split_proof: SplitProof,
    pub digests: PackageDigestManifest,
}

/// Decode every artifact from raw package files and verify all invariants.
pub fn decode_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<DecodedPackage, DatasetError> {
    let digests = verify_package_digests(files)?;
    let get = |name: &str| -> Result<&[u8], DatasetError> {
        files
            .get(name)
            .map(Vec::as_slice)
            .ok_or(DatasetError::InvalidInput("missing_package_artifact"))
    };
    let manifest = decode_package_manifest(get("manifest.json")?)?;
    if manifest.package_id != digests.package_id
        || manifest.package_version != digests.package_version
    {
        return Err(DatasetError::InvalidInput(
            "digest_manifest_identity_mismatch",
        ));
    }
    let decoded_annotations = decode_annotations_json(get("annotations.json")?)?;
    if decoded_annotations.ontology_version != manifest.ontology_version {
        return Err(DatasetError::InvalidInput("annotations_ontology_mismatch"));
    }
    let companion = decode_companion_metadata_json(get("companion_metadata.json")?)?;
    let content_manifest = decode_content_manifest_json(get("content_manifest.json")?)?;
    let exchange = decode_exchange_json(get("exchange.json")?)?;
    let split_proof = decode_split_proof_json(get("split_proof.json")?)?;
    if manifest.package_kind != split_proof.package_kind {
        return Err(DatasetError::InvalidInput("package_kind_mismatch"));
    }
    if manifest.package_kind == PackageKind::DevelopmentSubset {
        if exchange.examples.iter().any(|row| row.split == Split::Test) {
            return Err(DatasetError::InvalidInput(
                "test_rows_in_development_subset",
            ));
        }
        let forbidden_test_key = split_proof.counts_by_split.contains_key(&Split::Test)
            || split_proof.target_group_counts.contains_key(&Split::Test)
            || split_proof.actual_group_counts.contains_key(&Split::Test)
            || split_proof.target_example_counts.contains_key(&Split::Test)
            || split_proof
                .group_count_deviations
                .contains_key(&Split::Test)
            || split_proof.unit_assignments.contains_key(&Split::Test)
            || split_proof
                .hard_negative_class_counts
                .values()
                .any(|counts| counts.contains_key(&Split::Test));
        if forbidden_test_key {
            return Err(DatasetError::InvalidInput(
                "test_proof_key_in_development_subset",
            ));
        }
        let referenced_annotations: BTreeSet<&str> = companion
            .values()
            .map(|record| record.adjudication_id.as_str())
            .collect();
        let historical_annotations: BTreeSet<&str> = decoded_annotations
            .conflict_resolutions
            .iter()
            .flat_map(|resolution| resolution.prior_adjudication_ids.iter().map(String::as_str))
            .collect();
        if decoded_annotations.annotations.keys().any(|id| {
            !referenced_annotations.contains(id.as_str())
                && !historical_annotations.contains(id.as_str())
        }) {
            return Err(DatasetError::InvalidInput("unreferenced_subset_annotation"));
        }
    }
    crate::package::validate_package_records(
        &manifest,
        &decoded_annotations.annotations,
        &companion,
        &content_manifest,
        &exchange,
        &split_proof,
        &decoded_annotations.conflict_resolutions,
    )?;
    if split_proof.ontology_version != manifest.ontology_version {
        return Err(DatasetError::InvalidInput(
            "split_proof_ontology_version_mismatch",
        ));
    }
    if split_proof.immutable_version != format!("split-proof/{}", manifest.package_version) {
        return Err(DatasetError::InvalidInput("immutable_version_mismatch"));
    }
    for (name, expected) in [
        ("exchange.json", &split_proof.exchange_sha256),
        ("companion_metadata.json", &split_proof.metadata_sha256),
        ("annotations.json", &split_proof.adjudication_sha256),
        (
            "content_manifest.json",
            &split_proof.content_manifest_sha256,
        ),
    ] {
        if digests.entries.get(name) != Some(expected) {
            return Err(DatasetError::InvalidInput(
                "split_proof_artifact_digest_mismatch",
            ));
        }
    }
    let originals: BTreeMap<String, Vec<u8>> = files
        .iter()
        .filter(|(path, _)| !crate::package::RESERVED_ROOT_ARTIFACTS.contains(&path.as_str()))
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    let summary = manifest.validate_contents(&originals)?;
    if !summary.oversized_file_ids.is_empty() {
        return Err(DatasetError::InvalidInput("per_file_size_limit_exceeded"));
    }
    crate::package::validate_package_near_duplicates(
        &manifest,
        &content_manifest,
        &companion,
        &exchange,
        &originals,
    )?;
    Ok(DecodedPackage {
        manifest,
        annotations: decoded_annotations.annotations,
        conflict_resolutions: decoded_annotations.conflict_resolutions,
        companion,
        content_manifest,
        exchange,
        split_proof,
        digests,
    })
}

/// Decode and validate a full package.
pub fn decode_full_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<DecodedPackage, DatasetError> {
    let package = decode_package_files(files)?;
    if package.manifest.package_kind != PackageKind::Full {
        return Err(DatasetError::InvalidInput("expected_full_package"));
    }
    Ok(package)
}

fn canonical_unordered_pair(left_id: &str, right_id: &str) -> (String, String) {
    if left_id <= right_id {
        (left_id.to_owned(), right_id.to_owned())
    } else {
        (right_id.to_owned(), left_id.to_owned())
    }
}

/// Build a development-subset package from a decoded full package. The new
/// package id/version are supplied by the caller; all test rows, gold spans,
/// content references and proof test-unit keys are removed and re-sealed.
pub fn build_development_subset_files(
    full_files: &BTreeMap<String, Vec<u8>>,
    package_id: &str,
    package_version: &str,
) -> Result<BTreeMap<String, Vec<u8>>, DatasetError> {
    let full = decode_full_package_files(full_files)?;
    if package_id == full.manifest.package_id || package_version == full.manifest.package_version {
        return Err(DatasetError::InvalidInput(
            "subset_requires_new_package_identity",
        ));
    }
    let included_ids: BTreeSet<&str> = full
        .exchange
        .examples
        .iter()
        .filter(|row| row.split != Split::Test)
        .map(|row| row.example_id.as_str())
        .collect();
    let exchange = DatasetSplitExchange {
        examples: full
            .exchange
            .examples
            .iter()
            .filter(|row| included_ids.contains(row.example_id.as_str()))
            .cloned()
            .collect(),
    };
    let companion: BTreeMap<String, PackageCompanionRecord> = full
        .companion
        .iter()
        .filter(|(example_id, _)| included_ids.contains(example_id.as_str()))
        .map(|(id, record)| (id.clone(), record.clone()))
        .collect();
    let content_manifest = ContentManifest {
        entries: full
            .content_manifest
            .entries
            .iter()
            .filter(|entry| included_ids.contains(entry.example_id.as_str()))
            .cloned()
            .collect(),
    };
    let needed_file_ids: BTreeSet<&str> = content_manifest
        .entries
        .iter()
        .map(|entry| entry.file_id.as_str())
        .collect();
    let submissions: Vec<PackageSubmission> = full
        .manifest
        .submissions
        .iter()
        .filter_map(|submission| {
            let files: Vec<PackageFileReference> = submission
                .files
                .iter()
                .filter(|file| needed_file_ids.contains(file.file_id.as_str()))
                .cloned()
                .collect();
            if files.is_empty() {
                None
            } else {
                Some(PackageSubmission {
                    submission_id: submission.submission_id.clone(),
                    author_key: submission.author_key.clone(),
                    cohort_id: submission.cohort_id.clone(),
                    assignment_id: submission.assignment_id.clone(),
                    files,
                })
            }
        })
        .collect();
    let submitted_ids: BTreeSet<&str> = submissions
        .iter()
        .map(|submission| submission.submission_id.as_str())
        .collect();
    let mut test_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for row in &full.exchange.examples {
        if row.split != Split::Test {
            continue;
        }
        test_pairs.insert(canonical_unordered_pair(&row.left_id, &row.right_id));
    }
    let annotation_ids: BTreeSet<&str> = companion
        .values()
        .map(|record| record.adjudication_id.as_str())
        .collect();
    let mut annotations: BTreeMap<String, PackageAnnotationRecord> = full
        .annotations
        .iter()
        .filter(|(id, _)| annotation_ids.contains(id.as_str()))
        .map(|(id, record)| (id.clone(), record.clone()))
        .collect();
    // A retained resolution must keep every historical prior adjudication it
    // names. Retain included-split history whose gold spans still resolve to
    // subset content, and fail closed when the required history belongs to
    // withheld test rows or excluded content. Never pull test records back in
    // and never drop a prior to make the subset appear valid.
    let mut retained_resolution_indices: BTreeSet<usize> = BTreeSet::new();
    loop {
        let mut changed = false;
        for (index, resolution) in full.conflict_resolutions.iter().enumerate() {
            if retained_resolution_indices.contains(&index)
                || !annotations.contains_key(&resolution.resolved_adjudication_id)
            {
                continue;
            }
            for prior_id in &resolution.prior_adjudication_ids {
                if annotations.contains_key(prior_id) {
                    continue;
                }
                let prior = full
                    .annotations
                    .get(prior_id)
                    .ok_or(DatasetError::InvalidInput("unknown_prior_adjudication"))?;
                let prior_pair = canonical_unordered_pair(&prior.left_id, &prior.right_id);
                let withheld_test_adjudication = test_pairs.contains(&prior_pair);
                let subset_prerequisites_present = !withheld_test_adjudication
                    && submitted_ids.contains(prior.left_id.as_str())
                    && submitted_ids.contains(prior.right_id.as_str());
                if !subset_prerequisites_present {
                    return Err(DatasetError::InvalidInput(
                        "conflict_history_requires_excluded_adjudication",
                    ));
                }
                for span in &prior.supporting_spans {
                    let submission_id = match span.side {
                        Side::Left => prior.left_id.as_str(),
                        Side::Right => prior.right_id.as_str(),
                    };
                    let resolved = submissions
                        .iter()
                        .find(|submission| submission.submission_id == submission_id)
                        .and_then(|submission| {
                            submission
                                .files
                                .iter()
                                .find(|file| file.file_id == span.file_id)
                        });
                    let Some(file) = resolved else {
                        return Err(DatasetError::InvalidInput(
                            "conflict_history_requires_excluded_adjudication",
                        ));
                    };
                    if file.content_sha256 != span.content_sha256
                        || span.end_byte > file.byte_length
                    {
                        return Err(DatasetError::InvalidInput(
                            "conflict_history_requires_excluded_adjudication",
                        ));
                    }
                }
                annotations.insert(prior_id.clone(), prior.clone());
                changed = true;
            }
            if retained_resolution_indices.insert(index) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let resolutions: Vec<ConflictResolutionRecord> = full
        .conflict_resolutions
        .iter()
        .enumerate()
        .filter(|(index, _)| retained_resolution_indices.contains(index))
        .map(|(_, resolution)| resolution.clone())
        .collect();
    let manifest = PackageManifest {
        package_id: package_id.to_owned(),
        package_version: package_version.to_owned(),
        schema_version: full.manifest.schema_version.clone(),
        package_kind: PackageKind::DevelopmentSubset,
        ontology_version: full.manifest.ontology_version.clone(),
        scope: full.manifest.scope.clone(),
        submissions,
    };
    let mut proof = full.split_proof.clone();
    proof.package_kind = PackageKind::DevelopmentSubset;
    proof.source_package_sha256 = Some(full.digests.package_sha256.clone());
    proof.source_split_proof_sha256 =
        Some(sha256_hex(full.split_proof.to_json_string().as_bytes()));
    proof.immutable_version = format!("split-proof/{package_version}");
    proof.counts_by_split.remove(&Split::Test);
    proof.target_group_counts.remove(&Split::Test);
    proof.actual_group_counts.remove(&Split::Test);
    proof.target_example_counts.remove(&Split::Test);
    proof.group_count_deviations.remove(&Split::Test);
    proof.unit_assignments.remove(&Split::Test);
    for counts in proof.hard_negative_class_counts.values_mut() {
        counts.remove(&Split::Test);
    }
    let annotations_json =
        annotations_to_json_string(&manifest.ontology_version, &annotations, &resolutions);
    let companion_json = companion_metadata_to_json_string(&companion);
    let content_json = content_manifest.to_json_string();
    let exchange_json = exchange.to_json_string();
    proof.exchange_sha256 = sha256_hex(exchange_json.as_bytes());
    proof.metadata_sha256 = sha256_hex(companion_json.as_bytes());
    proof.adjudication_sha256 = sha256_hex(annotations_json.as_bytes());
    proof.content_manifest_sha256 = sha256_hex(content_json.as_bytes());
    proof.validate()?;

    let needed_paths: BTreeSet<&str> = manifest
        .submissions
        .iter()
        .flat_map(|submission| submission.files.iter().map(|file| file.path.as_str()))
        .collect();
    let mut files: BTreeMap<String, Vec<u8>> = full_files
        .iter()
        .filter(|(path, _)| {
            !crate::package::RESERVED_ROOT_ARTIFACTS.contains(&path.as_str())
                && needed_paths.contains(path.as_str())
        })
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    files.insert("manifest.json".to_owned(), manifest.to_json_bytes());
    files.insert("annotations.json".to_owned(), annotations_json.into_bytes());
    files.insert(
        "companion_metadata.json".to_owned(),
        companion_json.into_bytes(),
    );
    files.insert(
        "content_manifest.json".to_owned(),
        content_json.into_bytes(),
    );
    files.insert("exchange.json".to_owned(), exchange_json.into_bytes());
    files.insert(
        "split_proof.json".to_owned(),
        proof.to_json_string().into_bytes(),
    );
    let digest = PackageDigestManifest::from_artifact_bytes(
        &manifest.package_id,
        &manifest.package_version,
        &files,
    )?;
    files.insert(
        "digests.json".to_owned(),
        digest.to_json_string().into_bytes(),
    );
    decode_package_files(&files)?;
    Ok(files)
}
