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
use crate::splitter::{
    LeakageGraphExample, allocate_grouped_split, build_leakage_graph, validate_held_out_input,
    visible_subset_calibration_partition,
};
use crate::validation::{
    component_id_for_members, is_present, is_sha256_hex, require_present, validate_scope,
    validate_span,
};
use crate::{
    CalibrationPart, ContentManifest, DatasetError, DatasetScope, DatasetSplitExchange,
    ExampleStratum, HardNegativeClass, Label, LeakageUnit, PackageKind, Side, Split, SplitPolicy,
    SplitProof, SupportingSpan,
};

/// Root-owned hard per-run limits (REQ-062).
pub const MAX_SUBMISSIONS: usize = 500;
pub const MAX_DECODED_BYTES_PER_FILE: u64 = 1_048_576;
pub const MAX_TOTAL_DECODED_BYTES: u64 = 33_554_432;
/// Full package manifest schema version (`package_kind: "full"`).
pub const PACKAGE_SCHEMA_VERSION: &str = "3";
/// Derived development-subset manifest schema version (`package_kind: "development_subset"`).
pub const DEVELOPMENT_SUBSET_SCHEMA_VERSION: &str = "2";

fn schema_version_for_kind(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Full => PACKAGE_SCHEMA_VERSION,
        PackageKind::DevelopmentSubset => DEVELOPMENT_SUBSET_SCHEMA_VERSION,
    }
}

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
    pub package_kind: PackageKind,
    pub ontology_version: String,
    pub scope: DatasetScope,
    pub submissions: Vec<PackageSubmission>,
}

impl PackageManifest {
    /// Validate schema fields, scope coverage, unique ids, canonical paths,
    /// UTF-8 declarations, lowercase digests, and hard limits.
    pub fn validate(&self) -> Result<PackageSummary, DatasetError> {
        require_present(&self.package_id, "missing_package_id")?;
        require_present(&self.package_version, "missing_package_version")?;
        require_present(&self.schema_version, "missing_schema_version")?;
        if self.schema_version != schema_version_for_kind(self.package_kind) {
            return Err(DatasetError::InvalidInput("invalid_package_schema_version"));
        }
        require_present(&self.ontology_version, "missing_ontology_version")?;
        validate_scope(&self.scope)?;
        let mut previous_cohort: Option<&str> = None;
        for cohort_id in &self.scope.cohort_ids {
            if let Some(previous) = previous_cohort {
                if cohort_id.as_str() == previous {
                    return Err(DatasetError::InvalidInput("duplicate_scope_cohort_id"));
                }
                if cohort_id.as_str() < previous {
                    return Err(DatasetError::InvalidInput("scope_cohort_ids_not_sorted"));
                }
            }
            previous_cohort = Some(cohort_id.as_str());
        }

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
                file.validate_bytes(bytes)?;
            }
        }
        Ok(summary)
    }
}

/// Lookup of manifest submission ids to their non-blank author keys.
///
/// Shared by package replay and splitter producers so automatic
/// `Author(author_key)` units are derived identically without persisting
/// derived units on wire.
pub(crate) fn manifest_author_key_lookup<'a>(
    manifest: &'a PackageManifest,
) -> BTreeMap<&'a str, &'a str> {
    manifest
        .submissions
        .iter()
        .filter_map(|submission| {
            let author_key = submission.author_key.as_deref()?;
            if !is_present(author_key) {
                return None;
            }
            Some((submission.submission_id.as_str(), author_key))
        })
        .collect()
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
            "{{\"schema_version\":{},\"package_id\":{},\"package_version\":{},\"package_kind\":{},\"ontology_version\":{},\"scope\":{{\"assignment_id\":{},\"cohort_ids\":[{}]}},\"submissions\":[{}]}}",
            json_quote(&self.schema_version),
            json_quote(&self.package_id),
            json_quote(&self.package_version),
            json_quote(self.package_kind.as_str()),
            json_quote(&self.ontology_version),
            json_quote(&scope.assignment_id),
            cohort_ids,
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
    pub leakage_units: Vec<LeakageUnit>,
    pub stratum: ExampleStratum,
    pub calibration_part: Option<CalibrationPart>,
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
        if self
            .prior_adjudication_ids
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        {
            return Err(DatasetError::InvalidInput(
                "prior_adjudication_ids_not_sorted",
            ));
        }
        require_present(
            &self.resolved_adjudication_id,
            "missing_resolved_adjudication_id",
        )?;
        require_present(&self.definition_version, "missing_definition_version")?;
        require_present(&self.rationale, "missing_rationale")?;
        Ok(())
    }
}

