//! Authorized immutable-content resolver port and reference adapters.
//!
//! The resolver is an evaluation-workspace component. It verifies the active
//! assignment/cohort grouping scope, immutable content hashes, byte lengths,
//! UTF-8, and requested ranges before returning exact raw bytes or excerpts.

use std::collections::{BTreeMap, BTreeSet};

use crate::sha256::sha256_hex;
use crate::validation::{require_present, validate_scope};
use crate::{
    DatasetError, DatasetScope, DecodedPackage, PackageKind, PackageSubmission, Side, Split,
};

/// Zero-based, half-open raw byte range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start_byte: u64,
    pub end_byte: u64,
}

/// Request for one example-side file, optionally limited to a raw byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentRequest {
    pub example_id: String,
    pub side: Side,
    pub file_id: String,
    pub expected_content_sha256: String,
    pub requested_range: Option<ByteRange>,
}

/// Verified bytes/excerpt with its provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedContent {
    pub bytes: Vec<u8>,
    pub assignment_id: String,
    pub example_id: String,
    pub side: Side,
    pub file_id: String,
    pub content_sha256: String,
    pub start_byte: u64,
    pub end_byte: u64,
}

/// Allow/deny outcome recorded by the resolver access log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessDecision {
    Allowed,
    Denied,
}

/// Access-log entry recording request identifiers and decision metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentAccessLogEntry {
    pub assignment_id: String,
    pub example_id: String,
    pub side: Side,
    pub file_id: String,
    pub expected_content_sha256: String,
    pub requested_range: Option<ByteRange>,
    pub decision: AccessDecision,
    pub reason_code: &'static str,
}

/// Port for authorized immutable content resolution.
///
/// Implementations verify the active assignment/cohort grouping scope, the
/// immutable content hash, byte length, UTF-8, and the requested offsets;
/// return only the requested bytes or excerpt with verified provenance; and
/// record every access with request identifiers and decision metadata.
pub trait AuthorizedContentResolver {
    fn resolve(
        &mut self,
        authorization: &DatasetScope,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError>;

    fn access_log(&self) -> &[ContentAccessLogEntry];
}

/// One immutable file held by the in-memory reference resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredContentFile {
    pub side: Side,
    pub file_id: String,
    /// Canonical package-relative path. Absolute paths, traversal, backslashes,
    /// empty segments, and symlink escapes are rejected.
    pub package_path: String,
    pub is_symlink: bool,
    pub bytes: Vec<u8>,
}

/// Immutable raw files and cohort membership for one example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredExampleContent {
    pub example_id: String,
    /// Assignment this example belongs to. A resolver scope must name the
    /// same assignment before any content can be read.
    pub assignment_id: String,
    pub left_cohort_id: String,
    pub right_cohort_id: String,
    pub files: Vec<StoredContentFile>,
}

/// In-memory reference implementation for the evaluation workspace.
///
/// This is an offline test/evaluation adapter, not a production content store.
/// It keeps raw bytes immutable after construction and appends one log entry
/// for every resolution attempt, including denials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InMemoryAuthorizedContentResolver {
    examples: Vec<StoredExampleContent>,
    access_log: Vec<ContentAccessLogEntry>,
}

/// A canonical package-relative path is non-empty, uses `/`, has no drive
/// prefix, no NUL, no backslash, and no empty, `.` or `..` segment.
pub fn is_safe_package_path(path: &str) -> bool {
    if path.is_empty()
        || path.contains('\0')
        || path.contains('\\')
        || path.starts_with('/')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return false;
    }
    path.split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

impl InMemoryAuthorizedContentResolver {
    /// Construct a resolver over immutable example content.
    ///
    /// The constructor validates structural uniqueness and canonical paths but
    /// does not verify hashes until a resolution request is checked against its
    /// expected digest.
    pub fn new(examples: Vec<StoredExampleContent>) -> Result<Self, DatasetError> {
        let mut example_ids: BTreeSet<&str> = BTreeSet::new();
        for example in &examples {
            require_present(&example.example_id, "missing_example_id")?;
            require_present(&example.assignment_id, "missing_assignment_id")?;
            require_present(&example.left_cohort_id, "missing_left_cohort_id")?;
            require_present(&example.right_cohort_id, "missing_right_cohort_id")?;
            if !example_ids.insert(example.example_id.as_str()) {
                return Err(DatasetError::InvalidInput("duplicate_example_id"));
            }
            let mut file_keys: BTreeSet<(Side, &str)> = BTreeSet::new();
            for file in &example.files {
                require_present(&file.file_id, "missing_content_file_id")?;
                require_present(&file.package_path, "missing_package_path")?;
                if file.is_symlink {
                    return Err(DatasetError::InvalidInput("symlink_escape"));
                }
                if !is_safe_package_path(&file.package_path) {
                    return Err(DatasetError::InvalidInput("unsafe_package_path"));
                }
                if !file_keys.insert((file.side, file.file_id.as_str())) {
                    return Err(DatasetError::InvalidInput("duplicate_content_reference"));
                }
            }
        }
        Ok(Self {
            examples,
            access_log: Vec::new(),
        })
    }
}

