//! Typed authorized UTF-8 data-package manifest and digest validation.
//!
//! This is the pure data contract described by the updated REQ-065 package
//! schema. It performs standalone checks without building any other project,
//! using only the standard library. JSON decoding of on-disk artifacts belongs
//! to the surrounding distribution tooling; these records describe the values
//! that must survive that decoding.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::json::{JsonValue, parse_json_bytes};
use crate::resolver::is_safe_package_path;
use crate::sha256::sha256_hex;
use crate::validation::validate_span;
use crate::validation::{is_sha256_hex, require_present, validate_scope};
use crate::{
    CalibrationPart, ContentManifest, DatasetError, DatasetScope, DatasetSplitExchange,
    ExampleStratum, GenerationProvenance, HardNegativeClass, Label, Side, SplitProof,
    SupportingSpan,
};

/// Root-owned hard per-run limits (REQ-062).
pub const MAX_SUBMISSIONS: usize = 500;
pub const MAX_DECODED_BYTES_PER_FILE: u64 = 1_048_576;
pub const MAX_TOTAL_DECODED_BYTES: u64 = 33_554_432;
/// Shared pilot-package schema version used by the model-side standalone
/// resolver (`model/src/homework_model/pilot_package.py`).
pub const PACKAGE_SCHEMA_VERSION: &str = "1";

fn require_lower_sha256(value: &str, reason: &'static str) -> Result<(), DatasetError> {
    if is_sha256_hex(value)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(DatasetError::InvalidInput(reason))
    }
}

fn json_quote(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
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
    output
}

/// One immutable file reference inside the package manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageFileReference {
    pub file_id: String,
    pub path: String,
    pub media_type: String,
    pub encoding: String,
    pub byte_length: u64,
    pub content_sha256: String,
}

impl PackageFileReference {
    pub fn validate_descriptor(&self) -> Result<(), DatasetError> {
        require_present(&self.file_id, "missing_file_id")?;
        require_present(&self.path, "missing_package_path")?;
        if !is_safe_package_path(&self.path) {
            return Err(DatasetError::InvalidInput("unsafe_package_path"));
        }
        if !matches!(self.media_type.as_str(), "text" | "code" | "mixed") {
            return Err(DatasetError::InvalidInput("invalid_media_type"));
        }
        if !self.encoding.eq_ignore_ascii_case("utf-8")
            && !self.encoding.eq_ignore_ascii_case("utf8")
        {
            return Err(DatasetError::InvalidInput("invalid_encoding"));
        }
        require_lower_sha256(&self.content_sha256, "invalid_content_sha256")?;
        Ok(())
    }

    /// Validate one file's actual immutable bytes against its descriptor.
    ///
    /// A per-file limit violation is an isolated rejection; a caller can list
    /// such files with `PackageManifest::oversized_file_ids` before validating
    /// the remaining accepted files.
    pub fn validate_bytes(&self, bytes: &[u8]) -> Result<(), DatasetError> {
        self.validate_descriptor()?;
        if bytes.len() as u64 != self.byte_length {
            return Err(DatasetError::InvalidInput("byte_length_mismatch"));
        }
        if bytes.len() as u64 > MAX_DECODED_BYTES_PER_FILE {
            return Err(DatasetError::InvalidInput("file_size_limit_exceeded"));
        }
        if std::str::from_utf8(bytes).is_err() {
            return Err(DatasetError::InvalidInput("non_utf8_content"));
        }
        if sha256_hex(bytes) != self.content_sha256 {
            return Err(DatasetError::InvalidInput("content_hash_mismatch"));
        }
        Ok(())
    }

    /// Deterministic JSON object for `manifest.json`.
    pub fn to_json_string(&self) -> String {
        format!(
            "{{\"file_id\":{},\"path\":{},\"media_type\":{},\"encoding\":{},\"byte_length\":{},\"content_sha256\":{}}}",
            json_quote(&self.file_id),
            json_quote(&self.path),
            json_quote(&self.media_type),
            json_quote(&self.encoding),
            self.byte_length,
            json_quote(&self.content_sha256)
        )
    }
}

/// One immutable submission entry in the package manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageSubmission {
    pub submission_id: String,
    pub author_key: Option<String>,
    pub cohort_id: String,
    pub assignment_id: String,
    pub files: Vec<PackageFileReference>,
}

/// Summary returned after manifest validation and limit accounting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageSummary {
    pub submission_count: usize,
    pub file_count: usize,
    pub total_decoded_bytes: u64,
    /// Files that individually exceed the per-file limit. They are isolated
    /// (not truncated); aggregate excess still rejects the whole package.
    pub oversized_file_ids: Vec<String>,
}

/// Typed `manifest.json` content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    pub package_id: String,
    pub package_version: String,
    pub schema_version: String,
    pub package_kind: crate::PackageKind,
    pub ontology_version: String,
    pub scope: DatasetScope,
    pub submissions: Vec<PackageSubmission>,
}