fn conflict_pair_key(left_id: &str, right_id: &str) -> String {
    if left_id <= right_id {
        format!("pair:{left_id}|{right_id}")
    } else {
        format!("pair:{right_id}|{left_id}")
    }
}

fn conflict_group_key(group_id: &str) -> String {
    format!("group:{group_id}")
}

fn canonical_annotation_pair(annotation: &PackageAnnotationRecord) -> (String, String) {
    if annotation.left_id <= annotation.right_id {
        (annotation.left_id.clone(), annotation.right_id.clone())
    } else {
        (annotation.right_id.clone(), annotation.left_id.clone())
    }
}

fn canonical_annotation_pair_for_row(row: &crate::SplitExample) -> (String, String) {
    if row.left_id <= row.right_id {
        (row.left_id.clone(), row.right_id.clone())
    } else {
        (row.right_id.clone(), row.left_id.clone())
    }
}

fn validate_annotation_record(
    annotation: &PackageAnnotationRecord,
    ontology_version: &str,
) -> Result<(), DatasetError> {
    require_present(&annotation.adjudication_id, "missing_adjudication_id")?;
    require_present(&annotation.left_id, "missing_left_id")?;
    require_present(&annotation.right_id, "missing_right_id")?;
    if annotation.left_id == annotation.right_id {
        return Err(DatasetError::InvalidInput("self_pair"));
    }
    if annotation.hard_negative_class.is_some()
        && matches!(annotation.label, Label::CopyingPositive | Label::Uncertain)
    {
        return Err(DatasetError::InvalidInput(
            "hard_negative_on_positive_or_uncertain",
        ));
    }
    if let Some(group_id) = &annotation.group_id {
        require_present(group_id, "empty_group_id")?;
    }
    require_present(&annotation.definition_version, "missing_definition_version")?;
    if annotation.definition_version != ontology_version {
        return Err(DatasetError::InvalidInput("annotation_ontology_mismatch"));
    }
    require_present(&annotation.rationale, "missing_rationale")?;
    if annotation.supporting_spans.is_empty() {
        return Err(DatasetError::InvalidInput("missing_supporting_spans"));
    }
    for span in &annotation.supporting_spans {
        validate_span(span)?;
    }
    if annotation.supporting_spans.windows(2).any(|pair| {
        (
            pair[0].side,
            pair[0].file_id.as_str(),
            pair[0].start_byte,
            pair[0].end_byte,
        ) >= (
            pair[1].side,
            pair[1].file_id.as_str(),
            pair[1].start_byte,
            pair[1].end_byte,
        )
    }) {
        return Err(DatasetError::InvalidInput("supporting_spans_not_sorted"));
    }
    Ok(())
}

/// Validate companion metadata, annotations, gold spans, and calibration
/// partition against the package manifest and unchanged six-field exchange.
pub fn validate_annotations_and_companion(
    manifest: &PackageManifest,
    exchange: &DatasetSplitExchange,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
) -> Result<(), DatasetError> {
    validate_annotations_and_companion_with_resolutions(
        manifest,
        exchange,
        companion,
        annotations,
        &[],
    )
}

