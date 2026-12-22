//! Independent JSON decoding of canonical package artifacts.
//!
//! Full packages use manifest `schema_version` `"3"` with
//! `package_kind: "full"`; derived development subsets use `"2"` with
//! `package_kind: "development_subset"`. Every artifact is decoded strictly
//! and must match its exact canonical serialization byte for byte.

use std::collections::{BTreeMap, BTreeSet};

use crate::json::{JsonValue, parse_json_bytes};
use crate::sha256::sha256_hex;
use crate::{
    CalibrationPart, ConflictResolutionRecord, ContentManifest, ContentManifestEntry, DatasetError,
    DatasetScope, DatasetSplitExchange, ExampleStratum, HardNegativeClass, HeldOutUnitKind, Label,
    LeakageUnit, LeakageUnitKind, PackageAnnotationRecord, PackageCompanionRecord,
    PackageDigestManifest, PackageFileReference, PackageKind, PackageManifest, PackageSubmission,
    Side, Split, SplitExample, SplitProof, SupportingSpan, annotations_to_json_string,
    companion_metadata_to_json_string, validate_conflict_resolutions, verify_package_digests,
};

const FULL_SCHEMA_VERSION: &str = "3";
const DEVELOPMENT_SUBSET_SCHEMA_VERSION: &str = "2";
const ANNOTATIONS_SCHEMA_VERSION: &str = "1";

fn malformed_package_manifest() -> DatasetError {
    DatasetError::InvalidInput("malformed_package_manifest")
}

fn malformed_exchange_json() -> DatasetError {
    DatasetError::InvalidInput("malformed_exchange_json")
}

fn malformed_content_manifest_json() -> DatasetError {
    DatasetError::InvalidInput("malformed_content_manifest_json")
}

fn malformed_annotations_json() -> DatasetError {
    DatasetError::InvalidInput("malformed_annotations_json")
}

fn malformed_companion_metadata_json() -> DatasetError {
    DatasetError::InvalidInput("malformed_companion_metadata_json")
}

fn malformed_split_proof_json() -> DatasetError {
    DatasetError::InvalidInput("malformed_split_proof_json")
}

fn as_object<'a>(
    value: &'a JsonValue,
    error: &DatasetError,
) -> Result<&'a BTreeMap<String, JsonValue>, DatasetError> {
    value.as_object().ok_or_else(|| error.clone())
}

fn field<'a>(
    object: &'a BTreeMap<String, JsonValue>,
    name: &str,
    error: &DatasetError,
) -> Result<&'a JsonValue, DatasetError> {
    object.get(name).ok_or_else(|| error.clone())
}

fn string_field(
    object: &BTreeMap<String, JsonValue>,
    name: &str,
    error: &DatasetError,
) -> Result<String, DatasetError> {
    field(object, name, error)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| error.clone())
}

fn optional_string_field(
    object: &BTreeMap<String, JsonValue>,
    name: &str,
    error: &DatasetError,
) -> Result<Option<String>, DatasetError> {
    match object.get(name) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(error.clone()),
    }
}

fn bool_field(
    object: &BTreeMap<String, JsonValue>,
    name: &str,
    error: &DatasetError,
) -> Result<bool, DatasetError> {
    match field(object, name, error)? {
        JsonValue::Bool(value) => Ok(*value),
        _ => Err(error.clone()),
    }
}

fn u64_field(
    object: &BTreeMap<String, JsonValue>,
    name: &str,
    error: &DatasetError,
) -> Result<u64, DatasetError> {
    match field(object, name, error)? {
        JsonValue::Number(value) => value.parse().map_err(|_| error.clone()),
        _ => Err(error.clone()),
    }
}

fn string_array(value: &JsonValue, error: &DatasetError) -> Result<Vec<String>, DatasetError> {
    match value {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| error.clone())
            })
            .collect(),
        _ => Err(error.clone()),
    }
}