impl PackageManifest {
    /// Validate schema fields, authorization coverage, unique ids, canonical
    /// paths, UTF-8 declarations, lowercase digests, and hard limits.
    pub fn validate(&self) -> Result<PackageSummary, DatasetError> {
        require_present(&self.package_id, "missing_package_id")?;
        require_present(&self.package_version, "missing_package_version")?;
        require_present(&self.schema_version, "missing_schema_version")?;
        if self.schema_version != PACKAGE_SCHEMA_VERSION {
            return Err(DatasetError::InvalidInput("invalid_package_schema_version"));
        }
        require_present(&self.ontology_version, "missing_ontology_version")?;
        validate_scope(&self.scope)?;

        if self.submissions.is_empty() {
            return Err(DatasetError::InvalidInput("empty_submissions"));
        }
        if self.submissions.len() > MAX_SUBMISSIONS {
            return Err(DatasetError::InvalidInput("submission_limit_exceeded"));
        }
        let authorized_cohorts: BTreeSet<&str> =
            self.scope.cohort_ids.iter().map(String::as_str).collect();
        let mut submission_ids: BTreeSet<&str> = BTreeSet::new();
        let mut file_ids: BTreeSet<&str> = BTreeSet::new();
        let mut paths: BTreeSet<&str> = BTreeSet::new();
        let mut file_count = 0usize;
        let mut total_decoded_bytes: u64 = 0;
        let mut oversized_file_ids = Vec::new();
        for submission in &self.submissions {
            require_present(&submission.submission_id, "missing_submission_id")?;
            require_present(&submission.cohort_id, "missing_submission_cohort_id")?;
            require_present(
                &submission.assignment_id,
                "missing_submission_assignment_id",
            )?;
            if let Some(author_key) = &submission.author_key {
                require_present(author_key, "empty_author_key")?;
            }
            if !submission_ids.insert(submission.submission_id.as_str()) {
                return Err(DatasetError::InvalidInput("duplicate_submission_id"));
            }
            if !authorized_cohorts.contains(submission.cohort_id.as_str())
                || submission.assignment_id != self.scope.assignment_id
            {
                return Err(DatasetError::Unauthorized);
            }
            if submission.files.is_empty() {
                return Err(DatasetError::InvalidInput("submission_without_files"));
            }
            for file in &submission.files {
                file.validate_descriptor()?;
                if RESERVED_ROOT_ARTIFACTS.contains(&file.path.as_str()) {
                    return Err(DatasetError::InvalidInput("reserved_package_artifact_path"));
                }
                if !file_ids.insert(file.file_id.as_str()) {
                    return Err(DatasetError::InvalidInput("duplicate_file_id"));
                }
                if !paths.insert(file.path.as_str()) {
                    return Err(DatasetError::InvalidInput("duplicate_package_path"));
                }
                file_count += 1;
                total_decoded_bytes = total_decoded_bytes
                    .checked_add(file.byte_length)
                    .ok_or(DatasetError::InvalidInput("byte_length_overflow"))?;
                if file.byte_length > MAX_DECODED_BYTES_PER_FILE {
                    oversized_file_ids.push(file.file_id.clone());
                }
            }
        }
        if total_decoded_bytes > MAX_TOTAL_DECODED_BYTES {
            return Err(DatasetError::InvalidInput("aggregate_size_limit_exceeded"));
        }
        Ok(PackageSummary {
            submission_count: self.submissions.len(),
            file_count,
            total_decoded_bytes,
            oversized_file_ids,
        })
    }

    /// Validate an exact set of on-disk file bytes against the manifest.
    ///
    /// Per-file oversized entries are reported in the returned summary for
    /// isolation rather than truncated; aggregate excess is rejected before
    /// acceptance. Missing and unexpected paths reject the package.
    pub fn validate_contents(
        &self,
        contents: &BTreeMap<String, Vec<u8>>,
    ) -> Result<PackageSummary, DatasetError> {
        let summary = self.validate()?;
        let declared: BTreeSet<&str> = self
            .submissions
            .iter()
            .flat_map(|submission| submission.files.iter().map(|file| file.path.as_str()))
            .collect();
        if contents
            .keys()
            .any(|path| !declared.contains(path.as_str()))
        {
            return Err(DatasetError::InvalidInput("unexpected_package_file"));
        }
        if declared.iter().any(|path| !contents.contains_key(*path)) {
            return Err(DatasetError::InvalidInput("missing_package_file"));
        }
        for submission in &self.submissions {
            for file in &submission.files {
                let bytes = contents
                    .get(&file.path)
                    .ok_or(DatasetError::InvalidInput("missing_package_file"))?;
                if file.byte_length > MAX_DECODED_BYTES_PER_FILE {
                    continue;
                }
                file.validate_bytes(bytes)?;
            }
        }
        Ok(summary)
    }
}

/// Typed digest manifest: lowercase SHA-256 values for required package
/// artifacts and every original file, plus package version/hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDigestManifest {
    pub package_id: String,
    pub package_version: String,
    pub package_sha256: String,
    pub entries: BTreeMap<String, String>,
}

impl PackageDigestManifest {
    pub const REQUIRED_ARTIFACTS: [&'static str; 6] = [
        "manifest.json",
        "annotations.json",
        "companion_metadata.json",
        "content_manifest.json",
        "exchange.json",
        "split_proof.json",
    ];