/// Same as `validate_annotations_and_companion`; conflict resolution records
/// only cover superseded historical annotation records, so live rows and live
/// referenced annotations must still carry a single resolved label per pair or
/// group. `resolutions` is accepted for API compatibility and validated by
/// `validate_conflict_resolutions`.
pub fn validate_annotations_and_companion_with_resolutions(
    manifest: &PackageManifest,
    exchange: &DatasetSplitExchange,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    resolutions: &[ConflictResolutionRecord],
) -> Result<(), DatasetError> {
    let _ = resolutions;
    manifest.validate()?;
    if exchange.examples.is_empty() {
        return Err(DatasetError::InvalidInput("empty_exchange"));
    }
    if exchange
        .examples
        .windows(2)
        .any(|pair| pair[0].example_id >= pair[1].example_id)
    {
        return Err(DatasetError::InvalidInput("exchange_not_sorted"));
    }
    let mut submissions_by_id: BTreeMap<&str, &PackageSubmission> = BTreeMap::new();
    for submission in &manifest.submissions {
        submissions_by_id.insert(submission.submission_id.as_str(), submission);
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
    let mut component_members: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut calibration_component_parts: BTreeMap<&str, CalibrationPart> = BTreeMap::new();
    let mut pair_label_conflicts: BTreeMap<(String, String), Label> = BTreeMap::new();
    let mut group_label_conflicts: BTreeMap<&str, Label> = BTreeMap::new();
    for row in &exchange.examples {
        let record = companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        if let Some(existing) =
            pair_label_conflicts.insert(canonical_annotation_pair_for_row(row), row.label)
            && existing != row.label
        {
            return Err(DatasetError::InvalidInput("conflicting_pair_labels"));
        }
        require_present(&row.example_id, "missing_example_id")?;
        require_present(&row.left_id, "missing_left_id")?;
        require_present(&row.right_id, "missing_right_id")?;
        require_present(&row.source_group_id, "missing_source_group_id")?;
        if row.left_id == row.right_id {
            return Err(DatasetError::InvalidInput("self_pair"));
        }
        if !submissions_by_id.contains_key(row.left_id.as_str())
            || !submissions_by_id.contains_key(row.right_id.as_str())
        {
            return Err(DatasetError::InvalidInput("unknown_exchange_submission"));
        }
        if manifest.package_kind == crate::PackageKind::DevelopmentSubset
            && row.split == crate::Split::Test
        {
            return Err(DatasetError::InvalidInput(
                "test_rows_in_development_subset",
            ));
        }
        require_present(&record.adjudication_id, "missing_adjudication_id")?;
        require_present(&record.component_id, "missing_component_id")?;
        if !crate::bundle::is_component_id(&record.component_id) {
            return Err(DatasetError::InvalidInput("invalid_component_id"));
        }
        crate::bundle::validate_supplemental_leakage_units(&record.leakage_units)?;
        component_members
            .entry(record.component_id.as_str())
            .or_default()
            .insert(row.example_id.as_str());
        if let Some(existing) = component_splits.insert(record.component_id.as_str(), row.split)
            && existing != row.split
        {
            return Err(DatasetError::SplitLeakage);
        }
        if row.split == crate::Split::Calibration {
            let Some(part) = record.calibration_part else {
                return Err(DatasetError::InvalidInput("missing_calibration_part"));
            };
            match calibration_component_parts.get(record.component_id.as_str()) {
                Some(existing) if *existing != part => return Err(DatasetError::SplitLeakage),
                Some(_) => {}
                None => {
                    calibration_component_parts.insert(record.component_id.as_str(), part);
                }
            }
        } else if record.calibration_part.is_some() {
            return Err(DatasetError::InvalidInput("calibration_part_mismatch"));
        }
        if record.synthetic && row.split != crate::Split::Train {
            return Err(DatasetError::SplitLeakage);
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
        if let Some(group_id) = annotation.group_id.as_deref()
            && is_present(group_id)
            && let Some(existing) = group_label_conflicts.insert(group_id, annotation.label)
            && existing != annotation.label
        {
            return Err(DatasetError::InvalidInput("conflicting_group_labels"));
        }
        if annotation.hard_negative_class != record.hard_negative_class {
            return Err(DatasetError::InvalidInput(
                "annotation_hard_negative_mismatch",
            ));
        }
    }
    for (component_id, members) in &component_members {
        if component_id_for_members(members) != *component_id {
            return Err(DatasetError::InvalidInput("component_id_mismatch"));
        }
    }
    for (key, annotation) in annotations {
        if key != &annotation.adjudication_id {
            return Err(DatasetError::InvalidInput("annotation_id_mismatch"));
        }
        validate_annotation_record(annotation, &manifest.ontology_version)?;
        for span in &annotation.supporting_spans {
            let submission_id = match span.side {
                Side::Left => annotation.left_id.as_str(),
                Side::Right => annotation.right_id.as_str(),
            };
            let submission = submissions_by_id
                .get(submission_id)
                .ok_or(DatasetError::InvalidInput("unknown_annotation_submission"))?;
            let file = submission
                .files
                .iter()
                .find(|file| file.file_id == span.file_id)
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
    if resolutions
        .windows(2)
        .any(|pair| pair[0].conflict_key >= pair[1].conflict_key)
    {
        return Err(DatasetError::InvalidInput(
            "conflict_resolutions_not_sorted",
        ));
    }
    let mut labels_by_pair: BTreeMap<(String, String), BTreeSet<Label>> = BTreeMap::new();
    let mut labels_by_group: BTreeMap<&str, BTreeSet<Label>> = BTreeMap::new();
    for annotation in annotations.values() {
        labels_by_pair
            .entry(canonical_annotation_pair(annotation))
            .or_default()
            .insert(annotation.label);
        if let Some(group_id) = annotation.group_id.as_deref() {
            require_present(group_id, "empty_group_id")?;
            labels_by_group
                .entry(group_id)
                .or_default()
                .insert(annotation.label);
        }
    }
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
        let expected_pair_key = conflict_pair_key(&annotation.left_id, &annotation.right_id);
        let expected_group_key = annotation.group_id.as_deref().map(conflict_group_key);
        let is_pair_key = resolution.conflict_key == expected_pair_key;
        let is_group_key = expected_group_key
            .as_deref()
            .is_some_and(|group_key| resolution.conflict_key == group_key);
        if !is_pair_key && !is_group_key {
            return Err(DatasetError::InvalidInput(
                "resolution_conflict_key_mismatch",
            ));
        }
        let mut prior_labels = BTreeSet::new();
        for prior_id in &resolution.prior_adjudication_ids {
            let prior = annotations
                .get(prior_id)
                .ok_or(DatasetError::InvalidInput("unknown_prior_adjudication"))?;
            if prior.definition_version != annotation.definition_version {
                return Err(DatasetError::InvalidInput(
                    "prior_definition_version_mismatch",
                ));
            }
            if is_pair_key {
                if canonical_annotation_pair(prior) != canonical_annotation_pair(annotation) {
                    return Err(DatasetError::InvalidInput("prior_pair_mismatch"));
                }
            } else if prior.group_id != annotation.group_id {
                return Err(DatasetError::InvalidInput("prior_group_mismatch"));
            }
            prior_labels.insert(prior.label);
        }
        if prior_labels.len() < 2 {
            return Err(DatasetError::InvalidInput("resolution_without_conflict"));
        }
        let conflicting_before_resolution = if is_pair_key {
            labels_by_pair
                .get(&canonical_annotation_pair(annotation))
                .is_some_and(|labels| labels.len() > 1)
        } else {
            annotation
                .group_id
                .as_deref()
                .and_then(|group_id| labels_by_group.get(group_id))
                .is_some_and(|labels| labels.len() > 1)
        };
        if !conflicting_before_resolution || prior_labels.is_empty() {
            return Err(DatasetError::InvalidInput("resolution_without_conflict"));
        }
        if annotation.label != resolution.resolved_label {
            return Err(DatasetError::InvalidInput("resolution_label_mismatch"));
        }
        if annotation.definition_version != resolution.definition_version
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
            "{}:{{\"adjudication_id\":{},\"left_id\":{},\"right_id\":{},\"group_id\":{},\"label\":{},\"hard_negative_class\":{},\"definition_version\":{},\"rationale\":{},\"supporting_spans\":[{}]}}",
            json_quote(id),
            json_quote(&record.adjudication_id),
            json_quote(&record.left_id),
            json_quote(&record.right_id),
            group_id,
            json_quote(record.label.as_str()),
            hard_negative,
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
                "{{\"conflict_key\":{},\"prior_adjudication_ids\":[{}],\"resolved_adjudication_id\":{},\"resolved_label\":{},\"definition_version\":{},\"rationale\":{}}}",
                json_quote(&resolution.conflict_key),
                prior,
                json_quote(&resolution.resolved_adjudication_id),
                json_quote(resolution.resolved_label.as_str()),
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

fn leakage_unit_kind_name(kind: crate::LeakageUnitKind) -> &'static str {
    match kind {
        crate::LeakageUnitKind::Author => "Author",
        crate::LeakageUnitKind::CopyingCluster => "CopyingCluster",
        crate::LeakageUnitKind::NearDuplicateCluster => "NearDuplicateCluster",
        crate::LeakageUnitKind::SharedSourceTemplate => "SharedSourceTemplate",
    }
}

fn leakage_units_json(units: &[LeakageUnit]) -> String {
    let mut sorted: Vec<&LeakageUnit> = units.iter().collect();
    sorted.sort();
    sorted
        .into_iter()
        .map(|unit| {
            format!(
                "{{\"kind\":{},\"id\":{}}}",
                json_quote(leakage_unit_kind_name(unit.kind)),
                json_quote(&unit.id)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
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
            format!(
                "{}:{{\"hard_negative_class\":{},\"synthetic\":{},\"adjudication_id\":{},\"component_id\":{},\"leakage_units\":[{}],\"stratum\":{},\"calibration_part\":{}}}",
                json_quote(example_id),
                hard_negative,
                if record.synthetic { "true" } else { "false" },
                json_quote(&record.adjudication_id),
                json_quote(&record.component_id),
                leakage_units_json(&record.leakage_units),
                stratum,
                calibration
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
///
/// Coverage is complete per side: every file declared for each side's
/// referenced submission has exactly one entry for that example and side.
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
    let mut covered: BTreeSet<(&str, Side, &str)> = BTreeSet::new();
    let mut side_present: BTreeSet<(&str, Side)> = BTreeSet::new();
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
        side_present.insert((entry.example_id.as_str(), entry.side));
        covered.insert((
            entry.example_id.as_str(),
            entry.side,
            entry.file_id.as_str(),
        ));
        referenced_files.insert(file.file_id.as_str());
    }
    for row in &exchange.examples {
        for side in [Side::Left, Side::Right] {
            let submission_id = match side {
                Side::Left => row.left_id.as_str(),
                Side::Right => row.right_id.as_str(),
            };
            let submission = submissions
                .get(submission_id)
                .ok_or(DatasetError::InvalidInput("unknown_content_submission"))?;
            if !side_present.contains(&(row.example_id.as_str(), side)) {
                return Err(DatasetError::InvalidInput("missing_side_content_reference"));
            }
            for file in &submission.files {
                if !covered.contains(&(
                    row.example_id.as_str(),
                    side,
                    file.file_id.as_str(),
                )) {
                    return Err(DatasetError::InvalidInput(
                        "missing_file_content_reference",
                    ));
                }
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

fn example_documents(
    manifest: &PackageManifest,
    exchange: &DatasetSplitExchange,
    content_manifest: &ContentManifest,
    original_files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Vec<Vec<u8>>>, DatasetError> {
    let paths_by_file_id: BTreeMap<&str, &str> = manifest
        .submissions
        .iter()
        .flat_map(|submission| {
            submission
                .files
                .iter()
                .map(|file| (file.file_id.as_str(), file.path.as_str()))
        })
        .collect();
    let row_ids: BTreeSet<&str> = exchange
        .examples
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    let mut entries_by_example: BTreeMap<&str, Vec<&crate::ContentManifestEntry>> =
        BTreeMap::new();
    for entry in &content_manifest.entries {
        if !row_ids.contains(entry.example_id.as_str()) {
            return Err(DatasetError::InvalidInput("orphan_content_reference"));
        }
        if !paths_by_file_id.contains_key(entry.file_id.as_str()) {
            return Err(DatasetError::InvalidInput("unknown_content_file"));
        }
        entries_by_example
            .entry(entry.example_id.as_str())
            .or_default()
            .push(entry);
    }
    let mut documents = BTreeMap::new();
    for row in &exchange.examples {
        let Some(entries) = entries_by_example.get(row.example_id.as_str()) else {
            return Err(DatasetError::InvalidInput("missing_example_files"));
        };
        let mut sorted_entries: Vec<&crate::ContentManifestEntry> =
            entries.iter().copied().collect();
        sorted_entries.sort_by(|left, right| {
            (left.side, left.file_id.as_str()).cmp(&(right.side, right.file_id.as_str()))
        });
        let mut files = Vec::with_capacity(sorted_entries.len());
        for entry in sorted_entries {
            let path = paths_by_file_id
                .get(entry.file_id.as_str())
                .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
            let bytes = original_files
                .get(*path)
                .ok_or(DatasetError::InvalidInput("missing_package_file"))?;
            files.push(bytes.clone());
        }
        if files.is_empty() {
            return Err(DatasetError::InvalidInput("missing_example_files"));
        }
        documents.insert(row.example_id.clone(), files);
    }
    Ok(documents)
}

fn validate_proof_artifact_hashes(
    manifest: &PackageManifest,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    content_manifest: &ContentManifest,
    exchange: &DatasetSplitExchange,
    split_proof: &SplitProof,
    conflict_resolutions: &[ConflictResolutionRecord],
) -> Result<(), DatasetError> {
    if split_proof.exchange_sha256
        != sha256_hex(exchange.to_json_string().as_bytes())
    {
        return Err(DatasetError::InvalidInput("exchange_sha256_mismatch"));
    }
    let companion_json = companion_metadata_to_json_string(companion);
    if split_proof.metadata_sha256 != sha256_hex(companion_json.as_bytes()) {
        return Err(DatasetError::InvalidInput("metadata_sha256_mismatch"));
    }
    let annotations_json = annotations_to_json_string(
        &manifest.ontology_version,
        annotations,
        conflict_resolutions,
    );
    if split_proof.adjudication_sha256 != sha256_hex(annotations_json.as_bytes()) {
        return Err(DatasetError::InvalidInput("adjudication_sha256_mismatch"));
    }
    let content_json = content_manifest.to_json_string();
    if split_proof.content_manifest_sha256 != sha256_hex(content_json.as_bytes()) {
        return Err(DatasetError::InvalidInput(
            "content_manifest_sha256_mismatch",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_package_grouping(
    manifest: &PackageManifest,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    content_manifest: &ContentManifest,
    exchange: &DatasetSplitExchange,
    split_proof: &SplitProof,
    original_files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), DatasetError> {
    let author_keys = manifest_author_key_lookup(manifest);
    let mut graph_examples = Vec::with_capacity(exchange.examples.len());
    for row in &exchange.examples {
        let record = companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        let annotation = annotations
            .get(&record.adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_annotation_record"))?;
        graph_examples.push(LeakageGraphExample {
            example_id: row.example_id.as_str(),
            left_id: row.left_id.as_str(),
            right_id: row.right_id.as_str(),
            source_group_id: row.source_group_id.as_str(),
            annotation_group_id: annotation
                .group_id
                .as_deref()
                .filter(|group_id| is_present(group_id)),
            leakage_units: &record.leakage_units,
            left_author_key: author_keys.get(row.left_id.as_str()).copied(),
            right_author_key: author_keys.get(row.right_id.as_str()).copied(),
            synthetic: record.synthetic,
        });
    }

    let mut content_hashes: BTreeMap<String, Vec<String>> = exchange
        .examples
        .iter()
        .map(|row| (row.example_id.clone(), Vec::new()))
        .collect();
    for entry in &content_manifest.entries {
        if let Some(hashes) = content_hashes.get_mut(&entry.example_id) {
            hashes.push(entry.content_sha256.clone());
        }
    }
    for hashes in content_hashes.values_mut() {
        hashes.sort();
        hashes.dedup();
    }
    let documents = example_documents(manifest, exchange, content_manifest, original_files)?;
    let graph = build_leakage_graph(&graph_examples, &content_hashes, Some(&documents))?;

    let rows_by_id: BTreeMap<&str, &crate::SplitExample> = exchange
        .examples
        .iter()
        .map(|row| (row.example_id.as_str(), row))
        .collect();
    let mut covered_examples: BTreeSet<&str> = BTreeSet::new();
    for component in &graph.components {
        let mut component_split: Option<Split> = None;
        for id in &component.example_ids {
            let row = rows_by_id
                .get(id.as_str())
                .ok_or(DatasetError::InvalidInput("split_assignment_mismatch"))?;
            covered_examples.insert(id.as_str());
            let record = companion
                .get(id)
                .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
            if record.component_id != component.component_id {
                return Err(DatasetError::InvalidInput("component_id_mismatch"));
            }
            match component_split {
                Some(existing) if existing != row.split => return Err(DatasetError::SplitLeakage),
                Some(_) => {}
                None => component_split = Some(row.split),
            }
        }
    }
    if covered_examples.len() != exchange.examples.len() {
        return Err(DatasetError::InvalidInput("split_assignment_mismatch"));
    }

    let policy = SplitPolicy {
        policy_version: split_proof.policy_version.clone(),
        seed: split_proof.seed.clone(),
    };
    match split_proof.package_kind {
        PackageKind::Full => {
            let known_ids: BTreeSet<&str> = exchange
                .examples
                .iter()
                .map(|row| row.example_id.as_str())
                .collect();
            let held_out_example_ids = validate_held_out_input(
                split_proof.held_out_unit_kind,
                split_proof.held_out_example_ids.as_deref(),
                &known_ids,
            )?;
            let allocation = allocate_grouped_split(&graph, &policy, &held_out_example_ids)?;
            if allocation.ordered_example_ids.len() != exchange.examples.len()
                || allocation
                    .ordered_example_ids
                    .iter()
                    .zip(exchange.examples.iter())
                    .any(|(expected, row)| *expected != row.example_id)
            {
                return Err(DatasetError::InvalidInput("split_replay_mismatch"));
            }
            for row in &exchange.examples {
                let expected_split = allocation
                    .split_by_example
                    .get(&row.example_id)
                    .ok_or(DatasetError::InvalidInput("split_replay_mismatch"))?;
                if *expected_split != row.split {
                    return Err(DatasetError::InvalidInput("split_replay_mismatch"));
                }
                let record = companion
                    .get(&row.example_id)
                    .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
                if row.split == Split::Calibration {
                    let expected_part =
                        allocation.calibration_partition.get(&row.example_id).copied();
                    if expected_part.is_none() || expected_part != record.calibration_part {
                        return Err(DatasetError::InvalidInput(
                            "calibration_partition_mismatch",
                        ));
                    }
                } else if record.calibration_part.is_some() {
                    return Err(DatasetError::InvalidInput("calibration_part_mismatch"));
                }
            }
        }
        PackageKind::DevelopmentSubset => {
            if exchange
                .examples
                .iter()
                .any(|row| row.split == Split::Test)
            {
                return Err(DatasetError::InvalidInput(
                    "test_rows_in_development_subset",
                ));
            }
            let split_by_example: BTreeMap<String, Split> = exchange
                .examples
                .iter()
                .map(|row| (row.example_id.clone(), row.split))
                .collect();
            let expected_parts =
                visible_subset_calibration_partition(&graph, &policy, &split_by_example)?;
            for row in &exchange.examples {
                let record = companion
                    .get(&row.example_id)
                    .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
                if row.split == Split::Calibration {
                    let expected_part = expected_parts.get(&row.example_id).copied();
                    if expected_part.is_none() || expected_part != record.calibration_part {
                        return Err(DatasetError::InvalidInput(
                            "calibration_partition_mismatch",
                        ));
                    }
                } else if record.calibration_part.is_some() {
                    return Err(DatasetError::InvalidInput("calibration_part_mismatch"));
                }
            }
        }
    }
    Ok(())
}

/// Run all artifact cross-validation over typed package records, including full
/// `grouped-split/1` replay (or visible-only development-subset checks), lean
/// component reconstruction from payload/content/near-duplicates, complete
/// per-side content coverage, and proof artifact hashes.
///
/// `original_files` contains only the package's original content files (the
/// seven root artifacts excluded).
#[allow(clippy::too_many_arguments)]
pub fn validate_package_records(
    manifest: &PackageManifest,
    annotations: &BTreeMap<String, PackageAnnotationRecord>,
    companion: &BTreeMap<String, PackageCompanionRecord>,
    content_manifest: &ContentManifest,
    exchange: &DatasetSplitExchange,
    split_proof: &SplitProof,
    conflict_resolutions: &[ConflictResolutionRecord],
    original_files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), DatasetError> {
    validate_annotations_and_companion_with_resolutions(
        manifest,
        exchange,
        companion,
        annotations,
        conflict_resolutions,
    )?;
    validate_conflict_resolutions(conflict_resolutions, annotations)?;
    validate_content_manifest(manifest, exchange, content_manifest)?;
    let summary = manifest.validate_contents(original_files)?;
    if !summary.oversized_file_ids.is_empty() {
        return Err(DatasetError::InvalidInput("per_file_size_limit_exceeded"));
    }
    split_proof.validate()?;
    if split_proof.package_kind != manifest.package_kind {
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
    validate_package_grouping(
        manifest,
        annotations,
        companion,
        content_manifest,
        exchange,
        split_proof,
        original_files,
    )?;
    validate_proof_artifact_hashes(
        manifest,
        annotations,
        companion,
        content_manifest,
        exchange,
        split_proof,
        conflict_resolutions,
    )?;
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
    let annotations_json = annotations_to_json_string(
        &manifest.ontology_version,
        annotations,
        conflict_resolutions,
    );
    let companion_json = companion_metadata_to_json_string(companion);
    let content_manifest_json = content_manifest.to_json_string();
    let exchange_json = exchange.to_json_string();
    let mut proof = split_proof.clone();
    proof.exchange_sha256 = sha256_hex(exchange_json.as_bytes());
    proof.metadata_sha256 = sha256_hex(companion_json.as_bytes());
    proof.adjudication_sha256 = sha256_hex(annotations_json.as_bytes());
    proof.content_manifest_sha256 = sha256_hex(content_manifest_json.as_bytes());
    validate_package_records(
        manifest,
        annotations,
        companion,
        content_manifest,
        exchange,
        &proof,
        conflict_resolutions,
        original_files,
    )?;

    let mut files = original_files.clone();
    files.insert("manifest.json".to_owned(), manifest.to_json_bytes());
    files.insert("annotations.json".to_owned(), annotations_json.into_bytes());
    files.insert(
        "companion_metadata.json".to_owned(),
        companion_json.into_bytes(),
    );
    files.insert(
        "content_manifest.json".to_owned(),
        content_manifest_json.into_bytes(),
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
/// All seven root artifacts must be present. Only root JSON artifacts are read
/// before the manifest/exchange/content coverage/subset preflight succeeds;
/// declared original content bytes are read last so development-only checks
/// never read or hash content first. Full semantic validation remains the
/// independent reader step after this file adapter returns.
pub fn read_package_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, DatasetError> {
    let root_meta = fs::symlink_metadata(root)
        .map_err(|_| DatasetError::InvalidInput("missing_package_root"))?;
    if root_meta.file_type().is_symlink() {
        return Err(DatasetError::InvalidInput("package_root_symlink"));
    }
    if !root_meta.is_dir() {
        return Err(DatasetError::InvalidInput("missing_package_root"));
    }
    let mut file_paths: BTreeSet<String> = BTreeSet::new();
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
            file_paths.insert(relative);
        }
    }
    for required in RESERVED_ROOT_ARTIFACTS {
        if !file_paths.contains(required) {
            return Err(DatasetError::InvalidInput("missing_package_artifact"));
        }
    }

    let mut files = BTreeMap::new();
    for artifact in PackageDigestManifest::REQUIRED_ARTIFACTS {
        let bytes = fs::read(root.join(artifact))
            .map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
        files.insert(artifact.to_owned(), bytes);
    }
    let declared_paths =
        crate::reader::preflight_package_metadata_paths(&files, &file_paths)?;
    let digests_bytes = fs::read(root.join("digests.json"))
        .map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
    files.insert("digests.json".to_owned(), digests_bytes);
    for path in declared_paths {
        let bytes =
            fs::read(root.join(&path)).map_err(|_| DatasetError::InvalidInput("package_read_failed"))?;
        files.insert(path, bytes);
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