fn decode_package_kind(value: &JsonValue, error: &DatasetError) -> Result<PackageKind, DatasetError> {
    match value.as_str() {
        Some("full") => Ok(PackageKind::Full),
        Some("development_subset") => Ok(PackageKind::DevelopmentSubset),
        _ => Err(error.clone()),
    }
}

fn file_reference(
    value: &JsonValue,
    error: &DatasetError,
) -> Result<PackageFileReference, DatasetError> {
    let object = as_object(value, error)?;
    Ok(PackageFileReference {
        file_id: string_field(object, "file_id", error)?,
        path: string_field(object, "path", error)?,
        media_type: string_field(object, "media_type", error)?,
        encoding: string_field(object, "encoding", error)?,
        byte_length: u64_field(object, "byte_length", error)?,
        content_sha256: string_field(object, "content_sha256", error)?,
    })
}

/// Decode `manifest.json` and require the exact canonical serialization.
pub fn decode_package_manifest(raw: &[u8]) -> Result<PackageManifest, DatasetError> {
    let error = malformed_package_manifest();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    let schema_version = match object.get("schema_version") {
        Some(JsonValue::String(version)) => version.clone(),
        _ => return Err(DatasetError::InvalidInput("invalid_package_schema_version")),
    };
    let package_kind = decode_package_kind(field(object, "package_kind", &error)?, &error)?;
    let expected_schema_version = match package_kind {
        PackageKind::Full => FULL_SCHEMA_VERSION,
        PackageKind::DevelopmentSubset => DEVELOPMENT_SUBSET_SCHEMA_VERSION,
    };
    if schema_version != expected_schema_version {
        return Err(DatasetError::InvalidInput("invalid_package_schema_version"));
    }
    let scope = as_object(field(object, "scope", &error)?, &error)?;
    let submissions = match field(object, "submissions", &error)? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let submission = as_object(item, &error)?;
                let files = match field(submission, "files", &error)? {
                    JsonValue::Array(files) => files
                        .iter()
                        .map(|file| file_reference(file, &error))
                        .collect::<Result<Vec<_>, _>>()?,
                    _ => return Err(error.clone()),
                };
                Ok(PackageSubmission {
                    submission_id: string_field(submission, "submission_id", &error)?,
                    author_key: optional_string_field(submission, "author_key", &error)?,
                    cohort_id: string_field(submission, "cohort_id", &error)?,
                    assignment_id: string_field(submission, "assignment_id", &error)?,
                    files,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(error),
    };
    let manifest = PackageManifest {
        package_id: string_field(object, "package_id", &error)?,
        package_version: string_field(object, "package_version", &error)?,
        schema_version,
        package_kind,
        ontology_version: string_field(object, "ontology_version", &error)?,
        scope: DatasetScope {
            assignment_id: string_field(scope, "assignment_id", &error)?,
            cohort_ids: string_array(field(scope, "cohort_ids", &error)?, &error)?,
        },
        submissions,
    };
    manifest.validate()?;
    if manifest.to_json_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_package_manifest"));
    }
    Ok(manifest)
}

fn decode_side(value: &JsonValue, error: &DatasetError) -> Result<Side, DatasetError> {
    match value.as_str() {
        Some("left") => Ok(Side::Left),
        Some("right") => Ok(Side::Right),
        _ => Err(error.clone()),
    }
}

fn decode_label(value: &JsonValue, error: &DatasetError) -> Result<Label, DatasetError> {
    let value = value.as_str().ok_or_else(|| error.clone())?;
    Label::ALL
        .into_iter()
        .find(|label| label.as_str() == value)
        .ok_or_else(|| error.clone())
}

fn decode_hard_negative(
    value: &JsonValue,
    error: &DatasetError,
) -> Result<Option<HardNegativeClass>, DatasetError> {
    match value {
        JsonValue::Null => Ok(None),
        JsonValue::String(value) => HardNegativeClass::ALL
            .into_iter()
            .find(|class| class.as_str() == value)
            .map(Some)
            .ok_or_else(|| error.clone()),
        _ => Err(error.clone()),
    }
}

