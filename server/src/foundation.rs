use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

/// SQLite application id identifying databases owned by this server.
const APPLICATION_ID: i32 = 0x4857_4453;
/// Schema version stored in SQLite's user_version header field.
///
/// Version 3 is the contract 0.3.0 diagnostic/failure-correlation schema.
/// Earlier versions (including version 2 and the superseded version 1 token
/// scaffold) are incompatible and are rejected without migration, truncation,
/// or modification.
pub(crate) const SCHEMA_VERSION: i32 = 3;

/// Number of random bytes rendered into the first-startup bootstrap password.
const BOOTSTRAP_SECRET_BYTES: usize = 32;
/// How long a fresh-database initializer waits for a concurrent initializer,
/// or for recovery of provably owned first-start artifacts to become possible.
const BOOTSTRAP_PUBLISH_WAIT: Duration = Duration::from_secs(2);
const BOOTSTRAP_POLL_INTERVAL: Duration = Duration::from_millis(10);

const BOOTSTRAP_OWNER_HEADER: &str = "homework-server-bootstrap-owner/1";
const BOOTSTRAP_OWNER_SUFFIX: &str = ".bootstrap.owner";
const BOOTSTRAP_TEMP_PREFIX: &str = ".homework-server-bootstrap-";
const SQLITE_SIDECAR_SUFFIXES: [&str; 3] = ["-journal", "-wal", "-shm"];

const AUDIT_AND_OWNERSHIP_SCHEMA: &str = "
CREATE TABLE audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event TEXT NOT NULL,
    request_id TEXT NOT NULL,
    principal_id TEXT,
    run_id TEXT,
    at INTEGER NOT NULL,
    error_code TEXT,
    stage TEXT,
    cause TEXT,
    invariant TEXT,
    pair_id TEXT,
    review_id TEXT,
    disposition TEXT,
    rationale TEXT,
    supporting_evidence_ids TEXT,
    definition_version TEXT,
    CHECK (
        (error_code IS NULL AND stage IS NULL AND cause IS NULL AND invariant IS NULL)
        OR
        (error_code IS NOT NULL
            AND stage IS NOT NULL
            AND cause IS NOT NULL
            AND error_code = 'core_output_invalid'
            AND stage = 'core_output_validation'
            AND cause = 'core_output_invariant_failed'
            AND invariant IS NOT NULL
            AND invariant IN (
                'pair_identity', 'pair_orientation', 'duplicate_pair',
                'raw_similarity_invalid', 'cohort_relative_invalid',
                'risk_variant_invalid', 'fully_explained_invalid',
                'evidence_span_bounds', 'evidence_span_invalid',
                'evidence_hash_mismatch', 'evidence_length_mismatch',
                'evidence_location_invalid', 'evidence_uniqueness',
                'evidence_match_invalid', 'coverage_mismatch',
                'manifest_summary_invalid', 'exclusion_invalid',
                'version_incomplete', 'ordering_invalid', 'model_output_invalid',
                'payload_invariant_invalid'
            ))
        OR
        (error_code IS NOT NULL
            AND stage IS NOT NULL
            AND cause IS NOT NULL
            AND error_code = 'internal_error'
            AND invariant IS NULL
            AND (
                (stage = 'configuration' AND cause = 'invalid_configuration')
                OR (stage = 'persistence' AND cause = 'storage_unavailable')
                OR (stage = 'persistence' AND cause = 'storage_corrupt')
                OR (stage = 'persistence' AND cause = 'transaction_failed')
                OR (stage = 'queue' AND cause = 'queue_io_failed')
                OR (stage = 'execution' AND cause = 'worker_interrupted')
                OR (stage = 'core_execution' AND cause = 'core_execution_failed')
                OR (stage = 'response_projection' AND cause = 'evidence_verification_failed')
                OR (stage = 'response_projection' AND cause = 'serialization_failed')
                OR (stage = 'server' AND cause = 'unexpected_failure')
            ))
    )
);
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
CREATE TRIGGER audit_no_replace BEFORE INSERT ON audit
WHEN NEW.id IS NOT NULL AND EXISTS (SELECT 1 FROM audit WHERE id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'audit is append-only');
END;
CREATE TABLE bootstrap_ownership (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    file_sha256 TEXT NOT NULL CHECK (length(file_sha256) = 64 AND file_sha256 NOT GLOB '*[^0-9a-f]*'),
    file_length INTEGER NOT NULL CHECK (file_length > 0),
    file_device INTEGER,
    file_inode INTEGER,
    cleanup_pending INTEGER NOT NULL DEFAULT 0 CHECK (cleanup_pending IN (0, 1)),
    CHECK ((file_device IS NULL AND file_inode IS NULL) OR (file_device IS NOT NULL AND file_inode IS NOT NULL))
);
";

/// Shared storage handle for the trusted local server database.
pub struct Store {
    pub(crate) conn: Connection,
    /// Adjacent `<db>.bootstrap` credential path for file-backed databases.
    /// `None` for `:memory:` stores, which never own a bootstrap file.
    pub(crate) bootstrap_path: Option<PathBuf>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInput,
    Storage,
    InternalError,
    CoreOutputInvalid,
    Denied(crate::policy::Rejection),
    Detection(crate::dto::ErrorDetail),
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Error::Storage
    }
}

/// Classify a raw SQLite failure for synchronous detection diagnostics.
///
/// Corruption is nonretryable; every other SQLite error is treated as transient
/// storage unavailability unless the caller knows it occurred at a transaction
/// boundary and maps it to `transaction_failed` explicitly.
pub(crate) fn classify_storage_error(error: &rusqlite::Error) -> crate::dto::DiagnosticCause {
    use crate::dto::DiagnosticCause;
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
            DiagnosticCause::StorageCorrupt
        }
        _ => DiagnosticCause::StorageUnavailable,
    }
}