    /// Domain-separated preimage hash for a package digest manifest.
    pub fn compute_package_sha256(
        package_id: &str,
        package_version: &str,
        entries: &BTreeMap<String, String>,
    ) -> String {
        let entries = entries
            .iter()
            .map(|(path, digest)| format!("{}:{}", json_quote(path), json_quote(digest)))
            .collect::<Vec<_>>()
            .join(",");
        let payload = format!(
            "{{\"package_id\":{},\"package_version\":{},\"entries\":{{{}}}}}",
            json_quote(package_id),
            json_quote(package_version),
            entries
        );
        let mut bytes = b"homework-datasets/package-digest/v1\n".to_vec();
        bytes.extend_from_slice(payload.as_bytes());
        sha256_hex(&bytes)
    }

    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.package_id, "missing_package_id")?;
        require_present(&self.package_version, "missing_package_version")?;
        require_lower_sha256(&self.package_sha256, "invalid_package_sha256")?;
        if self.entries.is_empty() {
            return Err(DatasetError::InvalidInput("empty_digest_manifest"));
        }
        for (path, digest) in &self.entries {
            if !is_safe_package_path(path) {
                return Err(DatasetError::InvalidInput("unsafe_package_path"));
            }
            require_lower_sha256(digest, "invalid_artifact_sha256")?;
        }
        for required in Self::REQUIRED_ARTIFACTS {
            if !self.entries.contains_key(required) {
                return Err(DatasetError::InvalidInput("missing_required_digest_entry"));
            }
        }
        if self.package_sha256
            != Self::compute_package_sha256(&self.package_id, &self.package_version, &self.entries)
        {
            return Err(DatasetError::InvalidInput("package_sha256_mismatch"));
        }
        Ok(())
    }

    /// Require that the digest manifest covers every original file path in the
    /// typed manifest and agrees on package identity/version.
    pub fn validate_against_manifest(
        &self,
        manifest: &PackageManifest,
    ) -> Result<(), DatasetError> {
        self.validate()?;
        if self.package_id != manifest.package_id
            || self.package_version != manifest.package_version
        {
            return Err(DatasetError::InvalidInput(
                "digest_manifest_identity_mismatch",
            ));
        }
        for submission in &manifest.submissions {
            for file in &submission.files {
                if !self.entries.contains_key(&file.path) {
                    return Err(DatasetError::InvalidInput("missing_file_digest_entry"));
                }
            }
        }
        Ok(())
    }

    /// Compare every recorded digest with independently computed artifact
    /// digests (for example SHA-256 over each artifact's exact bytes).
    pub fn verify_recorded_digests(
        &self,
        actual: &BTreeMap<String, String>,
    ) -> Result<(), DatasetError> {
        self.validate()?;
        if actual.len() != self.entries.len() {
            return Err(DatasetError::InvalidInput("digest_entry_set_mismatch"));
        }
        for (path, expected) in &self.entries {
            match actual.get(path) {
                Some(actual_digest) if actual_digest == expected => {}
                _ => return Err(DatasetError::InvalidInput("digest_mismatch")),
            }
        }
        Ok(())
    }

    /// Require the supplied package paths to be exactly the recorded entries
    /// plus `digests.json` itself, with no missing, extra, or duplicate paths.
    pub fn verify_exact_file_set(
        &self,
        actual_paths: &BTreeSet<String>,
    ) -> Result<(), DatasetError> {
        self.validate()?;
        let mut expected: BTreeSet<String> = self.entries.keys().cloned().collect();
        expected.insert("digests.json".to_owned());
        if actual_paths != &expected {
            return Err(DatasetError::InvalidInput("package_file_set_mismatch"));
        }
        Ok(())
    }

    /// Map suitable for the shared digest manifest `entries` object consumed
    /// by the model-side pilot resolver.
    pub fn digest_files_map(&self) -> &BTreeMap<String, String> {
        &self.entries
    }

    /// Build a digest manifest from exact artifact bytes. Every supplied path
    /// is hashed; required artifact coverage is still enforced by `validate`.
    pub fn from_artifact_bytes(
        package_id: &str,
        package_version: &str,
        artifacts: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, DatasetError> {
        let entries: BTreeMap<String, String> = artifacts
            .iter()
            .map(|(path, bytes)| (path.clone(), sha256_hex(bytes)))
            .collect();
        let digest = Self {
            package_id: package_id.to_owned(),
            package_version: package_version.to_owned(),
            package_sha256: Self::compute_package_sha256(package_id, package_version, &entries),
            entries,
        };
        digest.validate()?;
        Ok(digest)
    }

    /// Deterministic JSON for `digests.json`. The `entries` object is the
    /// shared map consumed by the model-side `PilotPackageResolver`.
    pub fn to_json_string(&self) -> String {
        let entries = self
            .entries
            .iter()
            .map(|(path, digest)| format!("{}:{}", json_quote(path), json_quote(digest)))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"package_id\":{},\"package_version\":{},\"package_sha256\":{},\"entries\":{{{}}}}}",
            json_quote(&self.package_id),
            json_quote(&self.package_version),
            json_quote(&self.package_sha256),
            entries
        )
    }
}

impl PackageSubmission {
    /// Deterministic JSON object for one manifest submission.
    pub fn to_json_string(&self) -> String {
        let mut files: Vec<&PackageFileReference> = self.files.iter().collect();
        files.sort_by(|left, right| left.path.cmp(&right.path));
        let files = files
            .into_iter()
            .map(PackageFileReference::to_json_string)
            .collect::<Vec<_>>()
            .join(",");
        let author_key = match &self.author_key {
            Some(author_key) => format!(",\"author_key\":{}", json_quote(author_key)),
            None => String::new(),
        };
        format!(
            "{{\"submission_id\":{}{},\"cohort_id\":{},\"assignment_id\":{},\"files\":[{}]}}",
            json_quote(&self.submission_id),
            author_key,
            json_quote(&self.cohort_id),
            json_quote(&self.assignment_id),
            files
        )
    }
}