fn decode_calibration_part(
    value: &JsonValue,
    error: &DatasetError,
) -> Result<Option<CalibrationPart>, DatasetError> {
    match value.as_str() {
        None if matches!(value, JsonValue::Null) => Ok(None),
        Some("fit") => Ok(Some(CalibrationPart::Fit)),
        Some("check") => Ok(Some(CalibrationPart::Check)),
        _ => Err(error.clone()),
    }
}

fn decode_split(value: &JsonValue, error: &DatasetError) -> Result<Split, DatasetError> {
    let value = value.as_str().ok_or_else(|| error.clone())?;
    match value {
        "train" => Ok(Split::Train),
        "calibration" => Ok(Split::Calibration),
        "test" => Ok(Split::Test),
        _ => Err(error.clone()),
    }
}

/// Decode `exchange.json` and require the exact canonical serialization.
pub fn decode_exchange_json(raw: &[u8]) -> Result<DatasetSplitExchange, DatasetError> {
    let error = malformed_exchange_json();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    let rows = match field(object, "examples", &error)? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let row = as_object(item, &error)?;
                Ok(SplitExample {
                    example_id: string_field(row, "example_id", &error)?,
                    left_id: string_field(row, "left_id", &error)?,
                    right_id: string_field(row, "right_id", &error)?,
                    label: decode_label(field(row, "label", &error)?, &error)?,
                    split: decode_split(field(row, "split", &error)?, &error)?,
                    source_group_id: string_field(row, "source_group_id", &error)?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(error),
    };
    let exchange = DatasetSplitExchange { examples: rows };
    if exchange.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_exchange_json"));
    }
    Ok(exchange)
}

/// Decode `content_manifest.json` and require the exact canonical serialization.
pub fn decode_content_manifest_json(raw: &[u8]) -> Result<ContentManifest, DatasetError> {
    let error = malformed_content_manifest_json();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    let entries = match field(object, "entries", &error)? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let entry = as_object(item, &error)?;
                Ok(ContentManifestEntry {
                    example_id: string_field(entry, "example_id", &error)?,
                    side: decode_side(field(entry, "side", &error)?, &error)?,
                    file_id: string_field(entry, "file_id", &error)?,
                    cohort_id: string_field(entry, "cohort_id", &error)?,
                    content_sha256: string_field(entry, "content_sha256", &error)?,
                    byte_length: u64_field(entry, "byte_length", &error)?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(error),
    };
    let manifest = ContentManifest { entries };
    if manifest.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput(
            "non_canonical_content_manifest_json",
        ));
    }
    Ok(manifest)
}