/// Content-free, single-line operational failure record used when the database
/// audit row cannot be written. Values are allowlisted failure identifiers and
/// server-assigned or stored correlation IDs only.
pub(crate) fn operational_failure_line(
    event: &str,
    request_id: &str,
    code: &str,
    stage: &str,
    cause: &str,
    invariant: Option<&str>,
    retryable: bool,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> String {
    format!(
        "operational_log event={} request_id={} code={} stage={} cause={} invariant={} retryable={} run_id={} pair_id={}",
        sanitize_log_field(event),
        sanitize_log_field(request_id),
        sanitize_log_field(code),
        sanitize_log_field(stage),
        sanitize_log_field(cause),
        invariant.map(sanitize_log_field).unwrap_or_else(|| "-".to_owned()),
        retryable,
        run_id.map(sanitize_log_field).unwrap_or_else(|| "-".to_owned()),
        pair_id.map(sanitize_log_field).unwrap_or_else(|| "-".to_owned()),
    )
}

fn sanitize_log_field(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                '?'
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    static OPERATIONAL_LOG_CAPTURE: std::cell::RefCell<Vec<String>> =
        std::cell::RefCell::new(Vec::new());
}

pub(crate) fn emit_operational_failure(line: &str) {
    #[cfg(test)]
    OPERATIONAL_LOG_CAPTURE.with(|capture| capture.borrow_mut().push(line.to_owned()));
    eprintln!("{line}");
}

#[cfg(test)]
pub(crate) fn take_operational_logs() -> Vec<String> {
    OPERATIONAL_LOG_CAPTURE.with(|capture| std::mem::take(&mut *capture.borrow_mut()))
}

fn current_time_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

/// Local runtime paths adjacent to `db` that must never overlap a served web
/// directory or be exposed as static assets: the database, its SQLite
/// sidecars, the exclusive bootstrap credential file, and the transient
/// bootstrap ownership sidecar. Pending cleanup itself is recorded inside the
/// database (`bootstrap_ownership.cleanup_pending`), not in a separate file.
pub fn protected_paths(db: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(1 + SQLITE_SIDECAR_SUFFIXES.len() + 2);
    paths.push(db.to_path_buf());
    for suffix in SQLITE_SIDECAR_SUFFIXES {
        paths.push(append_suffix(db, suffix));
    }
    paths.push(adjacent_bootstrap_path(db));
    paths.push(ownership_sidecar_path(db));
    paths
}

impl Store {
    /// Create a new database with the full schema, or open an existing database
    /// only when it already carries this server's identity, schema, and
    /// recorded first-start ownership.
    ///
    /// `:memory:` creates a schema-only in-memory database for tests; test
    /// accounts are created through the trusted local actor, never through a
    /// bootstrap file. A new file-backed database is provisioned with one
    /// bootstrap administrator whose high-entropy password is written
    /// exclusively to the adjacent `<db>.bootstrap` file (mode 0600). The raw
    /// credential file identity/content digest is recorded in the same
    /// bootstrap transaction as the administrator, without storing plaintext.
    /// Existing databases are never migrated, reset, or re-provisioned.
    pub fn create(path: &Path) -> Result<Self, Error> {
        if path == Path::new(":memory:") {
            let mut conn = open_connection(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            bootstrap_database(&mut conn, None)?;
            return Ok(Self {
                conn,
                bootstrap_path: None,
            });
        }

        match std::fs::symlink_metadata(path) {
            Ok(_) => open_existing_store(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                create_fresh_disk(path, &adjacent_bootstrap_path(path))
            }
            Err(_) => Err(Error::Storage),
        }
    }

    /// Open an existing database without creating, migrating, or otherwise
    /// modifying its schema. The database must carry this server's identity,
    /// required schema, and recorded bootstrap ownership. Pending bootstrap
    /// cleanup is retried best-effort before returning.
    pub fn open(path: &Path) -> Result<Self, Error> {
        if path == Path::new(":memory:") {
            return Err(Error::Storage);
        }
        open_existing_store(path)
    }

    /// Best-effort physical cleanup of the original bootstrap credential file
    /// after the account mutation transaction has committed.
    ///
    /// Never returns an error: the account change is already committed. Only
    /// the original file matching the recorded creation identity/content is
    /// ever removed; a same-name replacement is left untouched, and failed or
    /// unverified cleanup remains pending for startup retry.
    pub(crate) fn cleanup_bootstrap_file_best_effort(&mut self) {
        let _ = self.cleanup_bootstrap_pending();
    }

    fn startup_bootstrap_maintenance(&mut self) {
        let Some(bootstrap_path) = self.bootstrap_path.clone() else {
            return;
        };
        let _ = self.cleanup_bootstrap_pending();
        let owner_path = append_suffix(&bootstrap_path, ".owner");
        let owner_is_file = std::fs::symlink_metadata(&owner_path)
            .map(|metadata| metadata.is_file())
            .unwrap_or(false);
        if !owner_is_file {
            return;
        }
        if let (Ok(ownership), Ok(bytes)) = (
            load_bootstrap_ownership(&self.conn),
            std::fs::read(&owner_path),
        ) {
            if let Ok(parsed) = parse_owner_sidecar(&bytes) {
                if parsed.identity == ownership.identity {
                    let _ = remove_if_contents_match(&owner_path, &bytes);
                    let temp_path = parent_dir(&bootstrap_path).join(&parsed.temp_name);
                    if matches!(
                        verify_bootstrap_file(&temp_path, &ownership.identity),
                        BootstrapFileState::Matches { .. }
                    ) {
                        let _ = std::fs::remove_file(&temp_path);
                    }
                }
            }
        }
    }

    fn cleanup_bootstrap_pending(&mut self) -> Result<(), Error> {
        let ownership = load_bootstrap_ownership(&self.conn)?;
        if !ownership.cleanup_pending {
            return Ok(());
        }
        let Some(bootstrap_path) = self.bootstrap_path.clone() else {
            return Ok(());
        };
        match verify_bootstrap_file(&bootstrap_path, &ownership.identity) {
            BootstrapFileState::Absent => clear_bootstrap_cleanup_pending(&mut self.conn),
            BootstrapFileState::Matches { .. } => {
                // Re-verify immediately before unlinking so a same-name
                // replacement is never deleted.
                match verify_bootstrap_file(&bootstrap_path, &ownership.identity) {
                    BootstrapFileState::Matches { .. } => {}
                    BootstrapFileState::Absent => {
                        return clear_bootstrap_cleanup_pending(&mut self.conn);
                    }
                    BootstrapFileState::Mismatch | BootstrapFileState::IoError => {
                        return Ok(());
                    }
                }
                match std::fs::remove_file(&bootstrap_path) {
                    Ok(()) => clear_bootstrap_cleanup_pending(&mut self.conn),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        clear_bootstrap_cleanup_pending(&mut self.conn)
                    }
                    Err(_) => Ok(()),
                }
            }
            BootstrapFileState::Mismatch | BootstrapFileState::IoError => Ok(()),
        }
    }

    /// Project a synchronous detection `500` failure as a typed
    /// [`Error::Detection`], auditing it once in its own transaction after the
    /// caller has rolled back any failed work. `actor` is the resolved
    /// authenticated account `user_id` when known and is preserved as the
    /// audit `principal_id`.
    ///
    /// If the audit row cannot be written, a content-free operational log entry
    /// carrying only the error identifier, allowlisted diagnostic values, and
    /// known correlation identifiers is emitted instead; the returned error is
    /// still correlated through `error.request_id` and never claims an audit
    /// row persisted.
    pub(crate) fn detection_failure(
        &self,
        request_id: &str,
        actor: Option<&str>,
        diagnostic: crate::dto::ErrorDiagnostic,
    ) -> Error {
        use crate::dto::{Code, ErrorDetail, Id};
        let code = diagnostic.code();
        let message = if code == "core_output_invalid" {
            crate::queue::FAILURE_CORE_OUTPUT_MESSAGE
        } else {
            crate::queue::FAILURE_INTERNAL_MESSAGE
        };
        let detail = ErrorDetail {
            code: Code(code.to_owned()),
            message: message.to_owned(),
            request_id: Id(request_id.to_owned()),
            field_errors: None,
            diagnostic: Some(diagnostic.clone()),
        };
        let event = if diagnostic.cause == crate::dto::DiagnosticCause::EvidenceVerificationFailed {
            "evidence_verification_failed"
        } else {
            "detection_failed"
        };
        if self
            .audit_detection_failure(event, request_id, actor, &diagnostic)
            .is_err()
        {
            let line = operational_failure_line(
                event,
                request_id,
                code,
                diagnostic.stage.as_str(),
                diagnostic.cause.as_str(),
                diagnostic.invariant.map(|invariant| invariant.as_str()),
                diagnostic.retryable,
                diagnostic.run_id.as_deref(),
                diagnostic.pair_id.as_deref(),
            );
            emit_operational_failure(&line);
        }
        Error::Detection(detail)
    }

    /// Server-assigned opaque failure correlation identifier for synchronous
    /// detection failures that have not persisted a run failure row.
    pub(crate) fn new_failure_request_id(&self) -> Result<String, Error> {
        Ok(crate::queue::new_request_id())
    }

    fn audit_detection_failure(
        &self,
        event: &'static str,
        request_id: &str,
        actor: Option<&str>,
        diagnostic: &crate::dto::ErrorDiagnostic,
    ) -> Result<(), Error> {
        let principal = actor.filter(|value| !value.is_empty());
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO audit \
             (event, request_id, principal_id, run_id, at, error_code, stage, cause, invariant, pair_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                event,
                request_id,
                principal,
                diagnostic.run_id.as_deref(),
                current_time_millis(),
                diagnostic.code(),
                diagnostic.stage.as_str(),
                diagnostic.cause.as_str(),
                diagnostic.invariant.map(|invariant| invariant.as_str()),
                diagnostic.pair_id.as_deref(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Record a pending cleanup task inside the caller's account-mutation
/// transaction when the bootstrap administrator's password changes/resets or
/// the account is physically deleted.
pub(crate) fn mark_bootstrap_cleanup(tx: &Transaction<'_>) -> Result<(), Error> {
    let changed = tx.execute(
        "UPDATE bootstrap_ownership SET cleanup_pending = 1 WHERE singleton = 1",
        [],
    )?;
    if changed != 1 {
        return Err(Error::Storage);
    }
    Ok(())
}

static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
struct BootstrapFileIdentity {
    sha256: String,
    length: u64,
    device: Option<i64>,
    inode: Option<i64>,
}

struct BootstrapOwnership {
    identity: BootstrapFileIdentity,
    cleanup_pending: bool,
}

struct OwnerSidecar {
    identity: BootstrapFileIdentity,
    temp_name: String,
}

enum BootstrapFileState {
    Matches { contents: Vec<u8> },
    Absent,
    Mismatch,
    IoError,
}

enum ExclusiveCreate {
    Created,
    AlreadyExists,
}

/// Owns a file created by this process and removes it on drop only when its
/// contents still match the exact bytes written here.
struct OwnedFile {
    path: PathBuf,
    expected: Vec<u8>,
}

impl OwnedFile {
    fn new(path: PathBuf, expected: Vec<u8>) -> Self {
        Self { path, expected }
    }
}

impl Drop for OwnedFile {
    fn drop(&mut self) {
        let _ = remove_if_contents_match(&self.path, &self.expected);
    }
}

/// Owns a unique staging path so cleanup only ever removes the staging file
/// created by this process, never the published target.
struct StagingFile {
    path: PathBuf,
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn adjacent_bootstrap_path(db_path: &Path) -> PathBuf {
    append_suffix(db_path, ".bootstrap")
}

fn ownership_sidecar_path(db_path: &Path) -> PathBuf {
    append_suffix(db_path, BOOTSTRAP_OWNER_SUFFIX)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn path_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn sqlite_sidecar_exists(db_path: &Path) -> bool {
    for suffix in SQLITE_SIDECAR_SUFFIXES {
        match std::fs::symlink_metadata(append_suffix(db_path, suffix)) {
            Ok(_) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return true,
        }
    }
    false
}

fn generate_bootstrap_password() -> Result<String, Error> {
    let mut bytes = [0u8; BOOTSTRAP_SECRET_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| Error::Storage)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut password = String::with_capacity(BOOTSTRAP_SECRET_BYTES * 2);
    for byte in bytes {
        password.push(char::from(HEX[usize::from(byte >> 4)]));
        password.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Ok(password)
}

fn is_lower_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(unix)]
fn file_metadata_identity(metadata: &std::fs::Metadata) -> (Option<i64>, Option<i64>) {
    use std::os::unix::fs::MetadataExt;
    (
        i64::try_from(metadata.dev()).ok(),
        i64::try_from(metadata.ino()).ok(),
    )
}

#[cfg(not(unix))]
fn file_metadata_identity(_metadata: &std::fs::Metadata) -> (Option<i64>, Option<i64>) {
    (None, None)
}

fn encode_owner_sidecar(identity: &BootstrapFileIdentity, temp_name: &str) -> Vec<u8> {
    let device = identity
        .device
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_owned());
    let inode = identity
        .inode
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_owned());
    format!(
        "{BOOTSTRAP_OWNER_HEADER}\nsha256={}\nlength={}\ndevice={device}\ninode={inode}\ntemp={temp_name}\n",
        identity.sha256, identity.length
    )
    .into_bytes()
}

fn valid_temp_name(name: &str) -> bool {
    name.starts_with(BOOTSTRAP_TEMP_PREFIX)
        && name.len() > BOOTSTRAP_TEMP_PREFIX.len()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn parse_optional_i64(value: &str) -> Result<Option<i64>, Error> {
    if value == "-" {
        Ok(None)
    } else {
        value.parse::<i64>().map(Some).map_err(|_| Error::Storage)
    }
}

fn parse_owner_sidecar(bytes: &[u8]) -> Result<OwnerSidecar, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Storage)?;
    let mut lines = text.lines();
    if lines.next() != Some(BOOTSTRAP_OWNER_HEADER) {
        return Err(Error::Storage);
    }
    let mut sha256: Option<String> = None;
    let mut length: Option<u64> = None;
    let mut device: Option<Option<i64>> = None;
    let mut inode: Option<Option<i64>> = None;
    let mut temp_name: Option<String> = None;
    for line in lines {
        let (key, value) = line.split_once('=').ok_or(Error::Storage)?;
        match key {
            "sha256" => {
                if sha256.is_some() || !is_lower_hex_64(value) {
                    return Err(Error::Storage);
                }
                sha256 = Some(value.to_owned());
            }
            "length" => {
                if length.is_some() {
                    return Err(Error::Storage);
                }
                let parsed = value.parse::<u64>().map_err(|_| Error::Storage)?;
                if parsed == 0 {
                    return Err(Error::Storage);
                }
                length = Some(parsed);
            }
            "device" => {
                if device.is_some() {
                    return Err(Error::Storage);
                }
                device = Some(parse_optional_i64(value)?);
            }
            "inode" => {
                if inode.is_some() {
                    return Err(Error::Storage);
                }
                inode = Some(parse_optional_i64(value)?);
            }
            "temp" => {
                if temp_name.is_some() || !valid_temp_name(value) {
                    return Err(Error::Storage);
                }
                temp_name = Some(value.to_owned());
            }
            _ => return Err(Error::Storage),
        }
    }
    let sha256 = sha256.ok_or(Error::Storage)?;
    let length = length.ok_or(Error::Storage)?;
    let device = device.ok_or(Error::Storage)?;
    let inode = inode.ok_or(Error::Storage)?;
    if device.is_none() != inode.is_none() {
        return Err(Error::Storage);
    }
    Ok(OwnerSidecar {
        identity: BootstrapFileIdentity {
            sha256,
            length,
            device,
            inode,
        },
        temp_name: temp_name.ok_or(Error::Storage)?,
    })
}

fn verify_bootstrap_file(path: &Path, identity: &BootstrapFileIdentity) -> BootstrapFileState {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return BootstrapFileState::Absent;
        }
        Err(_) => return BootstrapFileState::IoError,
    };
    if !metadata.is_file() || metadata.len() != identity.length {
        return BootstrapFileState::Mismatch;
    }
    let (device, inode) = file_metadata_identity(&metadata);
    if device != identity.device || inode != identity.inode {
        return BootstrapFileState::Mismatch;
    }
    let contents = match std::fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return BootstrapFileState::Absent;
        }
        Err(_) => return BootstrapFileState::IoError,
    };
    if contents.len() as u64 != identity.length || sha256_hex(&contents) != identity.sha256 {
        return BootstrapFileState::Mismatch;
    }
    BootstrapFileState::Matches { contents }
}

fn remove_if_contents_match(path: &Path, expected: &[u8]) -> Result<(), Error> {
    match std::fs::read(path) {
        Ok(contents) if contents == expected => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Error::Storage),
        },
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Storage),
    }
}

fn create_exclusive_file(path: &Path, contents: &[u8]) -> Result<ExclusiveCreate, Error> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(ExclusiveCreate::AlreadyExists);
        }
        Err(_) => return Err(Error::Storage),
    };
    let result = (|| -> Result<(), Error> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(path, permissions).map_err(|_| Error::Storage)?;
        }
        file.write_all(contents).map_err(|_| Error::Storage)?;
        file.sync_all().map_err(|_| Error::Storage)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
        return Err(Error::Storage);
    }
    Ok(ExclusiveCreate::Created)
}

fn create_temp_bootstrap_file(
    parent: &Path,
    password: &str,
) -> Result<(OwnedFile, BootstrapFileIdentity, String), Error> {
    let expected = password.as_bytes();
    for _ in 0..64 {
        let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let name = format!("{BOOTSTRAP_TEMP_PREFIX}{}-{sequence}", std::process::id());
        let path = parent.join(&name);
        match create_exclusive_file(&path, expected)? {
            ExclusiveCreate::AlreadyExists => continue,
            ExclusiveCreate::Created => {
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(Error::Storage);
                    }
                };
                let stored = match std::fs::read(&path) {
                    Ok(stored) => stored,
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(Error::Storage);
                    }
                };
                if stored != expected {
                    let _ = std::fs::remove_file(&path);
                    return Err(Error::Storage);
                }
                let (device, inode) = file_metadata_identity(&metadata);
                let identity = BootstrapFileIdentity {
                    sha256: sha256_hex(&stored),
                    length: stored.len() as u64,
                    device,
                    inode,
                };
                let guard = OwnedFile::new(path, expected.to_vec());
                return Ok((guard, identity, name));
            }
        }
    }
    Err(Error::Storage)
}

fn remove_original_bootstrap_file(
    path: &Path,
    identity: &BootstrapFileIdentity,
) -> Result<(), Error> {
    match verify_bootstrap_file(path, identity) {
        BootstrapFileState::Matches { .. } => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Error::Storage),
        },
        BootstrapFileState::Absent => Ok(()),
        BootstrapFileState::Mismatch | BootstrapFileState::IoError => Ok(()),
    }
}

fn create_fresh_disk(path: &Path, bootstrap_path: &Path) -> Result<Store, Error> {
    let owner_path = ownership_sidecar_path(path);
    if sqlite_sidecar_exists(path) {
        return Err(Error::Storage);
    }
    if path_exists(&owner_path) || path_exists(bootstrap_path) {
        return recover_or_fail_fresh(path, bootstrap_path, &owner_path);
    }
    initialize_fresh(path, bootstrap_path, &owner_path)
}

