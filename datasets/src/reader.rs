//! Independent JSON decoding of canonical package artifacts.

use std::collections::BTreeMap;

use crate::json::{JsonValue, parse_json_bytes};
use crate::{
    ContentManifest, ContentManifestEntry, DatasetError, DatasetScope, DatasetSplitExchange, Label,
    PackageFileReference, PackageKind, PackageManifest, PackageSubmission, Side, Split,
    SplitExample,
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