fn decode_supporting_span(
    value: &JsonValue,
    error: &DatasetError,
) -> Result<SupportingSpan, DatasetError> {
    let span = as_object(value, error)?;
    Ok(SupportingSpan {
        side: decode_side(field(span, "side", error)?, error)?,
        file_id: string_field(span, "file_id", error)?,
        content_sha256: string_field(span, "content_sha256", error)?,
        start_byte: u64_field(span, "start_byte", error)?,
        end_byte: u64_field(span, "end_byte", error)?,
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
    let error = malformed_annotations_json();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    match object.get("schema_version") {
        Some(JsonValue::String(version)) if version.as_str() == ANNOTATIONS_SCHEMA_VERSION => {}
        _ => return Err(DatasetError::InvalidInput("invalid_annotations_schema_version")),
    }
    let ontology_version = string_field(object, "ontology_version", &error)?;
    let annotation_values = as_object(field(object, "annotations", &error)?, &error)?;
    let mut annotations = BTreeMap::new();
    for (key, value) in annotation_values {
        let record = as_object(value, &error)?;
        let spans = match field(record, "supporting_spans", &error)? {
            JsonValue::Array(items) => items
                .iter()
                .map(|span| decode_supporting_span(span, &error))
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(error),
        };
        annotations.insert(
            key.clone(),
            PackageAnnotationRecord {
                adjudication_id: string_field(record, "adjudication_id", &error)?,
                left_id: string_field(record, "left_id", &error)?,
                right_id: string_field(record, "right_id", &error)?,
                group_id: optional_string_field(record, "group_id", &error)?,
                label: decode_label(field(record, "label", &error)?, &error)?,
                hard_negative_class: decode_hard_negative(
                    field(record, "hard_negative_class", &error)?,
                    &error,
                )?,
                definition_version: string_field(record, "definition_version", &error)?,
                rationale: string_field(record, "rationale", &error)?,
                supporting_spans: spans,
            },
        );
    }
    let resolutions = match field(object, "conflict_resolutions", &error)? {
        JsonValue::Array(items) => items
            .iter()
            .map(|item| {
                let record = as_object(item, &error)?;
                Ok(ConflictResolutionRecord {
                    conflict_key: string_field(record, "conflict_key", &error)?,
                    prior_adjudication_ids: string_array(
                        field(record, "prior_adjudication_ids", &error)?,
                        &error,
                    )?,
                    resolved_adjudication_id: string_field(
                        record,
                        "resolved_adjudication_id",
                        &error,
                    )?,
                    resolved_label: decode_label(
                        field(record, "resolved_label", &error)?,
                        &error,
                    )?,
                    definition_version: string_field(record, "definition_version", &error)?,
                    rationale: string_field(record, "rationale", &error)?,
                })
            })
            .collect::<Result<Vec<_>, DatasetError>>()?,
        _ => return Err(error),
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

fn decode_stratum(value: &JsonValue, error: &DatasetError) -> Result<ExampleStratum, DatasetError> {
    let object = as_object(value, error)?;
    Ok(ExampleStratum {
        modality: optional_string_field(object, "modality", error)?,
        language: optional_string_field(object, "language", error)?,
        length_regime: optional_string_field(object, "length_regime", error)?,
        cohort_size_regime: optional_string_field(object, "cohort_size_regime", error)?,
        group_size_regime: optional_string_field(object, "group_size_regime", error)?,
        assignment_family: optional_string_field(object, "assignment_family", error)?,
    })
}

fn decode_leakage_unit_kind(
    value: &str,
    error: &DatasetError,
) -> Result<LeakageUnitKind, DatasetError> {
    match value {
        "Author" => Ok(LeakageUnitKind::Author),
        "CopyingCluster" => Ok(LeakageUnitKind::CopyingCluster),
        "SharedSourceTemplate" => Ok(LeakageUnitKind::SharedSourceTemplate),
        "NearDuplicateCluster" => Err(DatasetError::InvalidInput(
            "derived_leakage_unit_in_metadata",
        )),
        _ => Err(error.clone()),
    }
}

fn decode_leakage_units(
    value: &JsonValue,
    error: &DatasetError,
) -> Result<Vec<LeakageUnit>, DatasetError> {
    let items = match value {
        JsonValue::Array(items) => items,
        _ => return Err(error.clone()),
    };
    let units = items
        .iter()
        .map(|item| {
            let object = as_object(item, error)?;
            Ok(LeakageUnit {
                kind: decode_leakage_unit_kind(
                    &string_field(object, "kind", error)?,
                    error,
                )?,
                id: string_field(object, "id", error)?,
            })
        })
        .collect::<Result<Vec<_>, DatasetError>>()?;
    if units.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(DatasetError::InvalidInput("leakage_units_not_sorted"));
    }
    for unit in &units {
        if unit.id.trim().is_empty() {
            return Err(DatasetError::InvalidInput("empty_leakage_unit_id"));
        }
    }
    Ok(units)
}

/// Decode `companion_metadata.json` and require canonical serialization.
pub fn decode_companion_metadata_json(
    raw: &[u8],
) -> Result<BTreeMap<String, PackageCompanionRecord>, DatasetError> {
    let error = malformed_companion_metadata_json();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    let mut companion = BTreeMap::new();
    for (example_id, value) in object {
        let record = as_object(value, &error)?;
        companion.insert(
            example_id.clone(),
            PackageCompanionRecord {
                hard_negative_class: decode_hard_negative(
                    field(record, "hard_negative_class", &error)?,
                    &error,
                )?,
                synthetic: bool_field(record, "synthetic", &error)?,
                adjudication_id: string_field(record, "adjudication_id", &error)?,
                component_id: string_field(record, "component_id", &error)?,
                leakage_units: decode_leakage_units(
                    field(record, "leakage_units", &error)?,
                    &error,
                )?,
                stratum: decode_stratum(field(record, "stratum", &error)?, &error)?,
                calibration_part: decode_calibration_part(
                    field(record, "calibration_part", &error)?,
                    &error,
                )?,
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

/// Decode `split_proof.json` and require canonical serialization.
pub fn decode_split_proof_json(raw: &[u8]) -> Result<SplitProof, DatasetError> {
    let error = malformed_split_proof_json();
    let value = parse_json_bytes(raw)?;
    let object = as_object(&value, &error)?;
    let package_kind = decode_package_kind(field(object, "package_kind", &error)?, &error)?;
    let held_out_unit_kind = match field(object, "held_out_unit_kind", &error)? {
        JsonValue::Null => None,
        JsonValue::String(value) => Some(match value.as_str() {
            "Time" => HeldOutUnitKind::Time,
            "Offering" => HeldOutUnitKind::Offering,
            _ => return Err(error),
        }),
        _ => return Err(error),
    };
    let held_out_example_ids = match package_kind {
        PackageKind::Full => {
            let Some(ids_value) = object.get("held_out_example_ids") else {
                return Err(DatasetError::InvalidInput("missing_held_out_example_ids"));
            };
            match ids_value {
                JsonValue::Null => None,
                JsonValue::Array(items) => Some(
                    items
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| error.clone())
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                _ => return Err(error),
            }
        }
        PackageKind::DevelopmentSubset => {
            if object.contains_key("held_out_example_ids") {
                return Err(DatasetError::InvalidInput(
                    "held_out_example_ids_in_development_subset",
                ));
            }
            None
        }
    };
    let proof = SplitProof {
        policy_version: string_field(object, "policy_version", &error)?,
        seed: string_field(object, "seed", &error)?,
        ontology_version: string_field(object, "ontology_version", &error)?,
        near_duplicate_version: string_field(object, "near_duplicate_version", &error)?,
        held_out_unit_kind,
        held_out_example_ids,
        immutable_version: string_field(object, "immutable_version", &error)?,
        package_kind,
        exchange_sha256: string_field(object, "exchange_sha256", &error)?,
        metadata_sha256: string_field(object, "metadata_sha256", &error)?,
        adjudication_sha256: string_field(object, "adjudication_sha256", &error)?,
        content_manifest_sha256: string_field(object, "content_manifest_sha256", &error)?,
        source_package_sha256: optional_string_field(object, "source_package_sha256", &error)?,
        source_split_proof_sha256: optional_string_field(
            object,
            "source_split_proof_sha256",
            &error,
        )?,
    };
    proof.validate()?;
    if proof.to_json_string().as_bytes() != raw {
        return Err(DatasetError::InvalidInput("non_canonical_split_proof_json"));
    }
    Ok(proof)
}

/// Fully decoded and independently validated package.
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

fn require_package_artifact<'a>(
    files: &'a BTreeMap<String, Vec<u8>>,
    name: &str,
) -> Result<&'a [u8], DatasetError> {
    files
        .get(name)
        .map(Vec::as_slice)
        .ok_or(DatasetError::InvalidInput("missing_package_artifact"))
}

struct DecodedMetadata {
    manifest: PackageManifest,
    decoded_annotations: DecodedAnnotations,
    companion: BTreeMap<String, PackageCompanionRecord>,
    content_manifest: ContentManifest,
    exchange: DatasetSplitExchange,
    split_proof: SplitProof,
}

fn decode_metadata_and_preflight<'a, F, G>(
    artifact: F,
    has_path: G,
) -> Result<(DecodedMetadata, BTreeSet<String>), DatasetError>
where
    F: Fn(&str) -> Result<&'a [u8], DatasetError>,
    G: Fn(&str) -> bool,
{
    let manifest = decode_package_manifest(artifact("manifest.json")?)?;
    let decoded_annotations = decode_annotations_json(artifact("annotations.json")?)?;
    if decoded_annotations.ontology_version != manifest.ontology_version {
        return Err(DatasetError::InvalidInput("annotations_ontology_mismatch"));
    }
    let companion = decode_companion_metadata_json(artifact("companion_metadata.json")?)?;
    let content_manifest = decode_content_manifest_json(artifact("content_manifest.json")?)?;
    let exchange = decode_exchange_json(artifact("exchange.json")?)?;
    let split_proof = decode_split_proof_json(artifact("split_proof.json")?)?;
    if manifest.package_kind != split_proof.package_kind {
        return Err(DatasetError::InvalidInput("package_kind_mismatch"));
    }
    if split_proof.ontology_version != manifest.ontology_version {
        return Err(DatasetError::InvalidInput(
            "split_proof_ontology_version_mismatch",
        ));
    }
    if split_proof.immutable_version != format!("split-proof/{}", manifest.package_version) {
        return Err(DatasetError::InvalidInput("immutable_version_mismatch"));
    }
    if manifest.package_kind == PackageKind::DevelopmentSubset {
        validate_visible_subset_records(
            &decoded_annotations,
            &companion,
            &content_manifest,
            &exchange,
        )?;
    }
    crate::package::validate_content_manifest(&manifest, &exchange, &content_manifest)?;
    let declared_paths: BTreeSet<String> = manifest
        .submissions
        .iter()
        .flat_map(|submission| submission.files.iter().map(|file| file.path.clone()))
        .collect();
    for reserved in crate::package::RESERVED_ROOT_ARTIFACTS {
        if !has_path(reserved) {
            return Err(DatasetError::InvalidInput("missing_package_artifact"));
        }
    }
    for path in declared_paths.iter() {
        if !has_path(path.as_str()) {
            return Err(DatasetError::InvalidInput("missing_package_file"));
        }
    }
    Ok((
        DecodedMetadata {
            manifest,
            decoded_annotations,
            companion,
            content_manifest,
            exchange,
            split_proof,
        },
        declared_paths,
    ))
}

fn validate_no_undeclared_paths<'a, I>(paths: I, declared: &BTreeSet<String>) -> Result<(), DatasetError>
where
    I: IntoIterator<Item = &'a str>,
{
    for path in paths {
        if crate::package::RESERVED_ROOT_ARTIFACTS.contains(&path) {
            continue;
        }
        if !declared.contains(path) {
            return Err(DatasetError::InvalidInput("unexpected_package_file"));
        }
    }
    Ok(())
}

/// Validate package metadata and exact path coverage without reading original
/// content bytes.
///
/// `root_artifacts` contains only the seven root JSON artifacts (keyed
/// canonically); `actual_paths` contains every regular file path found under
/// the package root. Returns the declared original content paths to read next.
pub(crate) fn preflight_package_metadata_paths(
    root_artifacts: &BTreeMap<String, Vec<u8>>,
    actual_paths: &BTreeSet<String>,
) -> Result<BTreeSet<String>, DatasetError> {
    let (_, declared_paths) = decode_metadata_and_preflight(
        |name| require_package_artifact(root_artifacts, name),
        |path| actual_paths.contains(path),
    )?;
    validate_no_undeclared_paths(actual_paths.iter().map(String::as_str), &declared_paths)?;
    Ok(declared_paths)
}

fn validate_visible_subset_records(
    decoded_annotations: &DecodedAnnotations,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    content_manifest: &ContentManifest,
    exchange: &DatasetSplitExchange,
) -> Result<(), DatasetError> {
    if exchange
        .examples
        .iter()
        .any(|row| row.split == Split::Test)
    {
        return Err(DatasetError::InvalidInput(
            "test_rows_in_development_subset",
        ));
    }
    let exchange_ids: BTreeSet<&str> = exchange
        .examples
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    if content_manifest
        .entries
        .iter()
        .any(|entry| !exchange_ids.contains(entry.example_id.as_str()))
    {
        return Err(DatasetError::InvalidInput(
            "test_content_reference_in_development_subset",
        ));
    }
    if companion
        .keys()
        .any(|example_id| !exchange_ids.contains(example_id.as_str()))
    {
        return Err(DatasetError::InvalidInput("companion_key_mismatch"));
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
    Ok(())
}

/// Decode every artifact from raw package files and verify all invariants.
///
/// The full package (`schema_version` `"3"`) is validated with complete
/// component reconstruction and grouped-split replay; a development subset
/// (`schema_version` `"2"`) is preflighted to reject test rows, test content
/// references, held-out trigger IDs, and any side/file metadata outside the
/// exact visible exchange/manifest/content coverage before original content is
/// read or hashed, then validated for visible-only invariants.
pub fn decode_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<DecodedPackage, DatasetError> {
    let (metadata, declared_paths) = decode_metadata_and_preflight(
        |name| require_package_artifact(files, name),
        |path| files.contains_key(path),
    )?;
    validate_no_undeclared_paths(files.keys().map(String::as_str), &declared_paths)?;
    let digests = verify_package_digests(files)?;
    if metadata.manifest.package_id != digests.package_id
        || metadata.manifest.package_version != digests.package_version
    {
        return Err(DatasetError::InvalidInput(
            "digest_manifest_identity_mismatch",
        ));
    }
    for (name, expected) in [
        ("exchange.json", &metadata.split_proof.exchange_sha256),
        (
            "companion_metadata.json",
            &metadata.split_proof.metadata_sha256,
        ),
        ("annotations.json", &metadata.split_proof.adjudication_sha256),
        (
            "content_manifest.json",
            &metadata.split_proof.content_manifest_sha256,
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
    crate::package::validate_package_records(
        &metadata.manifest,
        &metadata.decoded_annotations.annotations,
        &metadata.companion,
        &metadata.content_manifest,
        &metadata.exchange,
        &metadata.split_proof,
        &metadata.decoded_annotations.conflict_resolutions,
        &originals,
    )?;
    Ok(DecodedPackage {
        manifest: metadata.manifest,
        annotations: metadata.decoded_annotations.annotations,
        conflict_resolutions: metadata.decoded_annotations.conflict_resolutions,
        companion: metadata.companion,
        content_manifest: metadata.content_manifest,
        exchange: metadata.exchange,
        split_proof: metadata.split_proof,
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

/// Build a development-subset package from a validated full package.
///
/// The new package id/version are supplied by the caller. The full package is
/// validated first (including complete component reconstruction and
/// `grouped-split/1` replay). All test rows, gold spans, content references,
/// test leakage units and held-out trigger IDs are removed; required conflict
/// history is retained or the derivation fails closed; the result is re-sealed
/// with verbatim full `package_sha256` source binding and validated.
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
        schema_version: DEVELOPMENT_SUBSET_SCHEMA_VERSION.to_owned(),
        package_kind: PackageKind::DevelopmentSubset,
        ontology_version: full.manifest.ontology_version.clone(),
        scope: full.manifest.scope.clone(),
        submissions,
    };
    let full_proof_bytes = require_package_artifact(full_files, "split_proof.json")?;
    let mut proof = full.split_proof.clone();
    proof.package_kind = PackageKind::DevelopmentSubset;
    proof.held_out_example_ids = None;
    proof.source_package_sha256 = Some(full.digests.package_sha256.clone());
    proof.source_split_proof_sha256 = Some(sha256_hex(full_proof_bytes));
    proof.immutable_version = format!("split-proof/{package_version}");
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