fn initialize_fresh(path: &Path, bootstrap_path: &Path, owner_path: &Path) -> Result<Store, Error> {
    let password = generate_bootstrap_password()?;
    let parent = parent_dir(path);
    let (temp_guard, identity, temp_name) =
        create_temp_bootstrap_file(parent, &password)?;

    let (staging, mut conn) = match stage_database(path) {
        Ok(staged) => staged,
        Err(error) => {
            drop(temp_guard);
            return Err(error);
        }
    };
    if let Err(error) = bootstrap_database(&mut conn, Some((&password, &identity))) {
        drop(staging);
        drop(temp_guard);
        return Err(error);
    }
    drop(conn);

    let sidecar_bytes = encode_owner_sidecar(&identity, &temp_name);
    let sidecar_guard = match create_exclusive_file(owner_path, &sidecar_bytes)? {
        ExclusiveCreate::Created => OwnedFile::new(owner_path.to_path_buf(), sidecar_bytes),
        ExclusiveCreate::AlreadyExists => {
            drop(staging);
            drop(temp_guard);
            return recover_or_fail_fresh(path, bootstrap_path, owner_path);
        }
    };

    if path_exists(path) {
        drop(sidecar_guard);
        drop(staging);
        drop(temp_guard);
        return open_existing_store(path);
    }

    match std::fs::hard_link(&temp_guard.path, bootstrap_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            match verify_bootstrap_file(bootstrap_path, &identity) {
                BootstrapFileState::Matches { .. } => {}
                _ => {
                    drop(sidecar_guard);
                    drop(staging);
                    drop(temp_guard);
                    return if path_exists(path) {
                        open_existing_store(path)
                    } else {
                        Err(Error::Storage)
                    };
                }
            }
        }
        Err(_) => {
            drop(sidecar_guard);
            drop(staging);
            drop(temp_guard);
            return Err(Error::Storage);
        }
    }
    drop(temp_guard);

    match publish_staged(&staging, path) {
        Ok(true) => {
            drop(sidecar_guard);
            drop(staging);
            open_existing_store(path)
        }
        Ok(false) => {
            drop(staging);
            adopt_existing_after_race(path, bootstrap_path, Some(sidecar_guard), &identity)
        }
        Err(_) => {
            let _ = remove_original_bootstrap_file(bootstrap_path, &identity);
            drop(sidecar_guard);
            Err(Error::Storage)
        }
    }
}

fn adopt_existing_after_race(
    path: &Path,
    bootstrap_path: &Path,
    sidecar_guard: Option<OwnedFile>,
    identity: &BootstrapFileIdentity,
) -> Result<Store, Error> {
    match open_existing_store(path) {
        Ok(store) => {
            let matches = load_bootstrap_ownership(&store.conn)
                .map(|ownership| ownership.identity == *identity)
                .unwrap_or(false);
            if !matches {
                let _ = remove_original_bootstrap_file(bootstrap_path, identity);
            }
            drop(sidecar_guard);
            Ok(store)
        }
        Err(error) => {
            let _ = remove_original_bootstrap_file(bootstrap_path, identity);
            drop(sidecar_guard);
            Err(error)
        }
    }
}

fn recover_or_fail_fresh(
    path: &Path,
    bootstrap_path: &Path,
    owner_path: &Path,
) -> Result<Store, Error> {
    if path_exists(path) {
        return open_existing_store(path);
    }
    if sqlite_sidecar_exists(path) {
        return Err(Error::Storage);
    }
    match std::fs::symlink_metadata(owner_path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(Error::Storage),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return if path_exists(path) {
                open_existing_store(path)
            } else {
                Err(Error::Storage)
            };
        }
        Err(_) => return Err(Error::Storage),
    }
    let sidecar_bytes = std::fs::read(owner_path).map_err(|_| Error::Storage)?;
    let parsed = parse_owner_sidecar(&sidecar_bytes)?;
    let identity = parsed.identity;
    let temp_path = parent_dir(path).join(&parsed.temp_name);
    let deadline = Instant::now() + BOOTSTRAP_PUBLISH_WAIT;
    let matched_bootstrap: Option<Vec<u8>> = loop {
        if path_exists(path) {
            return open_existing_store(path);
        }
        if sqlite_sidecar_exists(path) {
            return Err(Error::Storage);
        }
        let current = match verify_bootstrap_file(bootstrap_path, &identity) {
            BootstrapFileState::Matches { contents } => Some(contents),
            BootstrapFileState::Absent => None,
            BootstrapFileState::Mismatch | BootstrapFileState::IoError => {
                return Err(Error::Storage);
            }
        };
        if current.is_none()
            && !matches!(
                verify_bootstrap_file(&temp_path, &identity),
                BootstrapFileState::Matches { .. }
            )
        {
            // An ownership sidecar without either a matching credential file
            // or its recorded temporary inode is not provably owned.
            return Err(Error::Storage);
        }
        if Instant::now() >= deadline {
            break current;
        }
        std::thread::sleep(BOOTSTRAP_POLL_INTERVAL);
    };

    if let Some(contents) = matched_bootstrap {
        return recover_owned_initialization(
            path,
            bootstrap_path,
            owner_path,
            &sidecar_bytes,
            &temp_path,
            &identity,
            &contents,
        );
    }

    match verify_bootstrap_file(&temp_path, &identity) {
        BootstrapFileState::Matches { .. } => match std::fs::hard_link(&temp_path, bootstrap_path) {
            Ok(()) => match verify_bootstrap_file(bootstrap_path, &identity) {
                BootstrapFileState::Matches { contents } => recover_owned_initialization(
                    path,
                    bootstrap_path,
                    owner_path,
                    &sidecar_bytes,
                    &temp_path,
                    &identity,
                    &contents,
                ),
                _ => {
                    let _ = std::fs::remove_file(bootstrap_path);
                    Err(Error::Storage)
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                match verify_bootstrap_file(bootstrap_path, &identity) {
                    BootstrapFileState::Matches { contents } => recover_owned_initialization(
                        path,
                        bootstrap_path,
                        owner_path,
                        &sidecar_bytes,
                        &temp_path,
                        &identity,
                        &contents,
                    ),
                    _ => Err(Error::Storage),
                }
            }
            Err(_) => Err(Error::Storage),
        },
        _ => Err(Error::Storage),
    }
}

fn recover_owned_initialization(
    path: &Path,
    bootstrap_path: &Path,
    owner_path: &Path,
    sidecar_bytes: &[u8],
    temp_path: &Path,
    identity: &BootstrapFileIdentity,
    password_contents: &[u8],
) -> Result<Store, Error> {
    if path_exists(path) {
        return open_existing_store(path);
    }
    if sqlite_sidecar_exists(path) {
        return Err(Error::Storage);
    }
    let password = std::str::from_utf8(password_contents).map_err(|_| Error::Storage)?;
    let (staging, mut conn) = stage_database(path)?;
    if let Err(error) = bootstrap_database(&mut conn, Some((password, identity))) {
        drop(staging);
        return Err(error);
    }
    drop(conn);

    match publish_staged(&staging, path) {
        Ok(true) => {
            let _ = remove_if_contents_match(owner_path, sidecar_bytes);
            if matches!(
                verify_bootstrap_file(temp_path, identity),
                BootstrapFileState::Matches { .. }
            ) {
                let _ = std::fs::remove_file(temp_path);
            }
            drop(staging);
            open_existing_store(path)
        }
        Ok(false) => {
            drop(staging);
            match open_existing_store(path) {
                Ok(store) => {
                    let matches = load_bootstrap_ownership(&store.conn)
                        .map(|ownership| ownership.identity == *identity)
                        .unwrap_or(false);
                    if matches {
                        let _ = remove_if_contents_match(owner_path, sidecar_bytes);
                        if matches!(
                            verify_bootstrap_file(temp_path, identity),
                            BootstrapFileState::Matches { .. }
                        ) {
                            let _ = std::fs::remove_file(temp_path);
                        }
                    } else {
                        let _ = remove_original_bootstrap_file(bootstrap_path, identity);
                        let _ = remove_if_contents_match(owner_path, sidecar_bytes);
                    }
                    Ok(store)
                }
                Err(error) => Err(error),
            }
        }
        Err(_) => Err(Error::Storage),
    }
}

fn stage_database(target: &Path) -> Result<(StagingFile, Connection), Error> {
    let parent = parent_dir(target);
    for _ in 0..64 {
        let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".homework-server-staging-{}-{sequence}",
            std::process::id()
        ));
        match create_exclusive_file(&path, &[])? {
            ExclusiveCreate::AlreadyExists => continue,
            ExclusiveCreate::Created => {
                let staging = StagingFile { path };
                let conn = open_connection(
                    &staging.path,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                return Ok((staging, conn));
            }
        }
    }
    Err(Error::Storage)
}

/// Publish the initialized staging file under `target` only if no path exists
/// there yet. Returns whether this staging file was published; an existing path
/// is left untouched for the caller to validate.
fn publish_staged(staging: &StagingFile, target: &Path) -> Result<bool, Error> {
    match std::fs::hard_link(&staging.path, target) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) => Err(Error::Storage),
    }
}

fn open_connection(path: &Path, flags: OpenFlags) -> Result<Connection, Error> {
    Ok(Connection::open_with_flags(path, flags)?)
}

fn open_existing_store(path: &Path) -> Result<Store, Error> {
    let conn = open_existing(path)?;
    let bootstrap_path = if path == Path::new(":memory:") {
        None
    } else {
        Some(adjacent_bootstrap_path(path))
    };
    let mut store = Store {
        conn,
        bootstrap_path,
    };
    store.startup_bootstrap_maintenance();
    Ok(store)
}

fn open_existing(path: &Path) -> Result<Connection, Error> {
    preflight_existing_file(path)?;
    // Deliberately excludes SQLITE_OPEN_CREATE and SQLITE_OPEN_URI so an
    // absent path fails and URI-looking filenames are ordinary paths.
    let conn = open_connection(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    validate_existing(&conn)?;
    Ok(conn)
}

/// Non-mutating preflight before any writable SQLite open.
///
/// Reads the fixed SQLite file header directly so an old, foreign, truncated,
/// or empty database is rejected before SQLite can acquire locks, recover a
/// hot journal, or otherwise modify the database or its sidecars. Only a file
/// whose header already carries this server's application ID and schema
/// version proceeds to the writable open and full schema/ownership validation.
fn preflight_existing_file(path: &Path) -> Result<(), Error> {
    const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
    const HEADER_BYTES: usize = 100;
    const USER_VERSION_OFFSET: usize = 60;
    const APPLICATION_ID_OFFSET: usize = 68;
    let mut file = std::fs::File::open(path).map_err(|_| Error::Storage)?;
    let mut header = [0u8; HEADER_BYTES];
    file.read_exact(&mut header).map_err(|_| Error::Storage)?;
    if &header[..SQLITE_HEADER.len()] != SQLITE_HEADER {
        return Err(Error::Storage);
    }
    let user_version = u32::from_be_bytes([
        header[USER_VERSION_OFFSET],
        header[USER_VERSION_OFFSET + 1],
        header[USER_VERSION_OFFSET + 2],
        header[USER_VERSION_OFFSET + 3],
    ]);
    let application_id = u32::from_be_bytes([
        header[APPLICATION_ID_OFFSET],
        header[APPLICATION_ID_OFFSET + 1],
        header[APPLICATION_ID_OFFSET + 2],
        header[APPLICATION_ID_OFFSET + 3],
    ]);
    if application_id != APPLICATION_ID as u32 || user_version != SCHEMA_VERSION as u32 {
        return Err(Error::Storage);
    }
    Ok(())
}

fn load_bootstrap_ownership(conn: &Connection) -> Result<BootstrapOwnership, Error> {
    let row: Option<(String, i64, Option<i64>, Option<i64>, i64)> = conn
        .query_row(
            "SELECT file_sha256, file_length, file_device, file_inode, cleanup_pending \
             FROM bootstrap_ownership WHERE singleton = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((sha256, length, device, inode, pending)) = row else {
        return Err(Error::Storage);
    };
    if !is_lower_hex_64(&sha256)
        || length <= 0
        || device.is_none() != inode.is_none()
        || (pending != 0 && pending != 1)
    {
        return Err(Error::Storage);
    }
    let length = u64::try_from(length).map_err(|_| Error::Storage)?;
    Ok(BootstrapOwnership {
        identity: BootstrapFileIdentity {
            sha256,
            length,
            device,
            inode,
        },
        cleanup_pending: pending == 1,
    })
}

fn clear_bootstrap_cleanup_pending(conn: &mut Connection) -> Result<(), Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE bootstrap_ownership SET cleanup_pending = 0 WHERE singleton = 1",
        [],
    )?;
    if changed != 1 {
        return Err(Error::Storage);
    }
    tx.commit()?;
    Ok(())
}

