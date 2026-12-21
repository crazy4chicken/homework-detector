//! Typed authorized UTF-8 data-package manifest and digest validation.
//!
//! This is the pure data contract described by the updated REQ-065 package
//! schema. It performs standalone checks without building any other project,
//! using only the standard library. JSON decoding of on-disk artifacts belongs
//! to the surrounding distribution tooling; these records describe the values
//! that must survive that decoding.

use std::collections::{BTreeMap, BTreeSet};

use crate::resolver::is_safe_package_path;
use crate::sha256::sha256_hex;
use crate::validation::validate_span;
use crate::validation::{is_sha256_hex, require_present, validate_authorization};
use crate::{
    CalibrationPart, DatasetError, DatasetSplitExchange, ExampleStratum, HardNegativeClass,
    IngestionAuthorization, Label, Side, SupportingSpan,
};

/// Root-owned hard per-run limits (REQ-062).
pub const MAX_SUBMISSIONS: usize = 500;
pub const MAX_DECODED_BYTES_PER_FILE: u64 = 1_048_576;
pub const MAX_TOTAL_DECODED_BYTES: u64 = 33_554_432;
/// Shared pilot-package schema version used by the model-side standalone
/// resolver (`model/src/homework_model/pilot_package.py`).
pub const PACKAGE_SCHEMA_VERSION: &str = "1";

pub(crate) fn parse_iso_date(value: &str) -> Option<(i32, u32, u32)> {
    if !value.is_ascii() {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = value[0..4].parse().ok()?;
    let month: u32 = value[5..7].parse().ok()?;
    let day: u32 = value[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => unreachable!(),
    };
    (day <= days_in_month).then_some((year, month, day))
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
    pub ontology_version: String,
    pub authorization: IngestionAuthorization,
    pub approved_retention_expiry: String,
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
        require_present(
            &self.approved_retention_expiry,
            "missing_approved_retention_expiry",
        )?;
        if parse_iso_date(&self.approved_retention_expiry).is_none() {
            return Err(DatasetError::InvalidInput("invalid_retention_expiry"));
        }
        validate_authorization(&self.authorization)?;

        if self.submissions.is_empty() {
            return Err(DatasetError::InvalidInput("empty_submissions"));
        }
        if self.submissions.len() > MAX_SUBMISSIONS {
            return Err(DatasetError::InvalidInput("submission_limit_exceeded"));
        }
        let authorized_cohorts: BTreeSet<&str> = self
            .authorization
            .cohort_ids
            .iter()
            .map(String::as_str)
            .collect();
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
                || submission.assignment_id != self.authorization.assignment_id
            {
                return Err(DatasetError::Unauthorized);
            }
            if submission.files.is_empty() {
                return Err(DatasetError::InvalidInput("submission_without_files"));
            }
            for file in &submission.files {
                file.validate_descriptor()?;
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

    /// Return whether the approved retention has expired as of `as_of_date`
    /// (an ISO `YYYY-MM-DD` date). The bundle is expired on the expiry date
    /// itself. This is a pure comparison: no clock is read.
    pub fn retention_expired_on(&self, as_of_date: &str) -> Result<bool, DatasetError> {
        let expiry = parse_iso_date(&self.approved_retention_expiry)
            .ok_or(DatasetError::InvalidInput("invalid_retention_expiry"))?;
        let today =
            parse_iso_date(as_of_date).ok_or(DatasetError::InvalidInput("invalid_as_of_date"))?;
        Ok(today >= expiry)
    }

    /// Fail closed when the retention approval is missing, malformed, or
    /// expired on the supplied date.
    pub fn validate_retention_on(&self, as_of_date: &str) -> Result<(), DatasetError> {
        self.validate()?;
        if self.retention_expired_on(as_of_date)? {
            return Err(DatasetError::InvalidInput("retention_expired"));
        }
        Ok(())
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
    pub const REQUIRED_ARTIFACTS: [&'static str; 5] = [
        "manifest.json",
        "annotations.json",
        "companion_metadata.json",
        "exchange.json",
        "split_proof.json",
    ];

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
        package_sha256: &str,
        artifacts: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, DatasetError> {
        let entries = artifacts
            .iter()
            .map(|(path, bytes)| (path.clone(), sha256_hex(bytes)))
            .collect();
        let digest = Self {
            package_id: package_id.to_owned(),
            package_version: package_version.to_owned(),
            package_sha256: package_sha256.to_owned(),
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
        let files = self
            .files
            .iter()
            .map(PackageFileReference::to_json_string)
            .collect::<Vec<_>>()
            .join(",");
        let author_key = match &self.author_key {
            Some(author_key) => format!(",\"author_key\":{}", json_quote(author_key)),
            None => String::new(),
        };
        format!(
            "{{\"submission_id\":{},\"cohort_id\":{},\"assignment_id\":{}{},\"files\":[{}]}}",
            json_quote(&self.submission_id),
            json_quote(&self.cohort_id),
            json_quote(&self.assignment_id),
            author_key,
            files
        )
    }
}

impl PackageManifest {
    /// Deterministic compact JSON accepted by the shared M1 pilot resolver.
    pub fn to_json_string(&self) -> String {
        let authorization = &self.authorization;
        let cohort_ids = authorization
            .cohort_ids
            .iter()
            .map(|cohort| json_quote(cohort))
            .collect::<Vec<_>>()
            .join(",");
        let submissions = self
            .submissions
            .iter()
            .map(PackageSubmission::to_json_string)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"schema_version\":{},\"package_id\":{},\"package_version\":{},\"ontology_version\":{},\"authorization\":{{\"authorization_id\":{},\"policy_version\":{},\"assignment_id\":{},\"cohort_ids\":[{}],\"cross_cohort_authorized\":{},\"authorized_by\":{},\"authorized_on\":{}}},\"approved_retention_expiry\":{},\"submissions\":[{}]}}",
            json_quote(&self.schema_version),
            json_quote(&self.package_id),
            json_quote(&self.package_version),
            json_quote(&self.ontology_version),
            json_quote(&authorization.authorization_id),
            json_quote(&authorization.policy_version),
            json_quote(&authorization.assignment_id),
            cohort_ids,
            if authorization.cross_cohort_authorized {
                "true"
            } else {
                "false"
            },
            json_quote(&authorization.authorized_by),
            json_quote(&authorization.authorized_on),
            json_quote(&self.approved_retention_expiry),
            submissions
        )
    }

    pub fn to_json_bytes(&self) -> Vec<u8> {
        self.to_json_string().into_bytes()
    }
}

/// Restricted companion metadata record for one `example_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCompanionRecord {
    pub hard_negative_class: Option<HardNegativeClass>,
    pub synthetic: bool,
    pub adjudication_id: String,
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
    for row in &exchange.examples {
        let record = companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        require_present(&record.adjudication_id, "missing_adjudication_id")?;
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