/// One verified file in a package-backed resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PackageContentFile {
    side: Side,
    file_id: String,
    submission_id: String,
    content_sha256: String,
    byte_length: u64,
    bytes: Vec<u8>,
}

/// Verified exchange row content in a package-backed resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PackageExampleContent {
    split: Split,
    left_id: String,
    right_id: String,
    left_cohort_id: String,
    right_cohort_id: String,
    files: Vec<PackageContentFile>,
}

/// Verified resolver built only from a validated package and its exact bytes.
///
/// It preserves exchange left/right orientation, original byte/hash/length
/// identities, and denies unknown or foreign examples, sides, files, or test
/// access when constructed for a development handoff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageAuthorizedContentResolver {
    package_scope: DatasetScope,
    allow_test: bool,
    examples: BTreeMap<String, PackageExampleContent>,
    access_log: Vec<ContentAccessLogEntry>,
}

impl PackageAuthorizedContentResolver {
    pub(crate) fn from_verified_package(
        files: &BTreeMap<String, Vec<u8>>,
        decoded: &DecodedPackage,
        allow_test: bool,
    ) -> Result<Self, DatasetError> {
        let scope = &decoded.manifest.scope;
        if !allow_test {
            if decoded.manifest.package_kind != PackageKind::DevelopmentSubset {
                return Err(DatasetError::InvalidInput(
                    "full_package_in_development_projection",
                ));
            }
            if decoded
                .exchange
                .examples
                .iter()
                .any(|row| row.split == Split::Test)
            {
                return Err(DatasetError::InvalidInput(
                    "test_split_in_development_projection",
                ));
            }
            if decoded.split_proof.held_out_example_ids.is_some() {
                return Err(DatasetError::InvalidInput(
                    "held_out_example_ids_in_development_projection",
                ));
            }
            let visible_ids: BTreeSet<&str> = decoded
                .exchange
                .examples
                .iter()
                .map(|row| row.example_id.as_str())
                .collect();
            if decoded
                .content_manifest
                .entries
                .iter()
                .any(|entry| !visible_ids.contains(entry.example_id.as_str()))
            {
                return Err(DatasetError::InvalidInput(
                    "test_content_reference_in_development_projection",
                ));
            }
        }
        let allow_test = allow_test && decoded.manifest.package_kind == PackageKind::Full;
        let cohorts: BTreeSet<&str> = scope.cohort_ids.iter().map(String::as_str).collect();
        let submissions: BTreeMap<&str, &PackageSubmission> = decoded
            .manifest
            .submissions
            .iter()
            .map(|submission| (submission.submission_id.as_str(), submission))
            .collect();
        let mut examples = BTreeMap::new();
        for row in &decoded.exchange.examples {
            if row.split == Split::Test && !allow_test {
                return Err(DatasetError::InvalidInput(
                    "test_split_in_development_projection",
                ));
            }
            let left = submissions
                .get(row.left_id.as_str())
                .ok_or(DatasetError::InvalidInput("unknown_package_submission"))?;
            let right = submissions
                .get(row.right_id.as_str())
                .ok_or(DatasetError::InvalidInput("unknown_package_submission"))?;
            for submission in [left, right] {
                if submission.assignment_id != scope.assignment_id
                    || !cohorts.contains(submission.cohort_id.as_str())
                {
                    return Err(DatasetError::Unauthorized);
                }
            }
            let mut stored_files = Vec::new();
            for entry in decoded
                .content_manifest
                .entries
                .iter()
                .filter(|entry| entry.example_id == row.example_id)
            {
                let (submission, side_submission_id) = match entry.side {
                    Side::Left => (left, row.left_id.as_str()),
                    Side::Right => (right, row.right_id.as_str()),
                };
                if submission.submission_id != side_submission_id {
                    return Err(DatasetError::InvalidInput("unknown_content_submission"));
                }
                if entry.cohort_id != submission.cohort_id {
                    return Err(DatasetError::InvalidInput("content_cohort_mismatch"));
                }
                let file = submission
                    .files
                    .iter()
                    .find(|file| file.file_id == entry.file_id)
                    .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
                if entry.content_sha256 != file.content_sha256
                    || entry.byte_length != file.byte_length
                {
                    return Err(DatasetError::InvalidInput("content_descriptor_mismatch"));
                }
                if !is_safe_package_path(&file.path) {
                    return Err(DatasetError::InvalidInput("unsafe_package_path"));
                }
                let bytes = files
                    .get(&file.path)
                    .ok_or(DatasetError::InvalidInput("missing_package_file"))?;
                if bytes.len() as u64 != file.byte_length {
                    return Err(DatasetError::InvalidInput("byte_length_mismatch"));
                }
                if std::str::from_utf8(bytes).is_err() {
                    return Err(DatasetError::InvalidInput("non_utf8_content"));
                }
                if sha256_hex(bytes) != file.content_sha256 {
                    return Err(DatasetError::InvalidInput("content_hash_mismatch"));
                }
                stored_files.push(PackageContentFile {
                    side: entry.side,
                    file_id: entry.file_id.clone(),
                    submission_id: submission.submission_id.clone(),
                    content_sha256: file.content_sha256.clone(),
                    byte_length: file.byte_length,
                    bytes: bytes.clone(),
                });
            }
            for side in [Side::Left, Side::Right] {
                if !stored_files.iter().any(|file| file.side == side) {
                    return Err(DatasetError::InvalidInput("missing_side_content_reference"));
                }
            }
            examples.insert(
                row.example_id.clone(),
                PackageExampleContent {
                    split: row.split,
                    left_id: row.left_id.clone(),
                    right_id: row.right_id.clone(),
                    left_cohort_id: left.cohort_id.clone(),
                    right_cohort_id: right.cohort_id.clone(),
                    files: stored_files,
                },
            );
        }
        Ok(Self {
            package_scope: scope.clone(),
            allow_test,
            examples,
            access_log: Vec::new(),
        })
    }
}