fn validate_existing(conn: &Connection) -> Result<(), Error> {
    let application_id: i32 = conn.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let schema_version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if application_id != APPLICATION_ID || schema_version != SCHEMA_VERSION {
        return Err(Error::Storage);
    }
    validate_required_schema(conn)?;
    load_bootstrap_ownership(conn)?;
    Ok(())
}

fn bootstrap_database(
    conn: &mut Connection,
    bootstrap: Option<(&str, &BootstrapFileIdentity)>,
) -> Result<(), Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    crate::identity::init(&tx)?;
    crate::queue::init(&tx)?;
    crate::results::init(&tx)?;
    tx.execute_batch(AUDIT_AND_OWNERSHIP_SCHEMA)?;
    if let Some((password, identity)) = bootstrap {
        crate::identity::bootstrap(&tx, password)?;
        let length = i64::try_from(identity.length).map_err(|_| Error::Storage)?;
        tx.execute(
            "INSERT INTO bootstrap_ownership \
             (singleton, file_sha256, file_length, file_device, file_inode, cleanup_pending) \
             VALUES (1, ?1, ?2, ?3, ?4, 0)",
            rusqlite::params![
                identity.sha256.as_str(),
                length,
                identity.device,
                identity.inode
            ],
        )?;
    }
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

/// Append an audit record. Callers pass the immediate transaction that also
/// performs the described state change so both commit or roll back together.
pub(crate) fn audit(
    tx: &Transaction<'_>,
    event: &'static str,
    request_id: &str,
    principal: Option<&str>,
    run_id: Option<&str>,
    at: i64,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, at, error_code, stage, cause) \
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL)",
        rusqlite::params![event, request_id, principal, run_id, at],
    )?;
    Ok(())
}

/// Append an audit record correlated with an optional pair identifier, such as
/// evidence access or an ownership denial.
pub(crate) fn audit_pair(
    tx: &Transaction<'_>,
    event: &'static str,
    request_id: &str,
    principal: Option<&str>,
    run_id: Option<&str>,
    pair_id: Option<&str>,
    at: i64,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, pair_id, at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![event, request_id, principal, run_id, pair_id, at],
    )?;
    Ok(())
}

/// Append the correlated audit record for a failed run with the persisted
/// failure's redacted error tuple.
pub(crate) fn audit_failure(
    tx: &Transaction<'_>,
    event: &'static str,
    request_id: &str,
    principal: Option<&str>,
    run_id: Option<&str>,
    at: i64,
    failure: &crate::queue::RunFailure,
) -> Result<(), Error> {
    if failure.request_id != request_id {
        return Err(Error::Storage);
    }
    if failure.pair_id.as_deref().is_some_and(str::is_empty) {
        return Err(Error::Storage);
    }
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, at, error_code, stage, cause, invariant, pair_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            event,
            request_id,
            principal,
            run_id,
            at,
            failure.code,
            failure.stage,
            failure.cause,
            failure.invariant,
            failure.pair_id,
        ],
    )?;
    Ok(())
}

/// Append the audit record for a recorded review, retaining reviewer identity,
/// review time, disposition, rationale, supporting evidence IDs, and the
/// active definition version.
#[allow(clippy::too_many_arguments)]
pub(crate) fn audit_review(
    tx: &Transaction<'_>,
    event: &'static str,
    request_id: &str,
    reviewer_id: &str,
    run_id: &str,
    pair_id: &str,
    review_id: &str,
    disposition: &str,
    rationale: &str,
    supporting_evidence_ids: &[&str],
    definition_version: &str,
    at: i64,
) -> Result<(), Error> {
    let supporting_evidence_ids =
        serde_json::to_string(supporting_evidence_ids).map_err(|_| Error::Storage)?;
    tx.execute(
        "INSERT INTO audit \
         (event, request_id, principal_id, run_id, at, pair_id, review_id, \
          disposition, rationale, supporting_evidence_ids, definition_version) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![
            event,
            request_id,
            reviewer_id,
            run_id,
            at,
            pair_id,
            review_id,
            disposition,
            rationale,
            supporting_evidence_ids,
            definition_version,
        ],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Required schema validation
// ---------------------------------------------------------------------------

struct RequiredColumn {
    name: &'static str,
    ty: &'static str,
    not_null: Option<bool>,
    pk: Option<bool>,
    default: Option<&'static str>,
}

const fn pk_col(name: &'static str, ty: &'static str) -> RequiredColumn {
    RequiredColumn {
        name,
        ty,
        not_null: None,
        pk: Some(true),
        default: None,
    }
}

const fn col(name: &'static str, ty: &'static str, not_null: bool, pk: bool) -> RequiredColumn {
    RequiredColumn {
        name,
        ty,
        not_null: Some(not_null),
        pk: Some(pk),
        default: None,
    }
}

const fn nullable_col(name: &'static str, ty: &'static str) -> RequiredColumn {
    RequiredColumn {
        name,
        ty,
        not_null: Some(false),
        pk: Some(false),
        default: None,
    }
}

const fn default_col(
    name: &'static str,
    ty: &'static str,
    not_null: bool,
    default: &'static str,
) -> RequiredColumn {
    RequiredColumn {
        name,
        ty,
        not_null: Some(not_null),
        pk: Some(false),
        default: Some(default),
    }
}

fn normalize_sql(sql: &str) -> String {
    sql.chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn require_table(
    conn: &Connection,
    name: &'static str,
    columns: &[RequiredColumn],
    fragments: &[&str],
) -> Result<(), Error> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = sql else {
        return Err(Error::Storage);
    };
    let normalized = normalize_sql(&sql);
    for fragment in fragments {
        if !normalized.contains(&normalize_sql(fragment)) {
            return Err(Error::Storage);
        }
    }

    let mut statement = conn.prepare(&format!("PRAGMA table_info({})", quote_identifier(name)))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for spec in columns {
        let Some((_, actual_type, not_null, default, pk)) = rows
            .iter()
            .find(|(actual_name, ..)| actual_name.eq_ignore_ascii_case(spec.name))
        else {
            return Err(Error::Storage);
        };
        if !actual_type.eq_ignore_ascii_case(spec.ty) {
            return Err(Error::Storage);
        }
        if let Some(expected_not_null) = spec.not_null {
            if (*not_null != 0) != expected_not_null {
                return Err(Error::Storage);
            }
        }
        if let Some(expected_pk) = spec.pk {
            if (*pk != 0) != expected_pk {
                return Err(Error::Storage);
            }
        }
        if let Some(expected_default) = spec.default {
            if default.as_deref() != Some(expected_default) {
                return Err(Error::Storage);
            }
        }
    }
    Ok(())
}

fn require_index(
    conn: &Connection,
    name: &'static str,
    table: &'static str,
    unique: bool,
    columns: &[&str],
    where_fragment: Option<&str>,
) -> Result<(), Error> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1 AND tbl_name = ?2",
            [name, table],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = sql else {
        return Err(Error::Storage);
    };
    let normalized = normalize_sql(&sql);
    let expected_prefix = if unique {
        "createuniqueindex"
    } else {
        "createindex"
    };
    if !normalized.starts_with(expected_prefix)
        || !normalized.contains(&format!("on{table}("))
    {
        return Err(Error::Storage);
    }
    if let Some(fragment) = where_fragment {
        if !normalized.contains(&normalize_sql(fragment)) {
            return Err(Error::Storage);
        }
    }
    let actual = index_columns(conn, name)?;
    if actual.len() != columns.len()
        || actual
            .iter()
            .zip(columns.iter())
            .any(|(actual, expected)| !actual.eq_ignore_ascii_case(expected))
    {
        return Err(Error::Storage);
    }
    Ok(())
}

fn index_columns(conn: &Connection, name: &str) -> Result<Vec<String>, Error> {
    let mut statement = conn.prepare(&format!("PRAGMA index_info({})", quote_identifier(name)))?;
    let rows = statement
        .query_map([], |row| row.get::<_, Option<String>>(2))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows.into_iter().map(|name| name.unwrap_or_default()).collect())
}

fn require_unique_columns(
    conn: &Connection,
    table: &'static str,
    columns: &[&str],
) -> Result<(), Error> {
    let mut statement = conn.prepare(&format!("PRAGMA index_list({})", quote_identifier(table)))?;
    let indexes = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (name, unique) in indexes {
        if unique == 0 {
            continue;
        }
        let actual = index_columns(conn, &name)?;
        if actual.len() == columns.len()
            && actual
                .iter()
                .zip(columns.iter())
                .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
        {
            return Ok(());
        }
    }
    Err(Error::Storage)
}

fn require_trigger(
    conn: &Connection,
    name: &'static str,
    table: &'static str,
    fragments: &[&str],
) -> Result<(), Error> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1 AND tbl_name = ?2",
            [name, table],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = sql else {
        return Err(Error::Storage);
    };
    let normalized = normalize_sql(&sql);
    if !normalized.contains(&format!("on{table}")) {
        return Err(Error::Storage);
    }
    for fragment in fragments {
        if !normalized.contains(&normalize_sql(fragment)) {
            return Err(Error::Storage);
        }
    }
    Ok(())
}

