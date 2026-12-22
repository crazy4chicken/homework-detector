//! Authorized immutable-content resolver port and an in-memory reference adapter.
//!
//! The resolver is a B-controlled evaluation-workspace component. It is not
//! part of the model-development handoff and it must never log raw content.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::adapter::validate_package_for_projection;
use crate::reader::DecodedPackage;
use crate::sha256::sha256_hex;
use crate::validation::{require_present, validate_scope};
use crate::{
    DatasetError, DatasetScope, PackageKind, PackageProjectionMode, PackageSubmission, Side,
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

/// Verified bytes/excerpt with its provenance. Raw bytes are intentionally not
/// shown by `Debug` so accidental diagnostic logging cannot echo content.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedContent {
    pub bytes: Vec<u8>,
    pub scope_id: String,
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
            .field("scope_id", &self.scope_id)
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
    pub scope_id: String,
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
        authorization: &DatasetScope,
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
    /// Assignment this example belongs to. A resolver scope must name the
    /// same assignment before any content can be read.
    pub assignment_id: String,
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
    verified_package: Option<VerifiedPackageResolver>,
}

/// Provenance of a resolver constructed from verified canonical package
/// bytes. The raw content bytes live only in `examples` and are never logged.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VerifiedPackageResolver {
    package_id: String,
    package_version: String,
    package_sha256: String,
    package_kind: PackageKind,
    mode: PackageProjectionMode,
    scope: DatasetScope,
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
            revoked_examples: BTreeSet::new(),
            verified_package: None,
        })
    }

    /// Construct a resolver only from exact canonical package bytes that pass
    /// the full independent package reader gate, including digests, typed
    /// cross-validation, original-file hash/length/UTF-8 checks, and
    /// content-only near-duplicate verification.
    ///
    /// The caller mode must match the package kind: a full package is used
    /// for B-controlled evaluation over its validated included splits; a
    /// development subset is used only for development/calibration access.
    /// No fallback package or other content source is consulted.
    pub fn from_package_files(
        files: &BTreeMap<String, Vec<u8>>,
        mode: PackageProjectionMode,
    ) -> Result<Self, DatasetError> {
        let decoded = crate::decode_package_files(files)?;
        validate_package_for_projection(&decoded, mode)?;
        Self::from_validated_package(files, &decoded, mode)
    }

    /// Internal construction from raw package files already decoded and
    /// validated by `decode_package_files` in the same call chain.
    pub(crate) fn from_validated_package(
        files: &BTreeMap<String, Vec<u8>>,
        decoded: &DecodedPackage,
        mode: PackageProjectionMode,
    ) -> Result<Self, DatasetError> {
        let manifest = &decoded.manifest;
        let originals: BTreeMap<String, Vec<u8>> = files
            .iter()
            .filter(|(path, _)| !crate::package::RESERVED_ROOT_ARTIFACTS.contains(&path.as_str()))
            .map(|(path, bytes)| (path.clone(), bytes.clone()))
            .collect();
        let summary = manifest.validate_contents(&originals)?;
        if !summary.oversized_file_ids.is_empty() {
            return Err(DatasetError::InvalidInput("per_file_size_limit_exceeded"));
        }
        let submissions: BTreeMap<&str, &PackageSubmission> = manifest
            .submissions
            .iter()
            .map(|submission| (submission.submission_id.as_str(), submission))
            .collect();
        let mut examples = Vec::with_capacity(decoded.exchange.examples.len());
        for row in &decoded.exchange.examples {
            if mode == PackageProjectionMode::DevelopmentOnly && row.split == crate::Split::Test {
                return Err(DatasetError::InvalidInput(
                    "test_rows_not_allowed_in_development_projection",
                ));
            }
            let left = submissions
                .get(row.left_id.as_str())
                .copied()
                .ok_or(DatasetError::InvalidInput("unknown_content_submission"))?;
            let right = submissions
                .get(row.right_id.as_str())
                .copied()
                .ok_or(DatasetError::InvalidInput("unknown_content_submission"))?;
            for submission in [left, right] {
                if submission.assignment_id != manifest.scope.assignment_id {
                    return Err(DatasetError::Unauthorized);
                }
            }
            let mut files = Vec::new();
            for side in [Side::Left, Side::Right] {
                let expected_submission = match side {
                    Side::Left => left,
                    Side::Right => right,
                };
                for entry in decoded
                    .content_manifest
                    .entries
                    .iter()
                    .filter(|entry| entry.example_id == row.example_id && entry.side == side)
                {
                    let file_reference = expected_submission
                        .files
                        .iter()
                        .find(|file| file.file_id == entry.file_id)
                        .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
                    if entry.cohort_id != expected_submission.cohort_id {
                        return Err(DatasetError::InvalidInput("content_cohort_mismatch"));
                    }
                    if entry.content_sha256 != file_reference.content_sha256
                        || entry.byte_length != file_reference.byte_length
                    {
                        return Err(DatasetError::InvalidInput("content_descriptor_mismatch"));
                    }
                    let bytes = originals
                        .get(&file_reference.path)
                        .ok_or(DatasetError::InvalidInput("missing_package_file"))?;
                    file_reference.validate_bytes(bytes)?;
                    if sha256_hex(bytes) != entry.content_sha256 {
                        return Err(DatasetError::InvalidInput("content_hash_mismatch"));
                    }
                    files.push(StoredContentFile {
                        side,
                        file_id: entry.file_id.clone(),
                        package_path: file_reference.path.clone(),
                        is_symlink: false,
                        bytes: bytes.clone(),
                    });
                }
            }
            for side in [Side::Left, Side::Right] {
                if !files.iter().any(|file| file.side == side) {
                    return Err(DatasetError::InvalidInput("missing_side_content_reference"));
                }
            }
            examples.push(StoredExampleContent {
                example_id: row.example_id.clone(),
                assignment_id: manifest.scope.assignment_id.clone(),
                left_cohort_id: left.cohort_id.clone(),
                right_cohort_id: right.cohort_id.clone(),
                files,
            });
        }
        let resolver = Self {
            examples,
            access_log: Vec::new(),
            revoked_examples: BTreeSet::new(),
            verified_package: Some(VerifiedPackageResolver {
                package_id: manifest.package_id.clone(),
                package_version: manifest.package_version.clone(),
                package_sha256: decoded.digests.package_sha256.clone(),
                package_kind: manifest.package_kind,
                mode,
                scope: manifest.scope.clone(),
            }),
        };
        resolver.verify_internal_consistency()?;
        Ok(resolver)
    }

    /// The verified package identity bound to this resolver, when it was
    /// constructed from canonical package bytes.
    pub fn verified_package_identity(&self) -> Option<(&str, &str, &str)> {
        self.verified_package.as_ref().map(|package| {
            (
                package.package_id.as_str(),
                package.package_version.as_str(),
                package.package_sha256.as_str(),
            )
        })
    }

    fn verify_internal_consistency(&self) -> Result<(), DatasetError> {
        let Some(package) = &self.verified_package else {
            return Ok(());
        };
        validate_scope(&package.scope)?;
        if package.mode == PackageProjectionMode::DevelopmentOnly
            && package.package_kind != PackageKind::DevelopmentSubset
        {
            return Err(DatasetError::InvalidInput(
                "development_only_requires_development_subset",
            ));
        }
        if package.mode == PackageProjectionMode::FullEvaluation
            && package.package_kind != PackageKind::Full
        {
            return Err(DatasetError::InvalidInput(
                "full_evaluation_requires_full_package",
            ));
        }
        let mut ids = BTreeSet::new();
        for example in &self.examples {
            if !ids.insert(example.example_id.as_str()) {
                return Err(DatasetError::InvalidInput("duplicate_example_id"));
            }
        }
        Ok(())
    }

    /// Revoke future access to one example (for example after a withdrawal).
    /// Existing log entries are retained as the audit record.
    pub fn revoke_example(&mut self, example_id: &str) {
        self.revoked_examples.insert(example_id.to_owned());
    }
}