impl PackageManifest {
    /// Deterministic compact JSON accepted by the shared M1 pilot resolver.
    pub fn to_json_string(&self) -> String {
        let scope = &self.scope;
        let mut cohort_ids: Vec<&String> = scope.cohort_ids.iter().collect();
        cohort_ids.sort();
        let cohort_ids = cohort_ids
            .into_iter()
            .map(|cohort| json_quote(cohort))
            .collect::<Vec<_>>()
            .join(",");
        let mut submissions: Vec<&PackageSubmission> = self.submissions.iter().collect();
        submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
        let submissions = submissions
            .into_iter()
            .map(PackageSubmission::to_json_string)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"schema_version\":{},\"package_id\":{},\"package_version\":{},\"package_kind\":{},\"ontology_version\":{},\"scope\":{{\"scope_id\":{},\"assignment_id\":{},\"cohort_ids\":[{}],\"cross_cohort_authorized\":{}}},\"submissions\":[{}]}}",
            json_quote(&self.schema_version),
            json_quote(&self.package_id),
            json_quote(&self.package_version),
            json_quote(self.package_kind.as_str()),
            json_quote(&self.ontology_version),
            json_quote(&scope.scope_id),
            json_quote(&scope.assignment_id),
            cohort_ids,
            if scope.cross_cohort_authorized {
                "true"
            } else {
                "false"
            },
            submissions
        )
    }

    pub fn to_json_bytes(&self) -> Vec<u8> {
        self.to_json_string().into_bytes()
    }
}