fn validate_required_schema(conn: &Connection) -> Result<(), Error> {
    require_table(
        conn,
        "users",
        &[
            pk_col("user_id", "TEXT"),
            col("username", "TEXT", true, false),
            col("role", "TEXT", true, false),
            col("enabled", "INTEGER", true, false),
            col("password_hash", "TEXT", true, false),
            default_col("is_bootstrap", "INTEGER", true, "0"),
        ],
        &[
            "user_id TEXT PRIMARY KEY NOT NULL",
            "CHECK (length(CAST(user_id AS BLOB)) > 0)",
            "username TEXT NOT NULL UNIQUE",
            "CHECK (length(CAST(username AS BLOB)) > 0)",
            "role TEXT NOT NULL CHECK (role IN ('admin', 'member'))",
            "enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))",
            "is_bootstrap INTEGER NOT NULL DEFAULT 0 CHECK (is_bootstrap IN (0, 1))",
        ],
    )?;
    require_unique_columns(conn, "users", &["username"])?;

    require_table(
        conn,
        "sessions",
        &[
            pk_col("token_digest", "TEXT"),
            col("user_id", "TEXT", true, false),
            col("created_at", "INTEGER", true, false),
            col("expires_at", "INTEGER", true, false),
        ],
        &[
            "token_digest TEXT PRIMARY KEY NOT NULL CHECK (length(token_digest) = 64)",
            "user_id TEXT NOT NULL CHECK (length(CAST(user_id AS BLOB)) > 0)",
            "created_at INTEGER NOT NULL",
            "expires_at INTEGER NOT NULL",
        ],
    )?;
    require_index(
        conn,
        "sessions_user_id",
        "sessions",
        false,
        &["user_id"],
        None,
    )?;

    require_table(
        conn,
        "retired_user_ids",
        &[pk_col("user_id", "TEXT")],
        &["user_id TEXT PRIMARY KEY NOT NULL CHECK (length(CAST(user_id AS BLOB)) > 0)"],
    )?;

    require_table(
        conn,
        "queue_runs",
        &[
            pk_col("run_id", "TEXT"),
            col("acceptance_seq", "INTEGER", true, false),
            col("owner_id", "TEXT", true, false),
            col("state", "TEXT", true, false),
            col("manifest", "BLOB", true, false),
            col("payload", "BLOB", true, false),
            col("versions", "BLOB", true, false),
            col("exclusions", "BLOB", true, false),
            col("input_snapshot_sha256", "TEXT", true, false),
            col("accepted_context", "BLOB", true, false),
            col("request_id", "TEXT", true, false),
            col("accepted_at", "INTEGER", true, false),
            nullable_col("started_at", "INTEGER"),
            nullable_col("finished_at", "INTEGER"),
            nullable_col("failure_code", "TEXT"),
            nullable_col("failure_stage", "TEXT"),
            nullable_col("failure_cause", "TEXT"),
            nullable_col("failure_invariant", "TEXT"),
            nullable_col("failure_pair_id", "TEXT"),
            nullable_col("failure_retryable", "INTEGER"),
            nullable_col("failure_request_id", "TEXT"),
            nullable_col("failure_at", "INTEGER"),
        ],
        &[
            "run_id TEXT PRIMARY KEY NOT NULL CHECK (length(run_id) > 0)",
            "acceptance_seq INTEGER NOT NULL UNIQUE",
            "owner_id TEXT NOT NULL CHECK (length(owner_id) > 0)",
            "state TEXT NOT NULL CHECK (state IN ('accepted', 'running', 'completed', 'failed'))",
            "input_snapshot_sha256 TEXT NOT NULL CHECK (length(input_snapshot_sha256) = 64)",
            "accepted_context BLOB NOT NULL CHECK (length(accepted_context) > 0)",
            "CHECK ((state = 'accepted'",
            "state = 'running'",
            "state = 'completed'",
            "state = 'failed'",
            "failure_pair_id IS NULL",
            "failure_pair_id IS NULL OR length(failure_pair_id) > 0",
            "failure_code = 'core_output_invalid'",
            "failure_code = 'internal_error'",
            "failure_stage = 'core_output_validation'",
            "failure_cause = 'core_output_invariant_failed'",
            "failure_cause = 'storage_corrupt'",
            "failure_cause = 'worker_interrupted'",
            "failure_retryable IS NOT NULL",
            "failure_invariant IS NOT NULL",
            "failure_retryable IN (0, 1)",
            "failure_at IS NOT NULL",
            "failure_at = finished_at",
        ],
    )?;
    require_unique_columns(conn, "queue_runs", &["acceptance_seq"])?;
    require_index(
        conn,
        "queue_runs_one_running",
        "queue_runs",
        true,
        &["state"],
        Some("WHERE state = 'running'"),
    )?;
    require_index(
        conn,
        "queue_runs_waiting_order",
        "queue_runs",
        false,
        &["state", "acceptance_seq", "run_id"],
        None,
    )?;

    require_table(
        conn,
        "run_results",
        &[
            pk_col("run_id", "TEXT"),
            col("input_snapshot_sha256", "TEXT", true, false),
            col("coverage", "TEXT", true, false),
            col("versions", "TEXT", true, false),
            col("exclusions", "TEXT", true, false),
            col("committed_at", "INTEGER", true, false),
        ],
        &[
            "run_id TEXT PRIMARY KEY NOT NULL",
            "input_snapshot_sha256 TEXT NOT NULL",
            "coverage TEXT NOT NULL",
            "versions TEXT NOT NULL",
            "exclusions TEXT NOT NULL",
            "committed_at INTEGER NOT NULL",
        ],
    )?;

    require_table(
        conn,
        "run_snapshot_files",
        &[
            pk_col("run_id", "TEXT"),
            pk_col("submission_id", "TEXT"),
            pk_col("file_id", "TEXT"),
            col("content_sha256", "TEXT", true, false),
            col("content", "BLOB", true, false),
        ],
        &[
            "run_id TEXT NOT NULL",
            "submission_id TEXT NOT NULL",
            "file_id TEXT NOT NULL",
            "content_sha256 TEXT NOT NULL",
            "content BLOB NOT NULL",
            "PRIMARY KEY (run_id, submission_id, file_id)",
        ],
    )?;

    require_table(
        conn,
        "run_pairs",
        &[
            pk_col("run_id", "TEXT"),
            pk_col("pair_id", "TEXT"),
            nullable_col("native_rank", "INTEGER"),
            col("status", "TEXT", true, false),
            col("fully_explained", "INTEGER", true, false),
            col("left_submission_id", "TEXT", true, false),
            col("right_submission_id", "TEXT", true, false),
            col("evidence_count", "INTEGER", true, false),
            col("pair_record", "TEXT", true, false),
            col("evidence", "TEXT", true, false),
        ],
        &[
            "status TEXT NOT NULL CHECK (status IN ('evaluated', 'partial', 'not_evaluated'))",
            "fully_explained INTEGER NOT NULL CHECK (fully_explained IN (0, 1))",
            "evidence_count INTEGER NOT NULL CHECK (evidence_count >= 0)",
            "PRIMARY KEY (run_id, pair_id)",
        ],
    )?;
    require_index(
        conn,
        "run_pairs_id_order",
        "run_pairs",
        false,
        &["run_id", "pair_id"],
        None,
    )?;
    require_index(
        conn,
        "run_pairs_review_order",
        "run_pairs",
        false,
        &["run_id", "native_rank", "pair_id"],
        None,
    )?;

    require_table(
        conn,
        "label_definitions",
        &[
            pk_col("version", "TEXT"),
            col("active", "INTEGER", true, false),
        ],
        &[
            "version TEXT PRIMARY KEY NOT NULL",
            "active INTEGER NOT NULL CHECK (active IN (0, 1))",
        ],
    )?;
    require_index(
        conn,
        "label_definitions_single_active",
        "label_definitions",
        true,
        &["active"],
        Some("WHERE active = 1"),
    )?;

    require_table(
        conn,
        "label_dispositions",
        &[
            pk_col("definition_version", "TEXT"),
            pk_col("disposition", "TEXT"),
        ],
        &[
            "definition_version TEXT NOT NULL",
            "disposition TEXT NOT NULL",
            "PRIMARY KEY (definition_version, disposition)",
        ],
    )?;

    require_table(
        conn,
        "pair_reviews",
        &[
            pk_col("review_id", "TEXT"),
            col("run_id", "TEXT", true, false),
            col("pair_id", "TEXT", true, false),
            col("disposition", "TEXT", true, false),
            col("rationale", "TEXT", true, false),
            col("supporting_evidence_ids", "TEXT", true, false),
            col("definition_version", "TEXT", true, false),
            col("reviewer_id", "TEXT", true, false),
            col("reviewed_at", "INTEGER", true, false),
        ],
        &[
            "review_id TEXT PRIMARY KEY NOT NULL",
            "run_id TEXT NOT NULL",
            "pair_id TEXT NOT NULL",
            "rationale TEXT NOT NULL",
            "supporting_evidence_ids TEXT NOT NULL",
            "reviewer_id TEXT NOT NULL",
            "reviewed_at INTEGER NOT NULL",
        ],
    )?;
    require_index(
        conn,
        "pair_reviews_history",
        "pair_reviews",
        false,
        &["run_id", "pair_id", "reviewed_at", "review_id"],
        None,
    )?;

    require_table(
        conn,
        "audit",
        &[
            RequiredColumn {
                name: "id",
                ty: "INTEGER",
                not_null: None,
                pk: Some(true),
                default: None,
            },
            col("event", "TEXT", true, false),
            col("request_id", "TEXT", true, false),
            nullable_col("principal_id", "TEXT"),
            nullable_col("run_id", "TEXT"),
            col("at", "INTEGER", true, false),
            nullable_col("error_code", "TEXT"),
            nullable_col("stage", "TEXT"),
            nullable_col("cause", "TEXT"),
            nullable_col("invariant", "TEXT"),
            nullable_col("pair_id", "TEXT"),
            nullable_col("review_id", "TEXT"),
            nullable_col("disposition", "TEXT"),
            nullable_col("rationale", "TEXT"),
            nullable_col("supporting_evidence_ids", "TEXT"),
            nullable_col("definition_version", "TEXT"),
        ],
        &[
            "id INTEGER PRIMARY KEY AUTOINCREMENT",
            "event TEXT NOT NULL",
            "request_id TEXT NOT NULL",
            "at INTEGER NOT NULL",
            "error_code IS NULL AND stage IS NULL AND cause IS NULL AND invariant IS NULL",
            "error_code = 'core_output_invalid'",
            "stage = 'core_output_validation'",
            "cause = 'core_output_invariant_failed'",
            "invariant IS NOT NULL",
            "error_code = 'internal_error'",
            "invariant IS NULL",
            "pair_id TEXT",
            "review_id TEXT",
            "disposition TEXT",
            "rationale TEXT",
            "supporting_evidence_ids TEXT",
            "definition_version TEXT",
        ],
    )?;

    require_table(
        conn,
        "bootstrap_ownership",
        &[
            pk_col("singleton", "INTEGER"),
            col("file_sha256", "TEXT", true, false),
            col("file_length", "INTEGER", true, false),
            nullable_col("file_device", "INTEGER"),
            nullable_col("file_inode", "INTEGER"),
            default_col("cleanup_pending", "INTEGER", true, "0"),
        ],
        &[
            "singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1)",
            "file_sha256 TEXT NOT NULL CHECK (length(file_sha256) = 64 AND file_sha256 NOT GLOB '*[^0-9a-f]*')",
            "file_length INTEGER NOT NULL CHECK (file_length > 0)",
            "cleanup_pending INTEGER NOT NULL DEFAULT 0 CHECK (cleanup_pending IN (0, 1))",
            "CHECK ((file_device IS NULL AND file_inode IS NULL) OR (file_device IS NOT NULL AND file_inode IS NOT NULL))",
        ],
    )?;

    require_trigger(
        conn,
        "audit_no_update",
        "audit",
        &[
            "BEFORE UPDATE ON audit",
            "RAISE(ABORT, 'audit is append-only')",
        ],
    )?;
    require_trigger(
        conn,
        "audit_no_delete",
        "audit",
        &[
            "BEFORE DELETE ON audit",
            "RAISE(ABORT, 'audit is append-only')",
        ],
    )?;
    require_trigger(
        conn,
        "audit_no_replace",
        "audit",
        &[
            "BEFORE INSERT ON audit",
            "WHEN NEW.id IS NOT NULL AND EXISTS (SELECT 1 FROM audit WHERE id = NEW.id)",
            "RAISE(ABORT, 'audit is append-only')",
        ],
    )?;
    require_trigger(
        conn,
        "queue_runs_preserve_immutable",
        "queue_runs",
        &[
            "BEFORE UPDATE OF",
            "RAISE(ABORT, 'queue run immutable field')",
        ],
    )?;
    require_trigger(
        conn,
        "queue_runs_state_transitions",
        "queue_runs",
        &[
            "BEFORE UPDATE OF state ON queue_runs",
            "OLD.state = 'accepted'",
            "OLD.state = 'running'",
            "NEW.state",
            "'completed'",
            "'failed'",
            "RAISE(ABORT, 'queue run state transition')",
        ],
    )?;
    require_trigger(
        conn,
        "queue_runs_lifecycle_preserve",
        "queue_runs",
        &[
            "BEFORE UPDATE OF",
            "OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at",
            "OLD.failure_pair_id IS NOT NULL AND NEW.failure_pair_id IS NOT OLD.failure_pair_id",
            "OLD.state = 'failed'",
            "NEW.failure_pair_id IS NOT OLD.failure_pair_id",
            "RAISE(ABORT, 'queue run lifecycle field')",
        ],
    )?;
    require_trigger(
        conn,
        "queue_runs_retained",
        "queue_runs",
        &[
            "BEFORE DELETE ON queue_runs",
            "RAISE(ABORT, 'queue run retained')",
        ],
    )?;
    require_trigger(
        conn,
        "pair_reviews_no_update",
        "pair_reviews",
        &[
            "BEFORE UPDATE ON pair_reviews",
            "RAISE(ABORT, 'review history is append-only')",
        ],
    )?;
    require_trigger(
        conn,
        "pair_reviews_no_delete",
        "pair_reviews",
        &[
            "BEFORE DELETE ON pair_reviews",
            "RAISE(ABORT, 'review history is append-only')",
        ],
    )?;
    require_trigger(
        conn,
        "pair_reviews_no_replace",
        "pair_reviews",
        &[
            "BEFORE INSERT ON pair_reviews",
            "WHEN NEW.review_id IS NOT NULL AND EXISTS (SELECT 1 FROM pair_reviews WHERE review_id = NEW.review_id)",
            "RAISE(ABORT, 'review history is append-only')",
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT_DB: AtomicU64 = AtomicU64::new(0);

    struct TempDb {
        path: PathBuf,
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-foundation-dir-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    impl TempDb {
        fn new() -> Self {
            let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-foundation-{}-{id}.sqlite",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            Self { path }
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
            for path in protected_paths(&self.path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM audit", [], |row| row.get(0))
            .unwrap()
    }

    fn directory_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn pragma(conn: &Connection, name: &str) -> i32 {
        conn.pragma_query_value(None, name, |row| row.get(0)).unwrap()
    }

    fn count_accounts(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
            .unwrap()
    }

    fn count_admins(store: &Store) -> i64 {
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'admin' AND enabled = 1",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn count_bootstrap_rows(store: &Store) -> i64 {
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE is_bootstrap = 1",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn login_bootstrap(store: &mut Store, password: &str) -> bool {
        let request = crate::dto::accounts::LoginRequest {
            username: "admin".to_owned(),
            password: password.to_owned(),
        };
        match store.login(request) {
            Ok(response) => {
                response.user.username == "admin"
                    && matches!(response.user.role, crate::dto::accounts::Role::Admin)
                    && response.user.enabled
            }
            Err(_) => false,
        }
    }

    fn write_owned_sidecar_fixture(
        db_path: &Path,
        password: &str,
        temp_name: &str,
    ) -> (BootstrapFileIdentity, PathBuf) {
        let temp_path = parent_dir(db_path).join(temp_name);
        assert!(matches!(
            create_exclusive_file(&temp_path, password.as_bytes()).unwrap(),
            ExclusiveCreate::Created
        ));
        let metadata = std::fs::symlink_metadata(&temp_path).unwrap();
        let (device, inode) = file_metadata_identity(&metadata);
        let identity = BootstrapFileIdentity {
            sha256: sha256_hex(password.as_bytes()),
            length: password.len() as u64,
            device,
            inode,
        };
        let sidecar = encode_owner_sidecar(&identity, temp_name);
        assert!(matches!(
            create_exclusive_file(
                &ownership_sidecar_path(db_path),
                &sidecar
            )
            .unwrap(),
            ExclusiveCreate::Created
        ));
        (identity, temp_path)
    }

    #[test]
    fn memory_store_bootstraps_schema_only() {
        let store = Store::create(Path::new(":memory:")).unwrap();
        assert_eq!(count(&store), 0);
        assert_eq!(store.bootstrap_path, None);
        assert_eq!(pragma(&store.conn, "application_id"), APPLICATION_ID);
        assert_eq!(pragma(&store.conn, "user_version"), SCHEMA_VERSION);
        assert_eq!(count_accounts(&store), 0);
        assert_eq!(count_bootstrap_rows(&store), 0);
        let ownership_rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM bootstrap_ownership", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(ownership_rows, 0);
    }

    #[test]
    fn protected_paths_cover_runtime_files() {
        let db = Path::new("/tmp/example.sqlite3");
        let paths = protected_paths(db);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/tmp/example.sqlite3"),
                PathBuf::from("/tmp/example.sqlite3-journal"),
                PathBuf::from("/tmp/example.sqlite3-wal"),
                PathBuf::from("/tmp/example.sqlite3-shm"),
                PathBuf::from("/tmp/example.sqlite3.bootstrap"),
                PathBuf::from("/tmp/example.sqlite3.bootstrap.owner"),
            ]
        );
    }

    #[test]
    fn audit_is_append_only_and_ordered() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit(&tx, "first", "req-1", Some("alice"), Some("run-1"), 100).unwrap();
        audit(&tx, "second", "req-2", None, None, 200).unwrap();
        tx.commit().unwrap();

        let rows: Vec<(
            i64,
            String,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = store
            .conn
            .prepare(
                "SELECT id, event, principal_id, run_id, at, error_code, stage, cause \
                 FROM audit ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    1,
                    "first".to_owned(),
                    Some("alice".to_owned()),
                    Some("run-1".to_owned()),
                    100,
                    None,
                    None,
                    None
                ),
                (2, "second".to_owned(), None, None, 200, None, None, None),
            ]
        );

        assert!(
            store
                .conn
                .execute("UPDATE audit SET event = 'changed' WHERE id = 1", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute("DELETE FROM audit WHERE id = 1", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO audit (id, event, request_id, at) \
                 VALUES (1, 'replaced', 'req-replace', 300)",
                    [],
                )
                .is_err()
        );
        assert_eq!(count(&store), 2);
    }

    #[test]
    fn audit_rolls_back_with_transaction() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit(&tx, "rolled_back", "req-rollback", Some("alice"), None, 100).unwrap();
            assert_eq!(
                tx.query_row("SELECT COUNT(*) FROM audit", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            tx.rollback().unwrap();
        }
        assert_eq!(count(&store), 0);

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit(
            &tx,
            "committed",
            "req-commit",
            Some("bob"),
            Some("run-2"),
            200,
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(count(&store), 1);
    }

    #[test]
    fn run_interrupted_failure_audit_records_tuple_and_rolls_back() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let failure = crate::queue::RunFailure {
            code: "internal_error".to_owned(),
            stage: "execution".to_owned(),
            cause: "worker_interrupted".to_owned(),
            invariant: None,
            pair_id: None,
            retryable: false,
            request_id: "req-interrupted".to_owned(),
            at: 777,
        };
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit_failure(
                &tx,
                "run_interrupted",
                &failure.request_id,
                None,
                Some("run-interrupted"),
                700,
                &failure,
            )
            .unwrap();
            assert_eq!(
                tx.query_row("SELECT COUNT(*) FROM audit", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
            tx.rollback().unwrap();
        }
        assert_eq!(count(&store), 0);

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit_failure(
            &tx,
            "run_interrupted",
            &failure.request_id,
            None,
            Some("run-interrupted"),
            700,
            &failure,
        )
        .unwrap();
        tx.commit().unwrap();

        let row: (
            String,
            String,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = store
            .conn
            .query_row(
                "SELECT event, request_id, principal_id, run_id, at, error_code, stage, cause \
                 FROM audit",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "run_interrupted".to_owned(),
                "req-interrupted".to_owned(),
                None,
                Some("run-interrupted".to_owned()),
                700,
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("worker_interrupted".to_owned()),
            )
        );
    }

    #[test]
    fn audit_failure_records_owner_and_failure_tuple() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let failure = crate::queue::RunFailure {
            code: "core_output_invalid".to_owned(),
            stage: "core_output_validation".to_owned(),
            cause: "core_output_invariant_failed".to_owned(),
            invariant: Some("pair_identity".to_owned()),
            pair_id: Some("pair-1".to_owned()),
            retryable: false,
            request_id: "req-failed".to_owned(),
            at: 900,
        };
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit_failure(
            &tx,
            "run_failed",
            "req-failed",
            Some("owner-1"),
            Some("run-1"),
            900,
            &failure,
        )
        .unwrap();
        tx.commit().unwrap();

        let row: (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = store
            .conn
            .query_row(
                "SELECT event, request_id, principal_id, run_id, pair_id, invariant, at, \
                        error_code, stage, cause, invariant \
                 FROM audit",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "run_failed".to_owned(),
                "req-failed".to_owned(),
                Some("owner-1".to_owned()),
                Some("run-1".to_owned()),
                Some("pair-1".to_owned()),
                Some("pair_identity".to_owned()),
                900,
                Some("core_output_invalid".to_owned()),
                Some("core_output_validation".to_owned()),
                Some("core_output_invariant_failed".to_owned()),
                Some("pair_identity".to_owned()),
            )
        );
    }

    #[test]
    fn audit_pair_and_review_retain_details_and_stay_append_only() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        audit_pair(
            &tx,
            "evidence_accessed",
            "req-evidence",
            Some("owner-1"),
            Some("run-1"),
            Some("pair-1"),
            10,
        )
        .unwrap();
        audit_review(
            &tx,
            "review_recorded",
            "req-review",
            "reviewer-1",
            "run-1",
            "pair-1",
            "review-1",
            "copying_positive",
            "shared passage",
            &["evidence-1", "evidence-2"],
            "homework-ontology/1",
            20,
        )
        .unwrap();
        tx.commit().unwrap();

        let pair_row: (Option<String>, Option<String>, Option<String>) = store
            .conn
            .query_row(
                "SELECT principal_id, run_id, pair_id FROM audit WHERE event = 'evidence_accessed'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            pair_row,
            (
                Some("owner-1".to_owned()),
                Some("run-1".to_owned()),
                Some("pair-1".to_owned())
            )
        );

        let review_row: (
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
        ) = store
            .conn
            .query_row(
                "SELECT request_id, principal_id, run_id, pair_id, review_id, \
                        disposition, rationale, at \
                 FROM audit WHERE event = 'review_recorded'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            review_row,
            (
                "req-review".to_owned(),
                "reviewer-1".to_owned(),
                "run-1".to_owned(),
                "pair-1".to_owned(),
                "review-1".to_owned(),
                "copying_positive".to_owned(),
                "shared passage".to_owned(),
                20,
            )
        );
        let evidence_ids: String = store
            .conn
            .query_row(
                "SELECT supporting_evidence_ids FROM audit WHERE event = 'review_recorded'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&evidence_ids).unwrap(),
            vec!["evidence-1".to_owned(), "evidence-2".to_owned()]
        );
        let definition_version: String = store
            .conn
            .query_row(
                "SELECT definition_version FROM audit WHERE event = 'review_recorded'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(definition_version, "homework-ontology/1");

        assert!(
            store
                .conn
                .execute("UPDATE audit SET rationale = 'changed' WHERE id = 2", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute("DELETE FROM audit WHERE id = 2", [])
                .is_err()
        );
        assert_eq!(count(&store), 2);
    }

    #[test]
    fn file_store_create_round_trips_through_open() {
        let db = TempDb::new();
        let bootstrap_file = adjacent_bootstrap_path(&db.path);
        {
            let mut store = Store::create(&db.path).unwrap();
            assert_eq!(store.bootstrap_path.as_deref(), Some(bootstrap_file.as_path()));
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            audit(&tx, "created", "req-create", None, None, 1).unwrap();
            tx.commit().unwrap();
        }
        let bootstrap_before = std::fs::read(&bootstrap_file).unwrap();
        assert!(!ownership_sidecar_path(&db.path).exists());
        assert!(bootstrap_file.is_file());

        let reopened = Store::open(&db.path).unwrap();
        assert_eq!(count(&reopened), 1);
        let recreated = Store::create(&db.path).unwrap();
        assert_eq!(count(&recreated), 1);
        assert_eq!(std::fs::read(&bootstrap_file).unwrap(), bootstrap_before);
        assert_eq!(count_accounts(&recreated), 1);
    }

    #[test]
    fn fresh_disk_create_provisions_bootstrap_admin_ownership_and_secure_file() {
        let dir = TempDir::new();
        let target = dir.path.join("store.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let sidecar = ownership_sidecar_path(&target);

        let mut store = Store::create(&target).unwrap();
        assert_eq!(
            store.bootstrap_path.as_deref(),
            Some(bootstrap_file.as_path())
        );
        assert_eq!(pragma(&store.conn, "application_id"), APPLICATION_ID);
        assert_eq!(pragma(&store.conn, "user_version"), SCHEMA_VERSION);
        assert!(!sidecar.exists(), "owner sidecar is removed after publish");

        let contents = std::fs::read(&bootstrap_file).unwrap();
        assert_eq!(contents.len(), BOOTSTRAP_SECRET_BYTES * 2);
        assert!(
            contents
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bootstrap_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            let db_mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(db_mode, 0o600);
        }

        let ownership = load_bootstrap_ownership(&store.conn).unwrap();
        assert_eq!(ownership.identity.sha256, sha256_hex(&contents));
        assert_eq!(ownership.identity.length, contents.len() as u64);
        assert_eq!(ownership.cleanup_pending, false);
        let metadata = std::fs::symlink_metadata(&bootstrap_file).unwrap();
        let (device, inode) = file_metadata_identity(&metadata);
        assert_eq!(ownership.identity.device, device);
        assert_eq!(ownership.identity.inode, inode);

        assert_eq!(count_admins(&store), 1);
        assert_eq!(count_accounts(&store), 1);
        assert_eq!(count_bootstrap_rows(&store), 1);

        let password = String::from_utf8(contents).unwrap();
        assert!(login_bootstrap(&mut store, &password));
        drop(store);
        let reopened = Store::open(&target).unwrap();
        assert_eq!(count_accounts(&reopened), 1);
        assert_eq!(count_admins(&reopened), 1);
        assert_eq!(
            directory_names(&dir.path),
            vec![
                "store.sqlite3".to_owned(),
                "store.sqlite3.bootstrap".to_owned()
            ]
        );
    }

    #[test]
    fn restart_does_not_reset_or_recreate_bootstrap() {
        let dir = TempDir::new();
        let target = dir.path.join("restart.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);

        let store = Store::create(&target).unwrap();
        let bootstrap_password =
            String::from_utf8(std::fs::read(&bootstrap_file).unwrap()).unwrap();
        drop(store);

        std::fs::remove_file(&bootstrap_file).unwrap();
        let mut restarted = Store::create(&target).unwrap();
        assert_eq!(
            restarted.bootstrap_path.as_deref(),
            Some(bootstrap_file.as_path())
        );
        assert!(
            !bootstrap_file.exists(),
            "restart must not recreate the bootstrap file"
        );
        assert_eq!(count_accounts(&restarted), 1);
        assert_eq!(count_admins(&restarted), 1);
        assert_eq!(count_bootstrap_rows(&restarted), 1);
        assert!(login_bootstrap(&mut restarted, &bootstrap_password));

        let mut reopened = Store::open(&target).unwrap();
        assert_eq!(count_accounts(&reopened), 1);
        assert!(login_bootstrap(&mut reopened, &bootstrap_password));
        assert!(!bootstrap_file.exists());
    }

    #[test]
    fn concurrent_create_publishes_one_database_and_one_bootstrap_file() {
        let dir = TempDir::new();
        let target = dir.path.join("concurrent.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let target = target.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                Store::create(&target).map(|store| store.bootstrap_path.clone())
            }));
        }

        for handle in handles {
            let result = handle.join().unwrap();
            let bootstrap_path = result.expect("concurrent create must open the single database");
            assert_eq!(bootstrap_path.as_deref(), Some(bootstrap_file.as_path()));
        }

        let contents = std::fs::read(&bootstrap_file).unwrap();
        assert_eq!(contents.len(), BOOTSTRAP_SECRET_BYTES * 2);
        let password = String::from_utf8(contents).unwrap();
        assert_eq!(
            directory_names(&dir.path),
            vec![
                "concurrent.sqlite3".to_owned(),
                "concurrent.sqlite3.bootstrap".to_owned()
            ]
        );
        let mut store = Store::open(&target).unwrap();
        assert_eq!(count_accounts(&store), 1);
        assert_eq!(count_admins(&store), 1);
        assert!(login_bootstrap(&mut store, &password));
        assert_eq!(count_accounts(&store), 1);
    }

    #[test]
    fn existing_bootstrap_or_sidecar_collision_fails_closed_without_overwrite() {
        let dir = TempDir::new();
        let target = dir.path.join("collision.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let sidecar = ownership_sidecar_path(&target);
        std::fs::write(&bootstrap_file, b"pre-existing credential file").unwrap();

        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert!(!target.exists());
        assert_eq!(
            std::fs::read(&bootstrap_file).unwrap(),
            b"pre-existing credential file"
        );
        assert!(!sidecar.exists());
        assert_eq!(
            directory_names(&dir.path),
            vec!["collision.sqlite3.bootstrap".to_owned()]
        );
        assert_eq!(Store::open(&target).err(), Some(Error::Storage));

        let wal_target = dir.path.join("wal-collision.sqlite3");
        let wal_path = append_suffix(&wal_target, "-wal");
        std::fs::write(&wal_path, b"unowned wal").unwrap();
        assert_eq!(Store::create(&wal_target).err(), Some(Error::Storage));
        assert!(!wal_target.exists());
        assert!(!adjacent_bootstrap_path(&wal_target).exists());
        assert_eq!(std::fs::read(&wal_path).unwrap(), b"unowned wal");
    }

    #[test]
    fn unowned_ownership_sidecar_fails_closed() {
        let dir = TempDir::new();
        let target = dir.path.join("owner-collision.sqlite3");
        let sidecar = ownership_sidecar_path(&target);
        let bytes = b"homework-server-bootstrap-owner/1\nsha256=bad\n";
        std::fs::write(&sidecar, bytes).unwrap();
        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert!(!target.exists());
        assert!(!adjacent_bootstrap_path(&target).exists());
        assert_eq!(std::fs::read(&sidecar).unwrap(), bytes);
    }

    #[test]
    fn provably_owned_interrupted_bootstrap_resumes_from_bootstrap_file() {
        let dir = TempDir::new();
        let target = dir.path.join("recover-bootstrap.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let sidecar = ownership_sidecar_path(&target);
        let password = "recover-bootstrap-password-0123456789abcdef0123456789abcdef";
        assert!(matches!(
            create_exclusive_file(&bootstrap_file, password.as_bytes()).unwrap(),
            ExclusiveCreate::Created
        ));
        let metadata = std::fs::symlink_metadata(&bootstrap_file).unwrap();
        let (device, inode) = file_metadata_identity(&metadata);
        let identity = BootstrapFileIdentity {
            sha256: sha256_hex(password.as_bytes()),
            length: password.len() as u64,
            device,
            inode,
        };
        let sidecar_bytes = encode_owner_sidecar(
            &identity,
            &format!("{BOOTSTRAP_TEMP_PREFIX}missing"),
        );
        assert!(matches!(
            create_exclusive_file(&sidecar, &sidecar_bytes).unwrap(),
            ExclusiveCreate::Created
        ));

        let mut store = Store::create(&target).unwrap();
        assert_eq!(count_accounts(&store), 1);
        assert!(login_bootstrap(&mut store, password));
        assert!(!sidecar.exists(), "recovered ownership sidecar is removed");
        let recovered_ownership = load_bootstrap_ownership(&store.conn).unwrap();
        assert_eq!(recovered_ownership.identity, identity);
        assert_eq!(
            std::fs::read(&bootstrap_file).unwrap(),
            password.as_bytes()
        );
    }

    #[test]
    fn provably_owned_interrupted_bootstrap_resumes_from_temp_credential() {
        let dir = TempDir::new();
        let target = dir.path.join("recover-temp.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let sidecar = ownership_sidecar_path(&target);
        let password = "recover-temp-password-0123456789abcdef0123456789abcdef";
        let temp_name = format!("{BOOTSTRAP_TEMP_PREFIX}temptest");
        let (identity, temp_path) = write_owned_sidecar_fixture(&target, password, &temp_name);

        let mut store = Store::create(&target).unwrap();
        assert!(login_bootstrap(&mut store, password));
        assert!(!sidecar.exists());
        assert!(!temp_path.exists());
        assert_eq!(
            std::fs::read(&bootstrap_file).unwrap(),
            password.as_bytes()
        );
        assert_eq!(load_bootstrap_ownership(&store.conn).unwrap().identity, identity);
    }

    #[test]
    fn owned_sidecar_with_replaced_bootstrap_file_fails_closed() {
        let dir = TempDir::new();
        let target = dir.path.join("recover-mismatch.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let sidecar = ownership_sidecar_path(&target);
        let password = "owned-password-0123456789abcdef0123456789abcdef";
        let temp_name = format!("{BOOTSTRAP_TEMP_PREFIX}gone");
        let (identity, _) = write_owned_sidecar_fixture(&target, password, &temp_name);
        let _ = identity;
        let replaced = "replaced-content-not-owned";
        std::fs::write(&bootstrap_file, replaced.as_bytes()).unwrap();
        let before = std::fs::read(&bootstrap_file).unwrap();
        let sidecar_before = std::fs::read(&sidecar).unwrap();

        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert!(!target.exists());
        assert_eq!(std::fs::read(&bootstrap_file).unwrap(), before);
        assert_eq!(std::fs::read(&sidecar).unwrap(), sidecar_before);
    }

    #[test]
    fn deferred_cleanup_removes_only_original_file_and_retries_on_restart() {
        let dir = TempDir::new();
        let target = dir.path.join("cleanup.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let mut store = Store::create(&target).unwrap();
        let password = std::fs::read_to_string(&bootstrap_file).unwrap();
        let token = store
            .login(crate::dto::accounts::LoginRequest {
                username: "admin".to_owned(),
                password: password.clone(),
            })
            .unwrap()
            .access_token;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bootstrap_file, std::fs::Permissions::from_mode(0o000))
                .unwrap();
        }
        #[cfg(not(unix))]
        {
            // Force an IO/verification refusal by replacing the file.
            std::fs::write(&bootstrap_file, b"replaced").unwrap();
        }
        let new_password = "cleanup-new-password-1";
        store
            .change_password(
                &token,
                crate::dto::accounts::ChangePasswordRequest {
                    current_password: password.clone(),
                    new_password: new_password.to_owned(),
                },
            )
            .unwrap();
        assert!(bootstrap_file.exists());
        let ownership = load_bootstrap_ownership(&store.conn).unwrap();
        assert!(ownership.cleanup_pending);
        drop(store);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bootstrap_file, std::fs::Permissions::from_mode(0o600))
                .unwrap();
            let mut reopened = Store::open(&target).unwrap();
            assert!(!bootstrap_file.exists(), "startup retry removes original");
            assert!(!load_bootstrap_ownership(&reopened.conn).unwrap().cleanup_pending);
            assert!(login_bootstrap(&mut reopened, new_password));
        }
    }

    #[test]
    fn cleanup_never_deletes_same_name_replacement() {
        let dir = TempDir::new();
        let target = dir.path.join("replacement.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        let mut store = Store::create(&target).unwrap();
        let password = std::fs::read_to_string(&bootstrap_file).unwrap();
        let token = store
            .login(crate::dto::accounts::LoginRequest {
                username: "admin".to_owned(),
                password: password.clone(),
            })
            .unwrap()
            .access_token;

        let replacement = b"unrelated replacement file";
        std::fs::write(&bootstrap_file, replacement).unwrap();
        store
            .change_password(
                &token,
                crate::dto::accounts::ChangePasswordRequest {
                    current_password: password.clone(),
                    new_password: "replacement-new-password".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(std::fs::read(&bootstrap_file).unwrap(), replacement);
        drop(store);

        let mut reopened = Store::open(&target).unwrap();
        assert_eq!(std::fs::read(&bootstrap_file).unwrap(), replacement);
        assert!(login_bootstrap(&mut reopened, "replacement-new-password"));
        assert!(load_bootstrap_ownership(&reopened.conn).unwrap().cleanup_pending);
    }

    #[test]
    fn startup_removes_matching_leftover_owner_sidecar_and_keeps_mismatched() {
        let dir = TempDir::new();
        let target = dir.path.join("leftover.sqlite3");
        let sidecar = ownership_sidecar_path(&target);
        let store = Store::create(&target).unwrap();
        let ownership = load_bootstrap_ownership(&store.conn).unwrap();
        let matching = encode_owner_sidecar(
            &ownership.identity,
            &format!("{BOOTSTRAP_TEMP_PREFIX}leftover"),
        );
        std::fs::write(&sidecar, &matching).unwrap();
        drop(store);

        let store = Store::open(&target).unwrap();
        assert!(!sidecar.exists(), "matching leftover owner sidecar is removed");
        let mismatched = encode_owner_sidecar(
            &BootstrapFileIdentity {
                sha256: "0".repeat(64),
                length: 1,
                device: None,
                inode: None,
            },
            &format!("{BOOTSTRAP_TEMP_PREFIX}other"),
        );
        std::fs::write(&sidecar, &mismatched).unwrap();
        drop(store);
        let store = Store::open(&target).unwrap();
        assert_eq!(std::fs::read(&sidecar).unwrap(), mismatched);
        drop(store);
        let _ = std::fs::remove_file(&sidecar);
    }

    #[test]
    fn create_stages_in_same_directory_and_removes_staging_file() {
        let dir = TempDir::new();
        let target = dir.path.join("store.sqlite");
        drop(Store::create(&target).unwrap());

        assert_eq!(
            directory_names(&dir.path),
            vec![
                "store.sqlite".to_owned(),
                "store.sqlite.bootstrap".to_owned()
            ]
        );
        drop(Store::open(&target).unwrap());
    }

    #[test]
    fn publish_does_not_replace_existing_path_during_race() {
        let dir = TempDir::new();
        let target = dir.path.join("raced.sqlite");
        let unrelated = Connection::open(&target).unwrap();
        unrelated
            .execute_batch(
                "CREATE TABLE unrelated (value TEXT NOT NULL);
                 INSERT INTO unrelated (value) VALUES ('keep');",
            )
            .unwrap();
        drop(unrelated);
        let before = std::fs::read(&target).unwrap();

        let (staging, mut conn) = stage_database(&target).unwrap();
        bootstrap_database(&mut conn, None).unwrap();
        drop(conn);
        assert!(!publish_staged(&staging, &target).unwrap());
        drop(staging);

        assert_eq!(std::fs::read(&target).unwrap(), before);
        assert_eq!(directory_names(&dir.path), vec!["raced.sqlite".to_owned()]);
        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }

    #[test]
    fn open_missing_database_does_not_create_it() {
        let db = TempDb::new();
        assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
        assert!(!db.path.exists());
        assert!(!adjacent_bootstrap_path(&db.path).exists());
        assert!(!ownership_sidecar_path(&db.path).exists());
    }

    #[test]
    fn existing_unrelated_database_is_rejected_without_modification() {
        for use_create in [false, true] {
            let db = TempDb::new();
            let unrelated = Connection::open(&db.path).unwrap();
            unrelated
                .execute_batch(
                    "CREATE TABLE unrelated (value TEXT NOT NULL);
                     INSERT INTO unrelated (value) VALUES ('keep');",
                )
                .unwrap();
            drop(unrelated);
            let before = std::fs::read(&db.path).unwrap();

            let result = if use_create {
                Store::create(&db.path)
            } else {
                Store::open(&db.path)
            };
            assert_eq!(result.err(), Some(Error::Storage));
            assert_eq!(std::fs::read(&db.path).unwrap(), before);
            assert!(!adjacent_bootstrap_path(&db.path).exists());

            let check = Connection::open(&db.path).unwrap();
            let value: String = check
                .query_row("SELECT value FROM unrelated", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, "keep");
            let tables: i64 = check
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'audit'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0);
        }
    }

    #[test]
    fn empty_existing_file_is_not_bootstrapped() {
        let db = TempDb::new();
        std::fs::write(&db.path, b"").unwrap();
        assert_eq!(Store::create(&db.path).err(), Some(Error::Storage));
        assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
        assert_eq!(std::fs::read(&db.path).unwrap(), Vec::<u8>::new());
        assert!(!adjacent_bootstrap_path(&db.path).exists());
    }

    #[test]
    fn legacy_token_schema_is_rejected_without_migration_or_modification() {
        for use_create in [false, true] {
            let db = TempDb::new();
            let legacy = Connection::open(&db.path).unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE tokens (
                        token_digest TEXT PRIMARY KEY NOT NULL,
                        principal_id TEXT NOT NULL,
                        roles TEXT NOT NULL,
                        scopes TEXT NOT NULL,
                        active INTEGER NOT NULL
                    );
                    CREATE TABLE audit (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        event TEXT NOT NULL,
                        request_id TEXT NOT NULL,
                        principal_id TEXT,
                        run_id TEXT,
                        at INTEGER NOT NULL,
                        error_code TEXT,
                        stage TEXT,
                        cause TEXT
                    );",
                )
                .unwrap();
            legacy
                .pragma_update(None, "application_id", APPLICATION_ID)
                .unwrap();
            legacy.pragma_update(None, "user_version", 1).unwrap();
            drop(legacy);
            let before = std::fs::read(&db.path).unwrap();

            let result = if use_create {
                Store::create(&db.path)
            } else {
                Store::open(&db.path)
            };
            assert_eq!(result.err(), Some(Error::Storage));
            assert_eq!(std::fs::read(&db.path).unwrap(), before);
            assert!(!adjacent_bootstrap_path(&db.path).exists());

            let check = Connection::open(&db.path).unwrap();
            assert_eq!(pragma(&check, "user_version"), 1);
            let tokens: i64 = check
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'tokens'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(tokens, 1);
        }
    }

    #[test]
    fn missing_table_column_constraint_trigger_or_ownership_is_rejected() {
        let cases: Vec<(&str, fn(&Connection))> = vec![
            ("missing table", |conn| {
                conn.execute_batch("DROP TABLE run_pairs;").unwrap();
            }),
            ("missing column", |conn| {
                conn.execute_batch(
                    "DROP TABLE users;
                     CREATE TABLE users (
                        user_id TEXT PRIMARY KEY NOT NULL,
                        username TEXT NOT NULL UNIQUE,
                        role TEXT NOT NULL,
                        enabled INTEGER NOT NULL,
                        password_hash TEXT NOT NULL,
                        is_bootstrap INTEGER NOT NULL DEFAULT 0
                     );",
                )
                .unwrap();
            }),
            ("missing constraint", |conn| {
                conn.execute_batch(
                    "DROP TABLE run_pairs;
                     CREATE TABLE run_pairs (
                        run_id TEXT NOT NULL,
                        pair_id TEXT NOT NULL,
                        native_rank INTEGER,
                        status TEXT NOT NULL,
                        fully_explained INTEGER NOT NULL,
                        left_submission_id TEXT NOT NULL,
                        right_submission_id TEXT NOT NULL,
                        evidence_count INTEGER NOT NULL,
                        pair_record TEXT NOT NULL,
                        evidence TEXT NOT NULL,
                        PRIMARY KEY (run_id, pair_id)
                     );",
                )
                .unwrap();
            }),
            ("missing audit trigger", |conn| {
                conn.execute_batch("DROP TRIGGER audit_no_update;").unwrap();
            }),
            ("missing queue trigger", |conn| {
                conn.execute_batch("DROP TRIGGER queue_runs_preserve_immutable;")
                    .unwrap();
            }),
            ("missing queue lifecycle trigger", |conn| {
                conn.execute_batch("DROP TRIGGER queue_runs_lifecycle_preserve;")
                    .unwrap();
            }),
            ("missing ownership record", |conn| {
                conn.execute_batch("DELETE FROM bootstrap_ownership;").unwrap();
            }),
        ];

        for (label, mutate) in cases {
            let db = TempDb::new();
            drop(Store::create(&db.path).unwrap());
            {
                let conn = Connection::open(&db.path).unwrap();
                mutate(&conn);
            }
            let before = std::fs::read(&db.path).unwrap();
            assert_eq!(
                Store::open(&db.path).err(),
                Some(Error::Storage),
                "{label} must be rejected"
            );
            assert_eq!(Store::create(&db.path).err(), Some(Error::Storage), "{label}");
            assert_eq!(std::fs::read(&db.path).unwrap(), before, "{label}");
        }
    }

    #[test]
    fn wrong_schema_version_and_application_id_are_rejected() {
        for (name, value) in [("user_version", SCHEMA_VERSION + 1), ("application_id", 0)] {
            let db = TempDb::new();
            drop(Store::create(&db.path).unwrap());
            let conn = Connection::open(&db.path).unwrap();
            conn.pragma_update(None, name, value).unwrap();
            drop(conn);
            assert_eq!(Store::open(&db.path).err(), Some(Error::Storage));
            assert_eq!(Store::create(&db.path).err(), Some(Error::Storage));
        }
    }

    #[test]
    fn version_three_rejects_version_two_database_without_modification() {
        let dir = TempDir::new();
        let target = dir.path.join("old-v2.sqlite3");
        let bootstrap_file = adjacent_bootstrap_path(&target);
        drop(Store::create(&target).unwrap());
        {
            let conn = Connection::open(&target).unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
            conn.execute_batch(
                "INSERT INTO audit (event, request_id, at) VALUES ('old_event', 'old-req', 1);",
            )
            .unwrap();
        }
        let before = std::fs::read(&target).unwrap();
        let bootstrap_before = std::fs::read(&bootstrap_file).unwrap();
        let sidecar = append_suffix(&target, "-journal");
        std::fs::write(&sidecar, b"hot journal must remain untouched").unwrap();

        assert_eq!(Store::open(&target).err(), Some(Error::Storage));
        assert_eq!(Store::create(&target).err(), Some(Error::Storage));
        assert_eq!(std::fs::read(&target).unwrap(), before);
        assert_eq!(std::fs::read(&bootstrap_file).unwrap(), bootstrap_before);
        assert_eq!(
            std::fs::read(&sidecar).unwrap(),
            b"hot journal must remain untouched"
        );
        std::fs::remove_file(&sidecar).unwrap();
        let check = Connection::open(&target).unwrap();
        assert_eq!(pragma(&check, "user_version"), 2);
        assert_eq!(pragma(&check, "application_id"), APPLICATION_ID);
        let rows: i64 = check
            .query_row(
                "SELECT COUNT(*) FROM audit WHERE event = 'old_event'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn detection_failure_audits_once_and_projects_exact_detail() {
        use crate::dto::{
            DiagnosticCause, DiagnosticInvariant, ErrorDiagnostic,
        };
        let store = Store::create(Path::new(":memory:")).unwrap();

        let core = ErrorDiagnostic::new(
            DiagnosticCause::CoreOutputInvariantFailed,
            Some(DiagnosticInvariant::PairIdentity),
            Some("run-1".to_owned()),
            Some("pair-1".to_owned()),
        );
        let error = store.detection_failure("req-sync-core", Some("alice"), core.clone());
        let Error::Detection(detail) = error else {
            panic!("expected Error::Detection");
        };
        assert_eq!(detail.code.0, "core_output_invalid");
        assert_eq!(detail.message, "core output invalid");
        assert_eq!(detail.request_id.0, "req-sync-core");
        assert_eq!(detail.field_errors, None);
        assert_eq!(detail.diagnostic, Some(core));

        let evidence = ErrorDiagnostic::new(
            DiagnosticCause::EvidenceVerificationFailed,
            None,
            Some("run-2".to_owned()),
            Some("pair-2".to_owned()),
        );
        let error = store.detection_failure("req-sync-evidence", None, evidence.clone());
        let Error::Detection(detail) = error else {
            panic!("expected Error::Detection");
        };
        assert_eq!(detail.code.0, "internal_error");
        assert_eq!(detail.message, "internal error");
        assert_eq!(detail.diagnostic, Some(evidence));

        let transient = ErrorDiagnostic::new(
            DiagnosticCause::StorageUnavailable,
            None,
            Some("run-3".to_owned()),
            None,
        );
        let error = store.detection_failure("req-sync-transient", Some("bob"), transient.clone());
        let Error::Detection(detail) = error else {
            panic!("expected Error::Detection");
        };
        assert_eq!(detail.diagnostic, Some(transient));
        assert!(detail.diagnostic.as_ref().unwrap().retryable);

        let rows: Vec<(
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = store
            .conn
            .prepare(
                "SELECT event, request_id, principal_id, run_id, pair_id, \
                        error_code, stage, cause, invariant \
                 FROM audit ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "detection_failed");
        assert_eq!(rows[0].1, "req-sync-core");
        assert_eq!(rows[0].2.as_deref(), Some("alice"));
        assert_eq!(rows[0].3.as_deref(), Some("run-1"));
        assert_eq!(rows[0].4.as_deref(), Some("pair-1"));
        assert_eq!(rows[0].5.as_deref(), Some("core_output_invalid"));
        assert_eq!(rows[0].6.as_deref(), Some("core_output_validation"));
        assert_eq!(rows[0].7.as_deref(), Some("core_output_invariant_failed"));
        assert_eq!(rows[0].8.as_deref(), Some("pair_identity"));
        assert_eq!(rows[1].0, "evidence_verification_failed");
        assert_eq!(rows[1].1, "req-sync-evidence");
        assert_eq!(rows[1].2, None);
        assert_eq!(rows[1].3.as_deref(), Some("run-2"));
        assert_eq!(rows[1].4.as_deref(), Some("pair-2"));
        assert_eq!(rows[1].5.as_deref(), Some("internal_error"));
        assert_eq!(rows[1].8, None);
        assert_eq!(rows[2].0, "detection_failed");
        assert_eq!(rows[2].2.as_deref(), Some("bob"));
        assert_eq!(rows[2].4, None);
        assert_eq!(rows[2].6.as_deref(), Some("persistence"));
        assert_eq!(rows[2].7.as_deref(), Some("storage_unavailable"));
    }

    #[test]
    fn detection_failure_logs_content_free_fallback_when_audit_unavailable() {
        use crate::dto::{DiagnosticCause, ErrorDiagnostic};
        let store = Store::create(Path::new(":memory:")).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER block_audit BEFORE INSERT ON audit
                 BEGIN
                     SELECT RAISE(ABORT, 'audit unavailable');
                 END;",
            )
            .unwrap();
        let diagnostic = ErrorDiagnostic::new(
            DiagnosticCause::StorageUnavailable,
            None,
            Some("run-fallback".to_owned()),
            Some("pair-fallback".to_owned()),
        );
        let _ = take_operational_logs();
        let error = store.detection_failure("req-fallback", Some("actor-1"), diagnostic.clone());
        let Error::Detection(detail) = error else {
            panic!("expected Error::Detection");
        };
        assert_eq!(detail.request_id.0, "req-fallback");
        assert_eq!(detail.diagnostic, Some(diagnostic));
        assert_eq!(count(&store), 0);
        let emitted = take_operational_logs();
        assert_eq!(
            emitted,
            vec![
                "operational_log event=detection_failed request_id=req-fallback code=internal_error \
                 stage=persistence cause=storage_unavailable invariant=- retryable=true \
                 run_id=run-fallback pair_id=pair-fallback"
                    .to_owned()
            ]
        );

        let line = operational_failure_line(
            "detection_failed",
            "req-fallback",
            "internal_error",
            "persistence",
            "storage_unavailable",
            None,
            true,
            Some("run-fallback"),
            Some("pair-fallback"),
        );
        assert_eq!(line, emitted[0]);
        let sanitized = operational_failure_line(
            "detection_failed",
            "req\ninject",
            "internal_error",
            "persistence",
            "storage_unavailable",
            None,
            true,
            None,
            None,
        );
        assert!(sanitized.contains("request_id=req?inject"));
        assert!(!sanitized.contains("req\ninject"));

        let first = store.new_failure_request_id().unwrap();
        let second = store.new_failure_request_id().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|value| value.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn audit_constraints_reject_invalid_failure_tuples() {
        let store = Store::create(Path::new(":memory:")).unwrap();
        for sql in [
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause) \
             VALUES ('e', 'r', 1, 'internal_error', 'persistence', 'serialization_failed')",
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause, invariant) \
             VALUES ('e', 'r', 1, 'internal_error', 'persistence', 'storage_corrupt', 'pair_identity')",
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause) \
             VALUES ('e', 'r', 1, 'core_output_invalid', 'core_output_validation', 'core_output_invariant_failed')",
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause, invariant) \
             VALUES ('e', 'r', 1, 'core_output_invalid', 'core_output_validation', 'core_output_invariant_failed', 'not_allowlisted')",
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause, invariant) \
             VALUES ('e', 'r', 1, 'internal_error', 'queue', 'queue_io_failed', 'pair_identity')",
            "INSERT INTO audit (event, request_id, at, error_code, stage, cause) \
             VALUES ('e', 'r', 1, 'internal_error', 'execution', 'core_execution_failed')",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        assert_eq!(count(&store), 0);
    }
}