fn expected_hash_is_valid(request: &ContentRequest) -> bool {
    crate::validation::is_lower_sha256_hex(&request.expected_content_sha256)
}

fn resolve_inner(
    examples: &[StoredExampleContent],
    authorization: &DatasetScope,
    request: &ContentRequest,
) -> Result<ResolvedContent, DatasetError> {
    validate_scope(authorization)?;
    require_present(&request.example_id, "missing_example_id")?;
    require_present(&request.file_id, "missing_content_file_id")?;
    if !expected_hash_is_valid(request) {
        return Err(DatasetError::InvalidInput(
            "invalid_expected_content_sha256",
        ));
    }

    let example = examples
        .iter()
        .find(|example| example.example_id == request.example_id)
        .ok_or(DatasetError::InvalidInput("unknown_example"))?;
    if example.assignment_id != authorization.assignment_id {
        return Err(DatasetError::Unauthorized);
    }
    let authorized_cohorts: BTreeSet<&str> = authorization
        .cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    if !authorized_cohorts.contains(example.left_cohort_id.as_str())
        || !authorized_cohorts.contains(example.right_cohort_id.as_str())
    {
        return Err(DatasetError::Unauthorized);
    }

    let file = example
        .files
        .iter()
        .find(|file| file.side == request.side && file.file_id == request.file_id)
        .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
    let actual_sha256 = sha256_hex(&file.bytes);
    if actual_sha256 != request.expected_content_sha256 {
        return Err(DatasetError::InvalidInput("content_hash_mismatch"));
    }
    if std::str::from_utf8(&file.bytes).is_err() {
        return Err(DatasetError::InvalidInput("non_utf8_content"));
    }

    let full_length = file.bytes.len() as u64;
    let (start_byte, end_byte) = match request.requested_range {
        Some(range) => {
            if range.start_byte >= range.end_byte || range.end_byte > full_length {
                return Err(DatasetError::InvalidInput("invalid_requested_range"));
            }
            (range.start_byte, range.end_byte)
        }
        None => (0, full_length),
    };
    let start = start_byte as usize;
    let end = end_byte as usize;
    Ok(ResolvedContent {
        bytes: file.bytes[start..end].to_vec(),
        assignment_id: authorization.assignment_id.clone(),
        example_id: example.example_id.clone(),
        side: file.side,
        file_id: file.file_id.clone(),
        content_sha256: actual_sha256,
        start_byte,
        end_byte,
    })
}