impl DatasetSplitExchange {
    /// Canonical `exchange.json`: six fields per row, sorted by example_id.
    pub fn to_json_string(&self) -> String {
        let mut rows: Vec<_> = self.examples.iter().collect();
        rows.sort_by(|left, right| left.example_id.cmp(&right.example_id));
        let rows = rows
            .into_iter()
            .map(|row| {
                format!(
                    "{{\"example_id\":{},\"left_id\":{},\"right_id\":{},\"label\":{},\"split\":{},\"source_group_id\":{}}}",
                    json_quote(&row.example_id),
                    json_quote(&row.left_id),
                    json_quote(&row.right_id),
                    json_quote(row.label.as_str()),
                    json_quote(row.split.as_str()),
                    json_quote(&row.source_group_id)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("{{\"examples\":[{}]}}", rows)
    }
}

impl crate::ContentManifest {
    /// Canonical `content_manifest.json`: references sorted by
    /// `(example_id, side, file_id)` with no embedded raw content.
    pub fn to_json_string(&self) -> String {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_by(|left, right| {
            (&left.example_id, left.side, &left.file_id).cmp(&(
                &right.example_id,
                right.side,
                &right.file_id,
            ))
        });
        let entries = entries
            .into_iter()
            .map(|entry| {
                let side = match entry.side {
                    Side::Left => "left",
                    Side::Right => "right",
                };
                format!(
                    "{{\"example_id\":{},\"side\":{},\"file_id\":{},\"cohort_id\":{},\"content_sha256\":{},\"byte_length\":{}}}",
                    json_quote(&entry.example_id),
                    json_quote(side),
                    json_quote(&entry.file_id),
                    json_quote(&entry.cohort_id),
                    json_quote(&entry.content_sha256),
                    entry.byte_length
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("{{\"entries\":[{}]}}", entries)
    }
}

/// Restricted companion metadata record for one `example_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCompanionRecord {
    pub hard_negative_class: Option<HardNegativeClass>,
    pub synthetic: bool,
    pub adjudication_id: String,
    pub component_id: String,
    pub stratum: ExampleStratum,
    pub calibration_part: Option<CalibrationPart>,
    pub generation_provenance: Option<GenerationProvenance>,
}

/// One `annotations.json` record, keyed by `adjudication_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageAnnotationRecord {
    pub adjudication_id: String,
    pub left_id: String,
    pub right_id: String,
    pub group_id: Option<String>,
    pub label: Label,
    pub hard_negative_class: Option<HardNegativeClass>,
    pub adjudicator: String,
    pub adjudicated_on: String,
    pub definition_version: String,
    pub rationale: String,
    pub supporting_spans: Vec<SupportingSpan>,
}

/// Recorded resolution of conflicting labels for one canonical unordered pair
/// or group. Prior conflicting records stay in version history; this record
/// names the new resolving adjudication without rewriting them in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictResolutionRecord {
    pub conflict_key: String,
    pub prior_adjudication_ids: Vec<String>,
    pub resolved_adjudication_id: String,
    pub resolved_label: Label,
    pub resolving_adjudicator: String,
    pub resolved_on: String,
    pub definition_version: String,
    pub rationale: String,
}

impl ConflictResolutionRecord {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.conflict_key, "missing_conflict_key")?;
        if self.prior_adjudication_ids.len() < 2 {
            return Err(DatasetError::InvalidInput(
                "conflict_requires_prior_records",
            ));
        }
        let mut seen = BTreeSet::new();
        for id in &self.prior_adjudication_ids {
            require_present(id, "empty_prior_adjudication_id")?;
            if !seen.insert(id.as_str()) {
                return Err(DatasetError::InvalidInput(
                    "duplicate_prior_adjudication_id",
                ));
            }
        }
        require_present(
            &self.resolved_adjudication_id,
            "missing_resolved_adjudication_id",
        )?;
        require_present(&self.resolving_adjudicator, "missing_adjudicator")?;
        require_present(&self.resolved_on, "missing_adjudicated_on")?;
        require_present(&self.definition_version, "missing_definition_version")?;
        require_present(&self.rationale, "missing_rationale")?;
        Ok(())
    }
}

/// Validate companion metadata, annotations, gold spans, and calibration
/// partition against the package manifest and unchanged six-field exchange.
pub fn validate_annotations_and_companion(
    manifest: &PackageManifest,
    exchange: &DatasetSplitExchange,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
) -> Result<(), DatasetError> {
    manifest.validate()?;
    if exchange.examples.is_empty() {
        return Err(DatasetError::InvalidInput("empty_exchange"));
    }
    let mut files_by_submission: BTreeMap<&str, BTreeMap<&str, &PackageFileReference>> =
        BTreeMap::new();
    for submission in &manifest.submissions {
        let mut files = BTreeMap::new();
        for file in &submission.files {
            files.insert(file.file_id.as_str(), file);
        }
        files_by_submission.insert(submission.submission_id.as_str(), files);
    }
    let exchange_ids: BTreeSet<&str> = exchange
        .examples
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    if exchange_ids.len() != exchange.examples.len() {
        return Err(DatasetError::InvalidInput("duplicate_example_id"));
    }
    if companion.len() != exchange_ids.len()
        || !companion
            .keys()
            .all(|id| exchange_ids.contains(id.as_str()))
    {
        return Err(DatasetError::InvalidInput("companion_key_mismatch"));
    }
    let mut component_splits: BTreeMap<&str, crate::Split> = BTreeMap::new();
    for row in &exchange.examples {
        let record = companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        require_present(&record.adjudication_id, "missing_adjudication_id")?;
        require_present(&record.component_id, "missing_component_id")?;
        if let Some(existing) = component_splits.insert(record.component_id.as_str(), row.split)
            && existing != row.split
        {
            return Err(DatasetError::SplitLeakage);
        }
        if row.split == crate::Split::Calibration {
            if record.calibration_part.is_none() {
                return Err(DatasetError::InvalidInput("missing_calibration_part"));
            }
        } else if record.calibration_part.is_some() {
            return Err(DatasetError::InvalidInput("calibration_part_mismatch"));
        }
        if record.synthetic && row.split != crate::Split::Train {
            return Err(DatasetError::SplitLeakage);
        }
        if record.synthetic {
            record
                .generation_provenance
                .as_ref()
                .ok_or(DatasetError::InvalidInput("missing_generation_provenance"))?
                .validate()?;
        } else if record.generation_provenance.is_some() {
            return Err(DatasetError::InvalidInput(
                "generation_provenance_on_non_synthetic",
            ));
        }
        let annotation = annotations
            .get(&record.adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_annotation_record"))?;
        if annotation.adjudication_id != record.adjudication_id {
            return Err(DatasetError::InvalidInput("annotation_id_mismatch"));
        }
        let same_order = annotation.left_id == row.left_id && annotation.right_id == row.right_id;
        let swapped_order =
            annotation.left_id == row.right_id && annotation.right_id == row.left_id;
        if !same_order && !swapped_order {
            return Err(DatasetError::InvalidInput("annotation_pair_mismatch"));
        }
        if annotation.label != row.label {
            return Err(DatasetError::InvalidInput("annotation_label_mismatch"));
        }
        if annotation.hard_negative_class != record.hard_negative_class {
            return Err(DatasetError::InvalidInput(
                "annotation_hard_negative_mismatch",
            ));
        }
        require_present(&annotation.adjudicator, "missing_adjudicator")?;
        require_present(&annotation.adjudicated_on, "missing_adjudicated_on")?;
        require_present(&annotation.definition_version, "missing_definition_version")?;
        require_present(&annotation.rationale, "missing_rationale")?;
        if annotation.definition_version != manifest.ontology_version {
            return Err(DatasetError::InvalidInput("annotation_ontology_mismatch"));
        }
        if annotation.supporting_spans.is_empty() {
            return Err(DatasetError::InvalidInput("missing_supporting_spans"));
        }
        for span in &annotation.supporting_spans {
            validate_span(span)?;
            let submission_id = match span.side {
                Side::Left => row.left_id.as_str(),
                Side::Right => row.right_id.as_str(),
            };
            let submission_files = files_by_submission
                .get(submission_id)
                .ok_or(DatasetError::InvalidInput("unknown_annotation_submission"))?;
            let file = submission_files
                .get(span.file_id.as_str())
                .ok_or(DatasetError::InvalidInput("unknown_annotation_file"))?;
            if file.content_sha256 != span.content_sha256 {
                return Err(DatasetError::InvalidInput("gold_span_hash_mismatch"));
            }
            if span.end_byte > file.byte_length {
                return Err(DatasetError::InvalidInput("gold_span_out_of_bounds"));
            }
        }
    }
    Ok(())
}

/// Check that each recorded conflict resolution agrees with its resolving
/// annotation record. Prior conflicting records are expected to remain in the
/// package version history; they are not rewritten by this check.
pub fn validate_conflict_resolutions(
    resolutions: &[ConflictResolutionRecord],
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
) -> Result<(), DatasetError> {
    for resolution in resolutions {
        resolution.validate()?;
        if resolution
            .prior_adjudication_ids
            .contains(&resolution.resolved_adjudication_id)
        {
            return Err(DatasetError::InvalidInput("resolved_adjudication_is_prior"));
        }
        let annotation = annotations
            .get(&resolution.resolved_adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_resolved_annotation"))?;
        if annotation.label != resolution.resolved_label {
            return Err(DatasetError::InvalidInput("resolution_label_mismatch"));
        }
        if annotation.adjudicator != resolution.resolving_adjudicator
            || annotation.adjudicated_on != resolution.resolved_on
            || annotation.definition_version != resolution.definition_version
            || annotation.rationale != resolution.rationale
        {
            return Err(DatasetError::InvalidInput("resolution_provenance_mismatch"));
        }
    }
    Ok(())
}

/// Canonical `annotations.json`: versioned adjudication map plus sorted
/// conflict-resolution history.
pub fn annotations_to_json_string(
    ontology_version: &str,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    resolutions: &[ConflictResolutionRecord],
) -> String {
    let mut annotation_parts = Vec::new();
    for (id, record) in annotations {
        let spans = {
            let mut spans: Vec<&SupportingSpan> = record.supporting_spans.iter().collect();
            spans.sort_by(|left, right| {
                let side = |side: Side| match side {
                    Side::Left => "left",
                    Side::Right => "right",
                };
                (
                    side(left.side),
                    left.file_id.as_str(),
                    left.start_byte,
                    left.end_byte,
                )
                    .cmp(&(
                        side(right.side),
                        right.file_id.as_str(),
                        right.start_byte,
                        right.end_byte,
                    ))
            });
            spans
                .into_iter()
                .map(|span| {
                    let side = match span.side {
                        Side::Left => "left",
                        Side::Right => "right",
                    };
                    format!(
                        "{{\"side\":{},\"file_id\":{},\"content_sha256\":{},\"start_byte\":{},\"end_byte\":{}}}",
                        json_quote(side),
                        json_quote(&span.file_id),
                        json_quote(&span.content_sha256),
                        span.start_byte,
                        span.end_byte
                    )
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        let hard_negative = match record.hard_negative_class {
            Some(class) => json_quote(class.as_str()),
            None => "null".to_owned(),
        };
        let group_id = match &record.group_id {
            Some(group_id) => json_quote(group_id),
            None => "null".to_owned(),
        };
        annotation_parts.push(format!(
            "{}:{{\"adjudication_id\":{},\"left_id\":{},\"right_id\":{},\"group_id\":{},\"label\":{},\"hard_negative_class\":{},\"adjudicator\":{},\"adjudicated_on\":{},\"definition_version\":{},\"rationale\":{},\"supporting_spans\":[{}]}}",
            json_quote(id),
            json_quote(&record.adjudication_id),
            json_quote(&record.left_id),
            json_quote(&record.right_id),
            group_id,
            json_quote(record.label.as_str()),
            hard_negative,
            json_quote(&record.adjudicator),
            json_quote(&record.adjudicated_on),
            json_quote(&record.definition_version),
            json_quote(&record.rationale),
            spans
        ));
    }
    let mut resolutions: Vec<&ConflictResolutionRecord> = resolutions.iter().collect();
    resolutions.sort_by(|left, right| left.conflict_key.cmp(&right.conflict_key));
    let resolutions = resolutions
        .into_iter()
        .map(|resolution| {
            let mut prior = resolution.prior_adjudication_ids.clone();
            prior.sort();
            let prior = prior
                .iter()
                .map(|id| json_quote(id))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "{{\"conflict_key\":{},\"prior_adjudication_ids\":[{}],\"resolved_adjudication_id\":{},\"resolved_label\":{},\"resolving_adjudicator\":{},\"resolved_on\":{},\"definition_version\":{},\"rationale\":{}}}",
                json_quote(&resolution.conflict_key),
                prior,
                json_quote(&resolution.resolved_adjudication_id),
                json_quote(resolution.resolved_label.as_str()),
                json_quote(&resolution.resolving_adjudicator),
                json_quote(&resolution.resolved_on),
                json_quote(&resolution.definition_version),
                json_quote(&resolution.rationale)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"schema_version\":\"1\",\"ontology_version\":{},\"annotations\":{{{}}},\"conflict_resolutions\":[{}]}}",
        json_quote(ontology_version),
        annotation_parts.join(","),
        resolutions
    )
}

fn optional_string_json(value: &Option<String>) -> String {
    value
        .as_deref()
        .map(json_quote)
        .unwrap_or_else(|| "null".to_owned())
}

/// Canonical `companion_metadata.json`: top-level map keyed by example_id.
pub fn companion_metadata_to_json_string(
    companion: &BTreeMap<String, PackageCompanionRecord>,
) -> String {
    let entries = companion
        .iter()
        .map(|(example_id, record)| {
            let hard_negative = match record.hard_negative_class {
                Some(class) => json_quote(class.as_str()),
                None => "null".to_owned(),
            };
            let calibration = match record.calibration_part {
                Some(CalibrationPart::Fit) => "\"fit\"",
                Some(CalibrationPart::Check) => "\"check\"",
                None => "null",
            };
            let stratum = &record.stratum;
            let stratum = format!(
                "{{\"modality\":{},\"language\":{},\"length_regime\":{},\"cohort_size_regime\":{},\"group_size_regime\":{},\"assignment_family\":{}}}",
                optional_string_json(&stratum.modality),
                optional_string_json(&stratum.language),
                optional_string_json(&stratum.length_regime),
                optional_string_json(&stratum.cohort_size_regime),
                optional_string_json(&stratum.group_size_regime),
                optional_string_json(&stratum.assignment_family)
            );
            let provenance = match &record.generation_provenance {
                Some(provenance) => format!(
                    "{{\"generator_name\":{},\"generator_source\":{},\"generator_source_sha256\":{},\"command\":{},\"deterministic\":{},\"seed\":{},\"generated_on\":{},\"method\":{}}}",
                    json_quote(&provenance.generator_name),
                    json_quote(&provenance.generator_source),
                    json_quote(&provenance.generator_source_sha256),
                    json_quote(&provenance.command),
                    if provenance.deterministic { "true" } else { "false" },
                    optional_string_json(&provenance.seed),
                    json_quote(&provenance.generated_on),
                    json_quote(&provenance.method)
                ),
                None => "null".to_owned(),
            };
            format!(
                "{}:{{\"hard_negative_class\":{},\"synthetic\":{},\"adjudication_id\":{},\"component_id\":{},\"stratum\":{},\"calibration_part\":{},\"generation_provenance\":{}}}",
                json_quote(example_id),
                hard_negative,
                if record.synthetic { "true" } else { "false" },
                json_quote(&record.adjudication_id),
                json_quote(&record.component_id),
                stratum,
                calibration,
                provenance
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{}}}", entries)
}

pub(crate) const RESERVED_ROOT_ARTIFACTS: [&str; 7] = [
    "manifest.json",
    "annotations.json",
    "companion_metadata.json",
    "content_manifest.json",
    "exchange.json",
    "split_proof.json",
    "digests.json",
];

/// Validate content references against the manifest and exchange rows.
pub fn validate_content_manifest(
    manifest: &PackageManifest,
    exchange: &DatasetSplitExchange,
    content_manifest: &ContentManifest,
) -> Result<(), DatasetError> {
    manifest.validate()?;
    let rows: BTreeMap<&str, &crate::SplitExample> = exchange
        .examples
        .iter()
        .map(|row| (row.example_id.as_str(), row))
        .collect();
    if rows.len() != exchange.examples.len() {
        return Err(DatasetError::InvalidInput("duplicate_example_id"));
    }
    let submissions: BTreeMap<&str, &PackageSubmission> = manifest
        .submissions
        .iter()
        .map(|submission| (submission.submission_id.as_str(), submission))
        .collect();
    let mut seen: BTreeSet<(&str, Side, &str)> = BTreeSet::new();
    let mut covered: BTreeSet<(&str, Side)> = BTreeSet::new();
    let mut referenced_files: BTreeSet<&str> = BTreeSet::new();
    for entry in &content_manifest.entries {
        let row = rows
            .get(entry.example_id.as_str())
            .ok_or(DatasetError::InvalidInput("orphan_content_reference"))?;
        let submission_id = match entry.side {
            Side::Left => row.left_id.as_str(),
            Side::Right => row.right_id.as_str(),
        };
        let submission = submissions
            .get(submission_id)
            .ok_or(DatasetError::InvalidInput("unknown_content_submission"))?;
        let file = submission
            .files
            .iter()
            .find(|file| file.file_id == entry.file_id)
            .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
        if entry.cohort_id != submission.cohort_id {
            return Err(DatasetError::InvalidInput("content_cohort_mismatch"));
        }
        if entry.content_sha256 != file.content_sha256 || entry.byte_length != file.byte_length {
            return Err(DatasetError::InvalidInput("content_descriptor_mismatch"));
        }
        if !seen.insert((
            entry.example_id.as_str(),
            entry.side,
            entry.file_id.as_str(),
        )) {
            return Err(DatasetError::InvalidInput("duplicate_content_reference"));
        }
        covered.insert((entry.example_id.as_str(), entry.side));
        referenced_files.insert(file.file_id.as_str());
    }
    for row in &exchange.examples {
        for side in [Side::Left, Side::Right] {
            if !covered.contains(&(row.example_id.as_str(), side)) {
                return Err(DatasetError::InvalidInput("missing_side_content_reference"));
            }
        }
    }
    for submission in &manifest.submissions {
        for file in &submission.files {
            if !referenced_files.contains(file.file_id.as_str()) {
                return Err(DatasetError::InvalidInput("unreferenced_package_file"));
            }
        }
    }
    Ok(())
}

/// Build the exact in-memory file map for a full dataset package.
///
/// The canonical artifact digests and package digest manifest are recomputed
/// from the emitted bytes; on-disk writing and independent reading remain
/// separate adapters.
#[allow(clippy::too_many_arguments)]
pub fn build_full_package_files(
    manifest: &PackageManifest,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    content_manifest: &ContentManifest,
    exchange: &DatasetSplitExchange,
    split_proof: &SplitProof,
    conflict_resolutions: &[ConflictResolutionRecord],
    original_files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Vec<u8>>, DatasetError> {
    if manifest.package_kind != crate::PackageKind::Full {
        return Err(DatasetError::InvalidInput(
            "package_writer_requires_full_package",
        ));
    }
    if split_proof.package_kind != crate::PackageKind::Full {
        return Err(DatasetError::InvalidInput(
            "split_proof_package_kind_mismatch",
        ));
    }
    manifest.validate_contents(original_files)?;
    validate_content_manifest(manifest, exchange, content_manifest)?;
    if original_files
        .keys()
        .any(|path| RESERVED_ROOT_ARTIFACTS.contains(&path.as_str()))
    {
        return Err(DatasetError::InvalidInput("reserved_package_artifact_path"));
    }
    validate_annotations_and_companion(manifest, exchange, companion, annotations)?;
    validate_conflict_resolutions(conflict_resolutions, annotations)?;
    split_proof.validate()?;
    if split_proof.ontology_version != manifest.ontology_version {
        return Err(DatasetError::InvalidInput(
            "split_proof_ontology_version_mismatch",
        ));
    }
    if split_proof.immutable_version != format!("split-proof/{}", manifest.package_version) {
        return Err(DatasetError::InvalidInput("immutable_version_mismatch"));
    }

    let annotations = annotations_to_json_string(
        &manifest.ontology_version,
        annotations,
        conflict_resolutions,
    );
    let companion = companion_metadata_to_json_string(companion);
    let content_manifest = content_manifest.to_json_string();
    let exchange = exchange.to_json_string();
    let mut proof = split_proof.clone();
    proof.exchange_sha256 = sha256_hex(exchange.as_bytes());
    proof.metadata_sha256 = sha256_hex(companion.as_bytes());
    proof.adjudication_sha256 = sha256_hex(annotations.as_bytes());
    proof.content_manifest_sha256 = sha256_hex(content_manifest.as_bytes());
    proof.validate()?;

    let mut files = original_files.clone();
    files.insert("manifest.json".to_owned(), manifest.to_json_bytes());
    files.insert("annotations.json".to_owned(), annotations.into_bytes());
    files.insert("companion_metadata.json".to_owned(), companion.into_bytes());
    files.insert(
        "content_manifest.json".to_owned(),
        content_manifest.into_bytes(),
    );
    files.insert("exchange.json".to_owned(), exchange.into_bytes());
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
    Ok(files)
}

/// Write a validated in-memory package file map to a fresh directory.
///
/// The destination must not exist. Paths are confined to the new root and
/// partial output is removed on a write failure.
pub fn write_package_files(
    root: &Path,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), DatasetError> {
    if fs::symlink_metadata(root).is_ok() {
        return Err(DatasetError::InvalidInput("package_root_exists"));
    }
    if files.is_empty() {
        return Err(DatasetError::InvalidInput("empty_package_files"));
    }
    if files.keys().any(|path| !is_safe_package_path(path)) {
        return Err(DatasetError::InvalidInput("unsafe_package_path"));
    }
    if fs::create_dir_all(root).is_err() {
        return Err(DatasetError::InvalidInput("package_write_failed"));
    }
    for (path, bytes) in files {
        let full = root.join(path);
        let Some(parent) = full.parent() else {
            let _ = fs::remove_dir_all(root);
            return Err(DatasetError::InvalidInput("package_write_failed"));
        };
        if fs::create_dir_all(parent).is_err() || fs::write(&full, bytes).is_err() {
            let _ = fs::remove_dir_all(root);
            return Err(DatasetError::InvalidInput("package_write_failed"));
        }
    }
    Ok(())
}

/// Read all regular files below a package root without following symlinks.
///
/// Paths are returned as canonical `/`-separated package-relative names.
/// All seven root artifacts must be present; semantic JSON validation remains
/// a separate independent reader step.
pub fn read_package_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, DatasetError> {
    let root_meta = fs::symlink_metadata(root)
        .map_err(|_| DatasetError::InvalidInput("missing_package_root"))?;
    if root_meta.file_type().is_symlink() {
        return Err(DatasetError::InvalidInput("package_root_symlink"));
    }
    if !root_meta.is_dir() {
        return Err(DatasetError::InvalidInput("missing_package_root"));
    }
    let mut files = BTreeMap::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let entries = fs::read_dir(&directory)
            .map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
        for entry in entries {
            let entry = entry.map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
            if metadata.file_type().is_symlink() {
                return Err(DatasetError::InvalidInput("symlink_escape"));
            }
            if metadata.is_dir() {
                directories.push(path);
                continue;
            }
            if !metadata.is_file() {
                return Err(DatasetError::InvalidInput("unsupported_package_entry"));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| DatasetError::InvalidInput("unsafe_package_path"))?;
            let mut parts = Vec::new();
            for component in relative.components() {
                let std::path::Component::Normal(part) = component else {
                    return Err(DatasetError::InvalidInput("unsafe_package_path"));
                };
                let part = part
                    .to_str()
                    .ok_or(DatasetError::InvalidInput("unsafe_package_path"))?;
                parts.push(part);
            }
            let relative = parts.join("/");
            if !is_safe_package_path(&relative) {
                return Err(DatasetError::InvalidInput("unsafe_package_path"));
            }
            let bytes =
                fs::read(&path).map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
            files.insert(relative, bytes);
        }
    }
    for required in RESERVED_ROOT_ARTIFACTS {
        if !files.contains_key(required) {
            return Err(DatasetError::InvalidInput("missing_package_artifact"));
        }
    }
    Ok(files)
}

fn malformed_digest() -> DatasetError {
    DatasetError::InvalidInput("malformed_digest_manifest")
}

/// Independently decode `digests.json` from raw package files, require
/// canonical JSON bytes, then verify the exact file set and every file hash.
pub fn verify_package_digests(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<PackageDigestManifest, DatasetError> {
    let raw = files
        .get("digests.json")
        .ok_or(DatasetError::InvalidInput("missing_package_artifact"))?;
    let value = parse_json_bytes(raw)?;
    let object = value.as_object().ok_or_else(malformed_digest)?;
    let string_field = |name: &str| {
        object
            .get(name)
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .ok_or_else(malformed_digest)
    };
    let package_id = string_field("package_id")?;
    let package_version = string_field("package_version")?;
    let package_sha256 = string_field("package_sha256")?;
    let entries_object = object
        .get("entries")
        .and_then(JsonValue::as_object)
        .ok_or_else(malformed_digest)?;
    let mut entries = BTreeMap::new();
    for (path, value) in entries_object {
        let digest = value.as_str().ok_or_else(malformed_digest)?;
        entries.insert(path.clone(), digest.to_owned());
    }
    let digest = PackageDigestManifest {
        package_id,
        package_version,
        package_sha256,
        entries,
    };
    digest.validate()?;
    if digest.to_json_string().as_bytes() != raw.as_slice() {
        return Err(DatasetError::InvalidInput(
            "non_canonical_package_digest_json",
        ));
    }
    let paths: BTreeSet<String> = files.keys().cloned().collect();
    digest.verify_exact_file_set(&paths)?;
    let actual: BTreeMap<String, String> = files
        .iter()
        .filter(|(path, _)| path.as_str() != "digests.json")
        .map(|(path, bytes)| (path.clone(), sha256_hex(bytes)))
        .collect();
    digest.verify_recorded_digests(&actual)?;
    Ok(digest)
}