fn expected_hash_is_valid(request: &ContentRequest) -> bool {
    crate::validation::is_lower_sha256_hex(&request.expected_content_sha256)
}

fn resolve_inner(
    examples: &[StoredExampleContent],
    authorization: &DatasetScope,
    request: &ContentRequest,
    revoked_examples: &BTreeSet<String>,
    verified_package: Option<&VerifiedPackageResolver>,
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
    if let Some(package) = verified_package {
        if !active_scope_covers_package(authorization, &package.scope) {
            return Err(DatasetError::Unauthorized);
        }
        if package.mode == PackageProjectionMode::DevelopmentOnly
            && package.package_kind != PackageKind::DevelopmentSubset
        {
            return Err(DatasetError::InvalidInput(
                "development_only_requires_development_subset",
            ));
        }
        if package.mode == PackageProjectionMode::FullEvaluation
            && package.package_kind != PackageKind::Full
        {
            return Err(DatasetError::InvalidInput(
                "full_evaluation_requires_full_package",
            ));
        }
    }
    if example.assignment_id != authorization.assignment_id {
        return Err(DatasetError::Unauthorized);
    }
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
        scope_id: authorization.scope_id.clone(),
        example_id: example.example_id.clone(),
        side: file.side,
        file_id: file.file_id.clone(),
        content_sha256: actual_sha256,
        start_byte,
        end_byte,
    })
}

/// An active caller scope covers a verified package when it targets the same
/// assignment, authorizes every package cohort, and authorizes cross-cohort
/// pairs whenever the package scope itself does.
fn active_scope_covers_package(active: &DatasetScope, package: &DatasetScope) -> bool {
    if active.assignment_id != package.assignment_id {
        return false;
    }
    if package.cross_cohort_authorized && !active.cross_cohort_authorized {
        return false;
    }
    let active_cohorts: BTreeSet<&str> = active.cohort_ids.iter().map(String::as_str).collect();
    package
        .cohort_ids
        .iter()
        .all(|cohort| active_cohorts.contains(cohort.as_str()))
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
        let outcome = resolve_inner(
            &self.examples,
            authorization,
            request,
            &self.revoked_examples,
            self.verified_package.as_ref(),
        );
        let (decision, reason_code) = match &outcome {
            Ok(_) => (AccessDecision::Allowed, "allowed"),
            Err(error) => (AccessDecision::Denied, denial_reason(error)),
        };
        self.access_log.push(ContentAccessLogEntry {
            scope_id: authorization.scope_id.clone(),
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