fn resolve_package_inner(
    package_scope: &DatasetScope,
    allow_test: bool,
    examples: &BTreeMap<String, PackageExampleContent>,
    authorization: &DatasetScope,
    request: &ContentRequest,
) -> Result<ResolvedContent, DatasetError> {
    validate_scope(authorization)?;
    if authorization.assignment_id != package_scope.assignment_id {
        return Err(DatasetError::Unauthorized);
    }
    let authorized_cohorts: BTreeSet<&str> = authorization
        .cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    if package_scope
        .cohort_ids
        .iter()
        .any(|cohort| !authorized_cohorts.contains(cohort.as_str()))
    {
        return Err(DatasetError::Unauthorized);
    }
    require_present(&request.example_id, "missing_example_id")?;
    require_present(&request.file_id, "missing_content_file_id")?;
    if !expected_hash_is_valid(request) {
        return Err(DatasetError::InvalidInput(
            "invalid_expected_content_sha256",
        ));
    }

    let example = examples
        .get(&request.example_id)
        .ok_or(DatasetError::InvalidInput("unknown_example"))?;
    if example.split == Split::Test && !allow_test {
        return Err(DatasetError::InvalidInput("test_content_access_denied"));
    }
    if !authorized_cohorts.contains(example.left_cohort_id.as_str())
        || !authorized_cohorts.contains(example.right_cohort_id.as_str())
    {
        return Err(DatasetError::Unauthorized);
    }

    let expected_submission = match request.side {
        Side::Left => example.left_id.as_str(),
        Side::Right => example.right_id.as_str(),
    };
    let file = example
        .files
        .iter()
        .find(|file| {
            file.side == request.side
                && file.file_id == request.file_id
                && file.submission_id == expected_submission
        })
        .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
    if std::str::from_utf8(&file.bytes).is_err() {
        return Err(DatasetError::InvalidInput("non_utf8_content"));
    }
    if file.bytes.len() as u64 != file.byte_length {
        return Err(DatasetError::InvalidInput("byte_length_mismatch"));
    }
    let actual_sha256 = sha256_hex(&file.bytes);
    if actual_sha256 != file.content_sha256 || actual_sha256 != request.expected_content_sha256 {
        return Err(DatasetError::InvalidInput("content_hash_mismatch"));
    }

    let full_length = file.bytes.len() as u64;
    let (start_byte, end_byte) = match request.requested_range {
        Some(range) => {
            if range.start_byte >= range.end_byte || range.end_byte > full_length {
                return Err(DatasetError::InvalidInput("invalid_requested_range"));
            }
            (range.start_byte, range.end_byte)
        }
        None => (0, full_length),
    };
    let start = start_byte as usize;
    let end = end_byte as usize;
    Ok(ResolvedContent {
        bytes: file.bytes[start..end].to_vec(),
        assignment_id: authorization.assignment_id.clone(),
        example_id: request.example_id.clone(),
        side: file.side,
        file_id: file.file_id.clone(),
        content_sha256: actual_sha256,
        start_byte,
        end_byte,
    })
}

fn denial_reason(error: &DatasetError) -> &'static str {
    match error {
        DatasetError::Unauthorized => "unauthorized",
        DatasetError::InvalidInput(reason) => reason,
        DatasetError::SplitLeakage => "split_leakage",
    }
}

impl AuthorizedContentResolver for InMemoryAuthorizedContentResolver {
    fn resolve(
        &mut self,
        authorization: &DatasetScope,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError> {
        let outcome = resolve_inner(&self.examples, authorization, request);
        self.record_attempt(authorization, request, &outcome);
        outcome
    }

    fn access_log(&self) -> &[ContentAccessLogEntry] {
        &self.access_log
    }
}

impl InMemoryAuthorizedContentResolver {
    fn record_attempt(
        &mut self,
        authorization: &DatasetScope,
        request: &ContentRequest,
        outcome: &Result<ResolvedContent, DatasetError>,
    ) {
        let (decision, reason_code) = match outcome {
            Ok(_) => (AccessDecision::Allowed, "allowed"),
            Err(error) => (AccessDecision::Denied, denial_reason(error)),
        };
        self.access_log.push(ContentAccessLogEntry {
            assignment_id: authorization.assignment_id.clone(),
            example_id: request.example_id.clone(),
            side: request.side,
            file_id: request.file_id.clone(),
            expected_content_sha256: request.expected_content_sha256.clone(),
            requested_range: request.requested_range,
            decision,
            reason_code,
        });
    }
}

impl AuthorizedContentResolver for PackageAuthorizedContentResolver {
    fn resolve(
        &mut self,
        authorization: &DatasetScope,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError> {
        let outcome = resolve_package_inner(
            &self.package_scope,
            self.allow_test,
            &self.examples,
            authorization,
            request,
        );
        let (decision, reason_code) = match &outcome {
            Ok(_) => (AccessDecision::Allowed, "allowed"),
            Err(error) => (AccessDecision::Denied, denial_reason(error)),
        };
        self.access_log.push(ContentAccessLogEntry {
            assignment_id: authorization.assignment_id.clone(),
            example_id: request.example_id.clone(),
            side: request.side,
            file_id: request.file_id.clone(),
            expected_content_sha256: request.expected_content_sha256.clone(),
            requested_range: request.requested_range,
            decision,
            reason_code,
        });
        outcome
    }

    fn access_log(&self) -> &[ContentAccessLogEntry] {
        &self.access_log
    }
}
