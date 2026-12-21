//! Authorized immutable-content resolver port and an in-memory reference adapter.
//!
//! The resolver is a B-controlled evaluation-workspace component. It is not
//! part of the model-development handoff and it must never log raw content.

use std::collections::BTreeSet;
use std::fmt;

use crate::package::parse_iso_date;
use crate::sha256::sha256_hex;
use crate::validation::{is_sha256_hex, require_present, validate_authorization};
use crate::{DatasetError, IngestionAuthorization, Side};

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

/// Verified bytes/excerpt with its provenance. Raw bytes are intentionally not
/// shown by `Debug` so accidental diagnostic logging cannot echo content.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedContent {
    pub bytes: Vec<u8>,
    pub authorization_id: String,
    pub example_id: String,
    pub side: Side,
    pub file_id: String,
    pub content_sha256: String,
    pub start_byte: u64,
    pub end_byte: u64,
}

impl fmt::Debug for ResolvedContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedContent")
            .field(
                "bytes",
                &format_args!("<{} bytes redacted>", self.bytes.len()),
            )
            .field("authorization_id", &self.authorization_id)
            .field("example_id", &self.example_id)
            .field("side", &self.side)
            .field("file_id", &self.file_id)
            .field("content_sha256", &self.content_sha256)
            .field("start_byte", &self.start_byte)
            .field("end_byte", &self.end_byte)
            .finish()
    }
}

/// Allow/deny outcome recorded by the resolver access log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessDecision {
    Allowed,
    Denied,
}

/// Pseudonymous access-log entry. It never carries raw content, excerpts, or
/// identity mappings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentAccessLogEntry {
    pub authorization_id: String,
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
/// Implementations verify the active authorization scope, the immutable
/// content hash, and the requested offsets; return only the requested bytes or
/// excerpt with verified provenance; and record every access with pseudonymous
/// identifiers and no raw content.
pub trait AuthorizedContentResolver {
    fn resolve(
        &mut self,
        authorization: &IngestionAuthorization,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError>;

    fn access_log(&self) -> &[ContentAccessLogEntry];
}

/// One immutable file held by the in-memory reference resolver.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredContentFile {
    pub side: Side,
    pub file_id: String,
    /// Canonical package-relative path. Absolute paths, traversal, backslashes,
    /// empty segments, and symlink escapes are rejected.
    pub package_path: String,
    pub is_symlink: bool,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for StoredContentFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredContentFile")
            .field("side", &self.side)
            .field("file_id", &self.file_id)
            .field("package_path", &self.package_path)
            .field("is_symlink", &self.is_symlink)
            .field(
                "bytes",
                &format_args!("<{} bytes redacted>", self.bytes.len()),
            )
            .finish()
    }
}

/// Immutable raw files and cohort membership for one example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredExampleContent {
    pub example_id: String,
    pub left_cohort_id: String,
    pub right_cohort_id: String,
    pub files: Vec<StoredContentFile>,
}

/// In-memory reference implementation for B's evaluation workspace.
///
/// This is an offline test/evaluation adapter, not a production content store.
/// It keeps raw bytes immutable after construction and appends one pseudonymous
/// log entry for every resolution attempt, including denials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InMemoryAuthorizedContentResolver {
    examples: Vec<StoredExampleContent>,
    access_log: Vec<ContentAccessLogEntry>,
    revoked_examples: BTreeSet<String>,
    retention_context: Option<(String, String)>,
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
    /// The caller is responsible for holding the bytes in an approved,
    /// access-controlled B workspace. The constructor validates structural
    /// uniqueness but does not verify hashes until a resolution request is
    /// checked against its expected digest.
    pub fn new(examples: Vec<StoredExampleContent>) -> Result<Self, DatasetError> {
        let mut example_ids: BTreeSet<&str> = BTreeSet::new();
        for example in &examples {
            require_present(&example.example_id, "missing_example_id")?;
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
            revoked_examples: BTreeSet::new(),
            retention_context: None,
        })
    }

    /// Record the approved retention expiry and the date used for deterministic
    /// expiry comparison. Until set, resolution is denied closed.
    pub fn set_retention_context(
        &mut self,
        approved_retention_expiry: &str,
        as_of_date: &str,
    ) -> Result<(), DatasetError> {
        if parse_iso_date(approved_retention_expiry).is_none() {
            return Err(DatasetError::InvalidInput("invalid_retention_expiry"));
        }
        if parse_iso_date(as_of_date).is_none() {
            return Err(DatasetError::InvalidInput("invalid_as_of_date"));
        }
        self.retention_context =
            Some((approved_retention_expiry.to_owned(), as_of_date.to_owned()));
        Ok(())
    }

    /// Revoke future access to one example (for example after a withdrawal).
    /// Existing log entries are retained as the audit record.
    pub fn revoke_example(&mut self, example_id: &str) {
        self.revoked_examples.insert(example_id.to_owned());
    }
}

fn expected_hash_is_valid(request: &ContentRequest) -> bool {
    is_sha256_hex(&request.expected_content_sha256)
}

fn resolve_inner(
    examples: &[StoredExampleContent],
    authorization: &IngestionAuthorization,
    request: &ContentRequest,
    revoked_examples: &BTreeSet<String>,
    retention_context: &Option<(String, String)>,
) -> Result<ResolvedContent, DatasetError> {
    validate_authorization(authorization)?;
    let (retention_expiry, as_of_date) = retention_context
        .as_ref()
        .ok_or(DatasetError::InvalidInput("retention_not_approved"))?;
    let expiry = parse_iso_date(retention_expiry)
        .ok_or(DatasetError::InvalidInput("invalid_retention_expiry"))?;
    let today =
        parse_iso_date(as_of_date).ok_or(DatasetError::InvalidInput("invalid_as_of_date"))?;
    if today >= expiry {
        return Err(DatasetError::InvalidInput("retention_expired"));
    }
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
    if revoked_examples.contains(&example.example_id) {
        return Err(DatasetError::InvalidInput("access_revoked"));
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
    if example.left_cohort_id != example.right_cohort_id && !authorization.cross_cohort_authorized {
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
        authorization_id: authorization.authorization_id.clone(),
        example_id: example.example_id.clone(),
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
        authorization: &IngestionAuthorization,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError> {
        let outcome = resolve_inner(
            &self.examples,
            authorization,
            request,
            &self.revoked_examples,
            &self.retention_context,
        );
        let (decision, reason_code) = match &outcome {
            Ok(_) => (AccessDecision::Allowed, "allowed"),
            Err(error) => (AccessDecision::Denied, denial_reason(error)),
        };
        self.access_log.push(ContentAccessLogEntry {
            authorization_id: authorization.authorization_id.clone(),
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
