//! Durable bounded single-worker run queue and startup recovery.
//!
//! This module is an internal server library boundary, not HTTP. A run is one
//! comparison batch owned by the authenticated account that created it. The
//! queue record stores the immutable submitted request payload, the response
//! manifest summary, the pending Core-prepared version manifest, the prepared
//! exclusion ledger, the verified input snapshot hash, and the exact accepted
//! context bound to the native Core effective analysis context in a single row.
//!
//! # Scheduler exclusivity precondition
//!
//! Recovery and claiming are trusted worker operations. The caller MUST own
//! single-scheduler exclusivity across startup recovery, every `claim_next`
//! call, and the entire execution of each claimed job (including while that
//! job is `running`). Database transactions serialize individual state changes
//! but do NOT guarantee this exclusion: another connection could otherwise
//! recover a live claim and then claim another job. No lock file is used;
//! enforcing the exclusive single scheduler is the caller's responsibility.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::dto::accounts::{Role, User};
use crate::dto::{
    CandidatePolicy, ExclusionLedger, ManifestSummary, MediaType, Mode, NonEmptyString,
    RunCreateRequest, RunState, ScalarValue, SharedSource, SharedSourceSummary, SubmissionInput,
    VersionManifest,
};
use crate::foundation::{self, Error, Store};
use crate::policy::Rejection;

/// Maximum number of accepted runs waiting for the single worker.
pub const MAX_WAITING: i64 = 8;

const STATE_ACCEPTED: &str = "accepted";
const STATE_RUNNING: &str = "running";
const STATE_COMPLETED: &str = "completed";
const STATE_FAILED: &str = "failed";

/// Redacted message emitted for persisted run failures.
pub(crate) const FAILURE_INTERNAL_MESSAGE: &str = "internal error";
/// Redacted message emitted for persisted Core-output invariant failures.
pub(crate) const FAILURE_CORE_OUTPUT_MESSAGE: &str = "core output invalid";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    Accepted,
    Running,
    Completed,
    Failed,
}

impl QueueState {
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            STATE_ACCEPTED => Ok(Self::Accepted),
            STATE_RUNNING => Ok(Self::Running),
            STATE_COMPLETED => Ok(Self::Completed),
            STATE_FAILED => Ok(Self::Failed),
            _ => Err(Error::Storage),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => STATE_ACCEPTED,
            Self::Running => STATE_RUNNING,
            Self::Completed => STATE_COMPLETED,
            Self::Failed => STATE_FAILED,
        }
    }

    pub const fn wire_state(self) -> RunState {
        match self {
            Self::Accepted => RunState::Accepted,
            Self::Running => RunState::Running,
            Self::Completed => RunState::Completed,
            Self::Failed => RunState::Failed,
        }
    }
}

/// Persisted lifecycle failure of a run, including correlation metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    pub code: String,
    pub stage: String,
    pub cause: String,
    pub invariant: Option<String>,
    pub pair_id: Option<String>,
    pub retryable: bool,
    pub request_id: String,
    pub at: i64,
}

/// Validate that failure fields form an exact allowlisted mapping row.
///
/// This is used before every insert/update and again when decoding a stored
/// row so no invalid failure tuple can be persisted or projected.
fn validate_failure(failure: &RunFailure) -> Result<(), Error> {
    use crate::dto::{DiagnosticCause, DiagnosticInvariant};
    if failure.request_id.is_empty() {
        return Err(Error::Storage);
    }
    if failure.pair_id.as_deref().is_some_and(str::is_empty) {
        return Err(Error::Storage);
    }
    let cause = failure
        .cause
        .parse::<DiagnosticCause>()
        .map_err(|_| Error::Storage)?;
    let invariant = match failure.invariant.as_deref() {
        Some(value) => Some(
            value
                .parse::<DiagnosticInvariant>()
                .map_err(|_| Error::Storage)?,
        ),
        None => None,
    };
    let diagnostic = crate::dto::ErrorDiagnostic::new(cause, invariant, None, None);
    if diagnostic.stage.as_str() != failure.stage.as_str()
        || diagnostic.retryable != failure.retryable
        || diagnostic.code() != failure.code.as_str()
    {
        return Err(Error::Storage);
    }
    if cause == DiagnosticCause::CoreOutputInvariantFailed {
        if invariant.is_none() {
            return Err(Error::Storage);
        }
    } else if invariant.is_some() || failure.code != "internal_error" {
        return Err(Error::Storage);
    }
    Ok(())
}

fn emit_failure_fallback_optional(event: &str, run_id: Option<&str>, failure: &RunFailure) {
    let line = foundation::operational_failure_line(
        event,
        &failure.request_id,
        &failure.code,
        &failure.stage,
        &failure.cause,
        failure.invariant.as_deref(),
        failure.retryable,
        run_id,
        failure.pair_id.as_deref(),
    );
    foundation::emit_operational_failure(&line);
}

fn emit_failure_fallback(event: &str, run_id: &str, failure: &RunFailure) {
    emit_failure_fallback_optional(event, Some(run_id), failure);
}

/// Terminal failure tuple written inside a transaction that has not committed
/// yet. If the transaction commit fails, these tuples are logged and returned
/// as correlated detection failures because the persisted audit rows are gone.
struct StagedFailure {
    event: &'static str,
    run_id: String,
    failure: RunFailure,
}

/// Exact immutable accepted context persisted at acceptance and compared
/// against the native Core handoff at result ingestion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AcceptedContext {
    pub schema_version: String,
    pub policy_version: String,
    pub run_id: String,
    pub cohort_id: String,
    pub assignment_id: String,
    pub included_cohort_ids: Vec<String>,
    pub cross_cohort_authorization_id: Option<String>,
    pub mode: Mode,
    pub candidate_policy: Option<CandidatePolicy>,
    pub languages: Option<Vec<String>>,
    pub submissions: Vec<AcceptedSubmission>,
    pub shared_sources: Option<Vec<AcceptedSharedSource>>,
    pub versions: AcceptedVersionManifest,
    pub input_snapshot_sha256: String,
    pub analysis_context: AcceptedAnalysisContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedSubmission {
    pub submission_id: String,
    pub author_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedSharedSource {
    pub registry_id: String,
    pub provenance: String,
    pub files: Vec<AcceptedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedFile {
    pub file_id: String,
    pub path: String,
    pub media_type: MediaType,
    pub content_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedNamedParameter {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedAnalysisContext {
    pub version: String,
    pub sha256: String,
}

/// Serializer-friendly mirror of the trusted Core version manifest bound to
/// acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedVersionManifest {
    pub input_snapshot_sha256: String,
    pub pipeline_version: String,
    pub normalization_versions: Vec<String>,
    pub chunking_version: String,
    pub candidate_index_version: Option<String>,
    pub candidate_index_parameters: Vec<AcceptedNamedParameter>,
    pub encoder_artifact_id: String,
    pub encoder_artifact_sha256: String,
    pub tokenizer_revision: String,
    pub calibration_version: Option<String>,
    pub threshold_policy_version: String,
    pub configuration_version: String,
    pub random_seed: u64,
    pub runtime_version: String,
    pub handoff_version: String,
}

impl AcceptedVersionManifest {
    pub(crate) fn from_core(versions: &homework_core::VersionManifest) -> Self {
        Self {
            input_snapshot_sha256: versions.input_snapshot_sha256.clone(),
            pipeline_version: versions.pipeline_version.clone(),
            normalization_versions: versions.normalization_versions.clone(),
            chunking_version: versions.chunking_version.clone(),
            candidate_index_version: versions.candidate_index_version.clone(),
            candidate_index_parameters: versions
                .candidate_index_parameters
                .iter()
                .map(|parameter| AcceptedNamedParameter {
                    name: parameter.name.clone(),
                    value: parameter.value.clone(),
                })
                .collect(),
            encoder_artifact_id: versions.encoder_artifact_id.clone(),
            encoder_artifact_sha256: versions.encoder_artifact_sha256.clone(),
            tokenizer_revision: versions.tokenizer_revision.clone(),
            calibration_version: versions.calibration_version.clone(),
            threshold_policy_version: versions.threshold_policy_version.clone(),
            configuration_version: versions.configuration_version.clone(),
            random_seed: versions.random_seed,
            runtime_version: versions.runtime_version.clone(),
            handoff_version: versions.handoff_version.clone(),
        }
    }

    pub(crate) fn matches_core(&self, versions: &homework_core::VersionManifest) -> bool {
        self.input_snapshot_sha256 == versions.input_snapshot_sha256
            && self.pipeline_version == versions.pipeline_version
            && self.normalization_versions == versions.normalization_versions
            && self.chunking_version == versions.chunking_version
            && self.candidate_index_version == versions.candidate_index_version
            && self.candidate_index_parameters.len() == versions.candidate_index_parameters.len()
            && self
                .candidate_index_parameters
                .iter()
                .zip(&versions.candidate_index_parameters)
                .all(|(accepted, core)| {
                    accepted.name == core.name && accepted.value == core.value
                })
            && self.encoder_artifact_id == versions.encoder_artifact_id
            && self.encoder_artifact_sha256 == versions.encoder_artifact_sha256
            && self.tokenizer_revision == versions.tokenizer_revision
            && self.calibration_version == versions.calibration_version
            && self.threshold_policy_version == versions.threshold_policy_version
            && self.configuration_version == versions.configuration_version
            && self.random_seed == versions.random_seed
            && self.runtime_version == versions.runtime_version
            && self.handoff_version == versions.handoff_version
    }
}

/// Accepted queue record summary returned by acceptance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedRun {
    pub run_id: String,
    pub acceptance_seq: i64,
}

/// Job claimed by the single worker for execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    pub run_id: String,
    pub owner_id: String,
    pub payload: Vec<u8>,
    pub manifest: Vec<u8>,
    pub versions: Vec<u8>,
    pub exclusions: Vec<u8>,
    pub input_snapshot_sha256: String,
    pub accepted_at: i64,
    pub started_at: i64,
}

/// Run interrupted by restart recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedRun {
    pub run_id: String,
    pub failure_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub interrupted: Vec<InterruptedRun>,
}

/// Immutable data required to accept one run into the queue.
pub(crate) struct NewRun<'a> {
    pub run_id: &'a str,
    pub owner_id: &'a str,
    pub manifest: &'a [u8],
    pub payload: &'a [u8],
    pub versions: &'a [u8],
    pub exclusions: &'a [u8],
    pub input_snapshot_sha256: &'a str,
    pub accepted_context: &'a [u8],
    pub request_id: &'a str,
    pub at: i64,
}

/// Stored run row needed for run detail reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredRun {
    pub run_id: String,
    pub state: QueueState,
    pub manifest: Vec<u8>,
    pub versions: Vec<u8>,
    pub exclusions: Vec<u8>,
    pub accepted_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub failure: Option<RunFailure>,
}

/// Minimal run state snapshot needed by result commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommitContext {
    pub state: QueueState,
    pub input_snapshot_sha256: String,
    pub accepted_context: Vec<u8>,
}

/// Create the queue table, constraints, and immutability protections.
pub(crate) fn init(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS queue_runs (
            run_id TEXT PRIMARY KEY NOT NULL CHECK (length(run_id) > 0),
            acceptance_seq INTEGER NOT NULL UNIQUE,
            owner_id TEXT NOT NULL CHECK (length(owner_id) > 0),
            state TEXT NOT NULL CHECK (state IN ('accepted', 'running', 'completed', 'failed')),
            manifest BLOB NOT NULL,
            payload BLOB NOT NULL,
            versions BLOB NOT NULL,
            exclusions BLOB NOT NULL,
            input_snapshot_sha256 TEXT NOT NULL CHECK (length(input_snapshot_sha256) = 64),
            accepted_context BLOB NOT NULL CHECK (length(accepted_context) > 0),
            request_id TEXT NOT NULL,
            accepted_at INTEGER NOT NULL,
            started_at INTEGER,
            finished_at INTEGER,
            failure_code TEXT,
            failure_stage TEXT,
            failure_cause TEXT,
            failure_invariant TEXT,
            failure_pair_id TEXT,
            failure_retryable INTEGER,
            failure_request_id TEXT,
            failure_at INTEGER,
            CHECK (
                (state = 'accepted'
                    AND started_at IS NULL
                    AND finished_at IS NULL
                    AND failure_code IS NULL
                    AND failure_stage IS NULL
                    AND failure_cause IS NULL
                    AND failure_invariant IS NULL
                    AND failure_pair_id IS NULL
                    AND failure_retryable IS NULL
                    AND failure_request_id IS NULL
                    AND failure_at IS NULL)
                OR
                (state = 'running'
                    AND started_at IS NOT NULL
                    AND finished_at IS NULL
                    AND failure_code IS NULL
                    AND failure_stage IS NULL
                    AND failure_cause IS NULL
                    AND failure_invariant IS NULL
                    AND failure_pair_id IS NULL
                    AND failure_retryable IS NULL
                    AND failure_request_id IS NULL
                    AND failure_at IS NULL)
                OR
                (state = 'completed'
                    AND started_at IS NOT NULL
                    AND finished_at IS NOT NULL
                    AND failure_code IS NULL
                    AND failure_stage IS NULL
                    AND failure_cause IS NULL
                    AND failure_invariant IS NULL
                    AND failure_pair_id IS NULL
                    AND failure_retryable IS NULL
                    AND failure_request_id IS NULL
                    AND failure_at IS NULL)
                OR
                (state = 'failed'
                    AND finished_at IS NOT NULL
                    AND failure_code IS NOT NULL
                    AND failure_stage IS NOT NULL
                    AND failure_cause IS NOT NULL
                    AND failure_retryable IS NOT NULL
                    AND failure_retryable IN (0, 1)
                    AND failure_request_id IS NOT NULL
                    AND failure_at IS NOT NULL
                    AND failure_at = finished_at
                    AND (failure_pair_id IS NULL OR length(failure_pair_id) > 0)
                    AND (
                        (failure_code = 'core_output_invalid'
                            AND failure_stage = 'core_output_validation'
                            AND failure_cause = 'core_output_invariant_failed'
                            AND failure_invariant IS NOT NULL
                            AND failure_invariant IN (
                                'pair_identity', 'pair_orientation', 'duplicate_pair',
                                'raw_similarity_invalid', 'cohort_relative_invalid',
                                'risk_variant_invalid', 'fully_explained_invalid',
                                'evidence_span_bounds', 'evidence_span_invalid',
                                'evidence_hash_mismatch', 'evidence_length_mismatch',
                                'evidence_location_invalid', 'evidence_uniqueness',
                                'evidence_match_invalid', 'coverage_mismatch',
                                'manifest_summary_invalid', 'exclusion_invalid',
                                'version_incomplete', 'ordering_invalid',
                                'model_output_invalid', 'payload_invariant_invalid'
                            )
                            AND failure_retryable = 0)
                        OR
                        (failure_code = 'internal_error'
                            AND failure_invariant IS NULL
                            AND (
                                (failure_stage = 'configuration'
                                    AND failure_cause = 'invalid_configuration'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'persistence'
                                    AND failure_cause = 'storage_unavailable'
                                    AND failure_retryable = 1)
                                OR (failure_stage = 'persistence'
                                    AND failure_cause = 'storage_corrupt'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'persistence'
                                    AND failure_cause = 'transaction_failed'
                                    AND failure_retryable = 1)
                                OR (failure_stage = 'queue'
                                    AND failure_cause = 'queue_io_failed'
                                    AND failure_retryable = 1)
                                OR (failure_stage = 'execution'
                                    AND failure_cause = 'worker_interrupted'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'core_execution'
                                    AND failure_cause = 'core_execution_failed'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'response_projection'
                                    AND failure_cause = 'evidence_verification_failed'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'response_projection'
                                    AND failure_cause = 'serialization_failed'
                                    AND failure_retryable = 0)
                                OR (failure_stage = 'server'
                                    AND failure_cause = 'unexpected_failure'
                                    AND failure_retryable = 0)
                            ))
                    ))
            )
        );

        CREATE UNIQUE INDEX IF NOT EXISTS queue_runs_one_running
            ON queue_runs (state)
            WHERE state = 'running';

        CREATE INDEX IF NOT EXISTS queue_runs_waiting_order
            ON queue_runs (state, acceptance_seq, run_id);

        CREATE TRIGGER IF NOT EXISTS queue_runs_preserve_immutable
        BEFORE UPDATE OF
            run_id,
            acceptance_seq,
            owner_id,
            manifest,
            payload,
            versions,
            exclusions,
            input_snapshot_sha256,
            accepted_context,
            request_id,
            accepted_at
        ON queue_runs
        BEGIN
            SELECT RAISE(ABORT, 'queue run immutable field');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_runs_state_transitions
        BEFORE UPDATE OF state ON queue_runs
        WHEN NOT (
            (OLD.state = 'accepted' AND NEW.state IN ('running', 'failed'))
            OR (OLD.state = 'running' AND NEW.state IN ('completed', 'failed'))
        )
        BEGIN
            SELECT RAISE(ABORT, 'queue run state transition');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_runs_lifecycle_preserve
        BEFORE UPDATE OF
            started_at,
            finished_at,
            failure_code,
            failure_stage,
            failure_cause,
            failure_invariant,
            failure_pair_id,
            failure_retryable,
            failure_request_id,
            failure_at
        ON queue_runs
        WHEN (OLD.started_at IS NOT NULL AND NEW.started_at IS NOT OLD.started_at)
            OR (OLD.finished_at IS NOT NULL AND NEW.finished_at IS NOT OLD.finished_at)
            OR (OLD.failure_code IS NOT NULL AND NEW.failure_code IS NOT OLD.failure_code)
            OR (OLD.failure_stage IS NOT NULL AND NEW.failure_stage IS NOT OLD.failure_stage)
            OR (OLD.failure_cause IS NOT NULL AND NEW.failure_cause IS NOT OLD.failure_cause)
            OR (OLD.failure_invariant IS NOT NULL AND NEW.failure_invariant IS NOT OLD.failure_invariant)
            OR (OLD.failure_pair_id IS NOT NULL AND NEW.failure_pair_id IS NOT OLD.failure_pair_id)
            OR (OLD.failure_retryable IS NOT NULL AND NEW.failure_retryable IS NOT OLD.failure_retryable)
            OR (OLD.failure_request_id IS NOT NULL AND NEW.failure_request_id IS NOT OLD.failure_request_id)
            OR (OLD.failure_at IS NOT NULL AND NEW.failure_at IS NOT OLD.failure_at)
            OR (OLD.state = 'failed'
                AND (NEW.failure_code IS NOT OLD.failure_code
                    OR NEW.failure_stage IS NOT OLD.failure_stage
                    OR NEW.failure_cause IS NOT OLD.failure_cause
                    OR NEW.failure_invariant IS NOT OLD.failure_invariant
                    OR NEW.failure_pair_id IS NOT OLD.failure_pair_id
                    OR NEW.failure_retryable IS NOT OLD.failure_retryable
                    OR NEW.failure_request_id IS NOT OLD.failure_request_id
                    OR NEW.failure_at IS NOT OLD.failure_at))
        BEGIN
            SELECT RAISE(ABORT, 'queue run lifecycle field');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_runs_retained
        BEFORE DELETE ON queue_runs
        BEGIN
            SELECT RAISE(ABORT, 'queue run retained');
        END;
        "#,
    )?;
    Ok(())
}

/// Authenticate a request token and record authentication failure audit rows.
///
/// Returns `Error::Denied(Rejection::Unauthenticated)` on failure after
/// writing the correlated audit record inside `tx`. The caller MUST commit the
/// transaction to preserve that audit record.
pub(crate) fn authenticate_audited(
    tx: &Transaction<'_>,
    token: &str,
    request_id: &str,
    at: i64,
) -> Result<User, Error> {
    match crate::identity::authenticate(tx, token) {
        Ok(user) => Ok(user),
        Err(error @ Error::Denied(Rejection::Unauthenticated)) => {
            crate::identity::audit_auth_failure(tx, token, request_id, None, at)?;
            Err(error)
        }
        Err(other) => Err(other),
    }
}

/// Accept one validated run inside the caller's immediate transaction.
///
/// Duplicate `run_id` wins over queue capacity. When capacity is exhausted the
/// saturation audit is written in the same transaction and the caller must
/// commit it before returning the denial. A duplicate writes nothing and is
/// not audited.
pub(crate) fn accept_in_tx(
    tx: &Transaction<'_>,
    run: &NewRun<'_>,
) -> Result<AcceptedRun, Error> {
    let duplicate: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE run_id = ?1)",
        params![run.run_id],
        |row| row.get(0),
    )?;
    if duplicate != 0 {
        return Err(Error::Denied(Rejection::DuplicateRunId));
    }

    let waiting: i64 = tx.query_row(
        "SELECT COUNT(*) FROM queue_runs WHERE state = ?1",
        params![STATE_ACCEPTED],
        |row| row.get(0),
    )?;
    if waiting >= MAX_WAITING {
        foundation::audit(
            tx,
            "queue_saturated",
            run.request_id,
            Some(run.owner_id),
            Some(run.run_id),
            run.at,
        )?;
        return Err(Error::Denied(Rejection::QueueSaturated));
    }

    let acceptance_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(acceptance_seq), 0) + 1 FROM queue_runs",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO queue_runs (
            run_id,
            acceptance_seq,
            owner_id,
            state,
            manifest,
            payload,
            versions,
            exclusions,
            input_snapshot_sha256,
            accepted_context,
            request_id,
            accepted_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            run.run_id,
            acceptance_seq,
            run.owner_id,
            STATE_ACCEPTED,
            run.manifest,
            run.payload,
            run.versions,
            run.exclusions,
            run.input_snapshot_sha256,
            run.accepted_context,
            run.request_id,
            run.at,
        ],
    )?;
    foundation::audit(
        tx,
        "run_accepted",
        run.request_id,
        Some(run.owner_id),
        Some(run.run_id),
        run.at,
    )?;

    Ok(AcceptedRun {
        run_id: run.run_id.to_owned(),
        acceptance_seq,
    })
}

fn stored_blob(value: rusqlite::types::Value) -> Option<Vec<u8>> {
    match value {
        rusqlite::types::Value::Blob(bytes) => Some(bytes),
        rusqlite::types::Value::Text(text) => Some(text.into_bytes()),
        _ => None,
    }
}

fn stored_text(value: rusqlite::types::Value) -> Option<String> {
    match value {
        rusqlite::types::Value::Text(text) => Some(text),
        rusqlite::types::Value::Blob(bytes) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn is_lowercase_sha256_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn languages_match(
    request_languages: &Option<Vec<NonEmptyString>>,
    accepted: &Option<Vec<String>>,
) -> bool {
    match (request_languages, accepted) {
        (None, None) => true,
        (Some(request), Some(accepted)) => {
            request.len() == accepted.len()
                && request
                    .iter()
                    .zip(accepted)
                    .all(|(left, right)| left.0 == *right)
        }
        _ => false,
    }
}

fn shared_sources_match_request(
    request_sources: &Option<Vec<SharedSource>>,
    accepted_sources: &Option<Vec<AcceptedSharedSource>>,
) -> bool {
    match (request_sources, accepted_sources) {
        (None, None) => true,
        (Some(request), Some(accepted)) => {
            request.len() == accepted.len()
                && request.iter().zip(accepted).all(|(left, right)| {
                    left.registry_id.0 == right.registry_id
                        && crate::runs::provenance_literal(left.provenance) == right.provenance
                        && left.files.len() == right.files.len()
                        && left.files.iter().zip(&right.files).all(|(file, accepted)| {
                            file.file_id.0 == accepted.file_id
                                && file.path.0 == accepted.path
                                && file.media_type == accepted.media_type
                                && file.content_sha256.0 == accepted.content_sha256
                        })
                })
        }
        _ => false,
    }
}

fn shared_sources_match_summary(
    summary_sources: &Option<Vec<SharedSourceSummary>>,
    accepted_sources: &Option<Vec<AcceptedSharedSource>>,
) -> bool {
    match (summary_sources, accepted_sources) {
        (None, None) => true,
        (Some(summary), Some(accepted)) => {
            summary.len() == accepted.len()
                && summary.iter().zip(accepted).all(|(left, right)| {
                    left.registry_id.0 == right.registry_id
                        && crate::runs::provenance_literal(left.provenance) == right.provenance
                        && left.file_count == right.files.len() as u64
                })
        }
        _ => false,
    }
}

fn request_submissions_match(
    request_submissions: &[SubmissionInput],
    accepted_submissions: &[AcceptedSubmission],
) -> bool {
    if request_submissions.len() != accepted_submissions.len() {
        return false;
    }
    let mut accepted_by_id = std::collections::BTreeMap::new();
    for submission in accepted_submissions {
        if accepted_by_id
            .insert(
                submission.submission_id.as_str(),
                submission.author_key.as_deref(),
            )
            .is_some()
        {
            return false;
        }
    }
    request_submissions.iter().all(|submission| {
        accepted_by_id
            .get(submission.submission_id.0.as_str())
            .is_some_and(|author_key| {
                *author_key == submission.author_key.as_ref().map(|key| key.0.as_str())
            })
    })
}

fn pending_versions_match(
    pending: &VersionManifest,
    accepted: &AcceptedVersionManifest,
) -> bool {
    pending.input_snapshot_sha256.0 == accepted.input_snapshot_sha256
        && pending.pipeline_version.0 == accepted.pipeline_version
        && pending.normalization_versions.len() == accepted.normalization_versions.len()
        && pending
            .normalization_versions
            .iter()
            .zip(&accepted.normalization_versions)
            .all(|(left, right)| left.0 == *right)
        && pending.chunking_version.0 == accepted.chunking_version
        && pending.candidate_index_version.as_ref().map(|id| id.0.as_str())
            == accepted.candidate_index_version.as_deref()
        && pending.candidate_index_parameters.0.len()
            == accepted.candidate_index_parameters.len()
        && accepted.candidate_index_parameters.iter().all(|parameter| {
            matches!(
                pending.candidate_index_parameters.0.get(&parameter.name),
                Some(ScalarValue::String(value)) if value == &parameter.value
            )
        })
        && pending.encoder_artifact_id.0 == accepted.encoder_artifact_id
        && pending.encoder_artifact_sha256.0 == accepted.encoder_artifact_sha256
        && pending.tokenizer_revision.0 == accepted.tokenizer_revision
        && pending.calibration_version.as_ref().map(|id| id.0.as_str())
            == accepted.calibration_version.as_deref()
        && pending.threshold_policy_version.0 == accepted.threshold_policy_version
        && pending.configuration_version.0 == accepted.configuration_version
        && pending.random_seed == accepted.random_seed
        && pending.runtime_version.0 == accepted.runtime_version
        && pending.handoff_version.0 == accepted.handoff_version
        && pending.replay_provenance.is_none()
}

/// Decode and validate all persisted blobs for an accepted job before it is
/// handed to the worker. Any malformed or internally inconsistent record is
/// nonrecoverable and must be failed terminally rather than claimed.
#[allow(clippy::too_many_arguments)]
fn claim_record_is_valid(
    run_id: &str,
    manifest: &[u8],
    payload: &[u8],
    versions: &[u8],
    exclusions: &[u8],
    input_snapshot_sha256: &str,
    accepted_context: &[u8],
) -> bool {
    let Ok(request) = serde_json::from_slice::<RunCreateRequest>(payload) else {
        return false;
    };
    let Ok(accepted) = serde_json::from_slice::<AcceptedContext>(accepted_context) else {
        return false;
    };
    let Ok(summary) = serde_json::from_slice::<ManifestSummary>(manifest) else {
        return false;
    };
    let Ok(pending_versions) = serde_json::from_slice::<VersionManifest>(versions) else {
        return false;
    };
    let Ok(ledger) = serde_json::from_slice::<ExclusionLedger>(exclusions) else {
        return false;
    };

    if !is_lowercase_sha256_id(input_snapshot_sha256)
        || request.manifest.run_id.0 != run_id
        || summary.run_id.0 != run_id
        || accepted.run_id != run_id
        || accepted.cohort_id != run_id
        || accepted.assignment_id != run_id
        || accepted.included_cohort_ids.len() != 1
        || accepted.included_cohort_ids[0] != run_id
        || accepted.cross_cohort_authorization_id.is_some()
    {
        return false;
    }
    if accepted.schema_version.is_empty()
        || accepted.policy_version.is_empty()
        || summary.schema_version.0 != accepted.schema_version
        || summary.policy_version.0 != accepted.policy_version
        || accepted.analysis_context.version.is_empty()
        || !is_lowercase_sha256_id(&accepted.analysis_context.sha256)
        || accepted.versions.normalization_versions.is_empty()
        || !is_lowercase_sha256_id(&accepted.versions.encoder_artifact_sha256)
        || !is_lowercase_sha256_id(&accepted.input_snapshot_sha256)
        || accepted.input_snapshot_sha256 != input_snapshot_sha256
        || accepted.versions.input_snapshot_sha256 != input_snapshot_sha256
        || pending_versions.input_snapshot_sha256.0 != input_snapshot_sha256
    {
        return false;
    }
    if summary.mode != accepted.mode
        || request.manifest.mode != accepted.mode
        || summary.candidate_policy != accepted.candidate_policy
        || request.manifest.candidate_policy != accepted.candidate_policy
        || !languages_match(&summary.languages, &accepted.languages)
        || !languages_match(&request.manifest.languages, &accepted.languages)
        || !shared_sources_match_summary(&summary.shared_sources, &accepted.shared_sources)
        || !shared_sources_match_request(&request.manifest.shared_sources, &accepted.shared_sources)
        || !request_submissions_match(&request.submissions, &accepted.submissions)
        || !pending_versions_match(&pending_versions, &accepted.versions)
    {
        return false;
    }
    ledger.total == ledger.items.len() as u64
}

/// Terminally fail a run row with persisted failure metadata and a correlated
/// audit row. When the database write fails, a content-free operational log
/// fallback is emitted before returning so the failure remains correlated even
/// though nothing was committed.
fn write_terminal_failure(
    tx: &Transaction<'_>,
    run_id: &str,
    expected_state: &str,
    event: &'static str,
    principal: Option<&str>,
    failure: &RunFailure,
) -> Result<(), Error> {
    validate_failure(failure)?;
    let changed = match tx.execute(
        "UPDATE queue_runs
         SET state = ?1,
             finished_at = ?2,
             failure_code = ?3,
             failure_stage = ?4,
             failure_cause = ?5,
             failure_invariant = ?6,
             failure_pair_id = ?7,
             failure_retryable = ?8,
             failure_request_id = ?9,
             failure_at = ?10
         WHERE run_id = ?11 AND state = ?12",
        params![
            STATE_FAILED,
            failure.at,
            failure.code.as_str(),
            failure.stage.as_str(),
            failure.cause.as_str(),
            failure.invariant.as_deref(),
            failure.pair_id.as_deref(),
            if failure.retryable { 1_i64 } else { 0_i64 },
            failure.request_id.as_str(),
            failure.at,
            run_id,
            expected_state,
        ],
    ) {
        Ok(changed) => changed,
        Err(_) => {
            emit_failure_fallback(event, run_id, failure);
            return Err(terminal_failure_error(run_id, failure));
        }
    };
    if changed != 1 {
        return Err(Error::Storage);
    }
    if foundation::audit_failure(
        tx,
        event,
        &failure.request_id,
        principal,
        Some(run_id),
        failure.at,
        failure,
    )
    .is_err()
    {
        emit_failure_fallback(event, run_id, failure);
        return Err(terminal_failure_error(run_id, failure));
    }
    Ok(())
}

fn terminal_failure_error(run_id: &str, failure: &RunFailure) -> Error {
    Error::Detection(failure_response(run_id, failure).error)
}

/// Preserve a staged terminal failure's tuple and correlation after the
/// caller's commit fails and rolls the transaction back: emit the content-free
/// operational log fallback and return the projected correlated detection
/// error.
pub(crate) fn terminal_commit_failure(run_id: &str, failure: &RunFailure) -> Error {
    emit_failure_fallback("run_failed", run_id, failure);
    terminal_failure_error(run_id, failure)
}

/// Correlate a failed transaction commit with the failure tuple(s) that were
/// rolled back, emitting the content-free operational log fallback.
fn commit_failure_error(
    staged: &[StagedFailure],
    fallback_event: &'static str,
    fallback_run: Option<&str>,
    at: i64,
) -> Error {
    if let Some(first) = staged.first() {
        for item in staged {
            emit_failure_fallback(item.event, &item.run_id, &item.failure);
        }
        return terminal_failure_error(&first.run_id, &first.failure);
    }
    let failure = RunFailure {
        code: "internal_error".to_owned(),
        stage: "persistence".to_owned(),
        cause: "transaction_failed".to_owned(),
        invariant: None,
        pair_id: None,
        retryable: true,
        request_id: new_request_id(),
        at,
    };
    emit_failure_fallback_optional(fallback_event, fallback_run, &failure);
    Error::Detection(project_failure_response(fallback_run, &failure).error)
}

/// Terminally fail an `accepted` job whose persisted payload or accepted
/// context is malformed/nonrecoverable, with the same redacted
/// `persistence`/`storage_corrupt` failure and correlated audit used for
/// running-job failures.
fn fail_accepted_persisted_corrupt(
    tx: &Transaction<'_>,
    run_id: &str,
    at: i64,
) -> Result<RunFailure, Error> {
    let failure = RunFailure {
        code: "internal_error".to_owned(),
        stage: "persistence".to_owned(),
        cause: "storage_corrupt".to_owned(),
        invariant: None,
        pair_id: None,
        retryable: false,
        request_id: new_request_id(),
        at,
    };
    let owner_id = match tx
        .query_row(
            "SELECT owner_id FROM queue_runs WHERE run_id = ?1 AND state = ?2",
            params![run_id, STATE_ACCEPTED],
            |row| row.get::<_, String>(0),
        )
        .optional()
    {
        Ok(Some(owner_id)) => owner_id,
        Ok(None) => return Err(Error::Storage),
        Err(_) => {
            emit_failure_fallback("run_failed", run_id, &failure);
            return Err(terminal_failure_error(run_id, &failure));
        }
    };
    write_terminal_failure(
        tx,
        run_id,
        STATE_ACCEPTED,
        "run_failed",
        Some(owner_id.as_str()),
        &failure,
    )?;
    Ok(failure)
}

/// Claim the next accepted run, preserving acceptance order.
///
/// Claiming while a run is already `running` returns `None`. Each candidate's
/// persisted payload, summary, pending versions, exclusions, and accepted
/// context are decoded and cross-checked before the job is returned; a
/// malformed nonrecoverable accepted job is terminally failed with a correlated
/// `persistence`/`storage_corrupt` failure audit and the claim continues to the
/// next accepted job, so a corrupt record never stalls the queue.
///
/// # Scheduler exclusivity precondition
///
/// The caller MUST hold single-scheduler exclusivity across startup recovery,
/// this claim, and the entire execution of the returned job.
pub fn claim_next(store: &mut Store, at: i64) -> Result<Option<ClaimedJob>, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut staged_failures: Vec<StagedFailure> = Vec::new();

    let running: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE state = ?1)",
        params![STATE_RUNNING],
        |row| row.get(0),
    )?;
    if running != 0 {
        if tx.commit().is_err() {
            return Err(commit_failure_error(&staged_failures, "run_failed", None, at));
        }
        return Ok(None);
    }

    loop {
        let next = tx
            .query_row(
                "SELECT run_id, owner_id, manifest, payload, versions, exclusions, \
                        input_snapshot_sha256, accepted_context, request_id, accepted_at
                 FROM queue_runs
                 WHERE state = ?1
                 ORDER BY acceptance_seq ASC, run_id ASC
                 LIMIT 1",
                params![STATE_ACCEPTED],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, rusqlite::types::Value>(2)?,
                        row.get::<_, rusqlite::types::Value>(3)?,
                        row.get::<_, rusqlite::types::Value>(4)?,
                        row.get::<_, rusqlite::types::Value>(5)?,
                        row.get::<_, rusqlite::types::Value>(6)?,
                        row.get::<_, rusqlite::types::Value>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, i64>(9)?,
                    ))
                },
            )
            .optional()?;

        let Some((
            run_id,
            owner_id,
            manifest_value,
            payload_value,
            versions_value,
            exclusions_value,
            snapshot_value,
            accepted_value,
            request_id,
            accepted_at,
        )) = next
        else {
            if tx.commit().is_err() {
                return Err(commit_failure_error(&staged_failures, "run_failed", None, at));
            }
            return Ok(None);
        };

        let decoded = match (
            stored_blob(manifest_value),
            stored_blob(payload_value),
            stored_blob(versions_value),
            stored_blob(exclusions_value),
            stored_text(snapshot_value),
            stored_blob(accepted_value),
        ) {
            (
                Some(manifest),
                Some(payload),
                Some(versions),
                Some(exclusions),
                Some(input_snapshot_sha256),
                Some(accepted_context),
            ) => Some((
                manifest,
                payload,
                versions,
                exclusions,
                input_snapshot_sha256,
                accepted_context,
            )),
            _ => None,
        };

        let Some((
            manifest,
            payload,
            versions,
            exclusions,
            input_snapshot_sha256,
            accepted_context,
        )) = decoded
        else {
            let failure = fail_accepted_persisted_corrupt(&tx, &run_id, at)?;
            staged_failures.push(StagedFailure {
                event: "run_failed",
                run_id: run_id.clone(),
                failure,
            });
            continue;
        };

        if !claim_record_is_valid(
            &run_id,
            &manifest,
            &payload,
            &versions,
            &exclusions,
            &input_snapshot_sha256,
            &accepted_context,
        ) {
            let failure = fail_accepted_persisted_corrupt(&tx, &run_id, at)?;
            staged_failures.push(StagedFailure {
                event: "run_failed",
                run_id: run_id.clone(),
                failure,
            });
            continue;
        }

        let changed = tx.execute(
            "UPDATE queue_runs
             SET state = ?1, started_at = ?2
             WHERE run_id = ?3 AND state = ?4",
            params![STATE_RUNNING, at, run_id, STATE_ACCEPTED],
        )?;
        if changed != 1 {
            return Err(Error::Storage);
        }
        foundation::audit(
            &tx,
            "run_started",
            &request_id,
            Some(owner_id.as_str()),
            Some(run_id.as_str()),
            at,
        )?;
        if tx.commit().is_err() {
            return Err(commit_failure_error(
                &staged_failures,
                "run_failed",
                Some(&run_id),
                at,
            ));
        }

        return Ok(Some(ClaimedJob {
            run_id,
            owner_id,
            payload,
            manifest,
            versions,
            exclusions,
            input_snapshot_sha256,
            accepted_at,
            started_at: at,
        }));
    }
}

/// Mark any run left `running` by a previous process as failed.
///
/// Accepted runs stay accepted and queue order is unchanged. Every interrupted
/// run gets its own opaque failure correlation request ID, persisted failure
/// fields, and a correlated audit record in the same transaction.
///
/// # Scheduler exclusivity precondition
///
/// Call this only at startup, under the same caller-owned single-scheduler
/// exclusivity as [`claim_next`], and only when no live scheduler owns a
/// claimed job.
pub fn recover_on_startup(store: &mut Store, at: i64) -> Result<RecoveryReport, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut staged_failures: Vec<StagedFailure> = Vec::new();

    let running = {
        let mut statement = tx.prepare(
            "SELECT run_id
             FROM queue_runs
             WHERE state = ?1
             ORDER BY acceptance_seq ASC, run_id ASC",
        )?;
        let rows = statement
            .query_map(params![STATE_RUNNING], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };

    let mut interrupted = Vec::with_capacity(running.len());
    for run_id in running {
        let failure = RunFailure {
            code: "internal_error".to_owned(),
            stage: "execution".to_owned(),
            cause: "worker_interrupted".to_owned(),
            invariant: None,
            pair_id: None,
            retryable: false,
            request_id: new_request_id(),
            at,
        };
        write_terminal_failure(
            &tx,
            &run_id,
            STATE_RUNNING,
            "run_interrupted",
            None,
            &failure,
        )?;
        staged_failures.push(StagedFailure {
            event: "run_interrupted",
            run_id: run_id.clone(),
            failure: failure.clone(),
        });
        interrupted.push(InterruptedRun {
            run_id,
            failure_request_id: failure.request_id,
        });
    }
    if tx.commit().is_err() {
        return Err(commit_failure_error(
            &staged_failures,
            "run_failed",
            None,
            at,
        ));
    }
    Ok(RecoveryReport { interrupted })
}

/// Authorize an already-authenticated account for `run_id`.
///
/// Absent runs and runs the member does not own return concealed
/// `Error::Denied(Rejection::NotFound)`; a recognized ownership denial writes
/// an `ownership_denied` audit record inside `tx`. Administrators may access
/// any run, including runs orphaned by account deletion. `ready = true`
/// additionally requires the run to be completed, else
/// `Error::Denied(Rejection::RunNotReady)` is returned after ownership.
///
/// The caller MUST commit `tx` on `Err(Error::Denied(_))` so a written denial
/// audit is preserved. Callers MUST authenticate and enforce the detection
/// identifier length bound before calling this helper.
pub(crate) fn authorize_run_audited(
    tx: &Transaction<'_>,
    user: &User,
    run_id: &str,
    ready: bool,
    request_id: &str,
    at: i64,
) -> Result<(), Error> {
    let Some((owner_id, state)) = load_owner_state(tx, run_id)? else {
        return Err(Error::Denied(Rejection::NotFound));
    };
    if !may_access(user, &owner_id) {
        foundation::audit(
            tx,
            "ownership_denied",
            request_id,
            Some(user.user_id.as_str()),
            Some(run_id),
            at,
        )?;
        return Err(Error::Denied(Rejection::NotFound));
    }
    if ready && state != QueueState::Completed {
        return Err(Error::Denied(Rejection::RunNotReady));
    }
    Ok(())
}

fn may_access(user: &User, owner_id: &str) -> bool {
    user.role == Role::Admin || user.user_id == owner_id
}

fn load_owner_state(
    tx: &Transaction<'_>,
    run_id: &str,
) -> Result<Option<(String, QueueState)>, Error> {
    let row = tx
        .query_row(
            "SELECT owner_id, state FROM queue_runs WHERE run_id = ?1",
            params![run_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    match row {
        Some((owner_id, state)) => Ok(Some((owner_id, QueueState::parse(&state)?))),
        None => Ok(None),
    }
}

/// Transition a `running` run to `completed` inside the caller's transaction.
///
/// The transition is immutable: it fails with `Error::Storage` unless the row
/// is currently `running`. A correlated `run_completed` audit record is added
/// in the same transaction.
pub(crate) fn complete(tx: &Transaction<'_>, run_id: &str, at: i64) -> Result<(), Error> {
    let owner_and_request = tx
        .query_row(
            "SELECT owner_id, request_id FROM queue_runs
             WHERE run_id = ?1 AND state = ?2",
            params![run_id, STATE_RUNNING],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((owner_id, request_id)) = owner_and_request else {
        return Err(Error::Storage);
    };
    let changed = tx.execute(
        "UPDATE queue_runs
         SET state = ?1, finished_at = ?2
         WHERE run_id = ?3 AND state = ?4",
        params![STATE_COMPLETED, at, run_id, STATE_RUNNING],
    )?;
    if changed != 1 {
        return Err(Error::Storage);
    }
    foundation::audit(
        tx,
        "run_completed",
        &request_id,
        Some(owner_id.as_str()),
        Some(run_id),
        at,
    )?;
    Ok(())
}

/// Transition a `running` run to `failed` with persisted failure metadata and
/// a correlated failure audit record inside the caller's transaction.
pub(crate) fn fail(
    tx: &Transaction<'_>,
    run_id: &str,
    failure: &RunFailure,
) -> Result<(), Error> {
    validate_failure(failure)?;
    let owner_id = match tx
        .query_row(
            "SELECT owner_id FROM queue_runs WHERE run_id = ?1 AND state = ?2",
            params![run_id, STATE_RUNNING],
            |row| row.get::<_, String>(0),
        )
        .optional()
    {
        Ok(Some(owner_id)) => owner_id,
        Ok(None) => return Err(Error::Storage),
        Err(_) => {
            emit_failure_fallback("run_failed", run_id, failure);
            return Err(terminal_failure_error(run_id, failure));
        }
    };
    write_terminal_failure(
        tx,
        run_id,
        STATE_RUNNING,
        "run_failed",
        Some(owner_id.as_str()),
        failure,
    )
}

/// Persist a `core_output_invalid` failure for a running run and return the
/// stored failure record. The caller owns and must commit the transaction.
pub(crate) fn fail_core_output(
    tx: &Transaction<'_>,
    run_id: &str,
    at: i64,
    invariant: Option<&str>,
    pair_id: Option<&str>,
) -> Result<RunFailure, Error> {
    let Some(invariant) = invariant else {
        return Err(Error::Storage);
    };
    let invariant_value = invariant
        .parse::<crate::dto::DiagnosticInvariant>()
        .map_err(|_| Error::Storage)?;
    let diagnostic = crate::dto::ErrorDiagnostic::new(
        crate::dto::DiagnosticCause::CoreOutputInvariantFailed,
        Some(invariant_value),
        None,
        None,
    );
    let failure = RunFailure {
        code: "core_output_invalid".to_owned(),
        stage: diagnostic.stage.as_str().to_owned(),
        cause: diagnostic.cause.as_str().to_owned(),
        invariant: Some(invariant_value.as_str().to_owned()),
        pair_id: pair_id.map(str::to_owned),
        retryable: diagnostic.retryable,
        request_id: new_request_id(),
        at,
    };
    fail(tx, run_id, &failure)?;
    Ok(failure)
}

/// Persist an `internal_error` failure for a running run and return the stored
/// failure record. The caller owns and must commit the transaction.
pub(crate) fn fail_internal(
    tx: &Transaction<'_>,
    run_id: &str,
    at: i64,
    stage: &str,
    cause: &str,
    pair_id: Option<&str>,
) -> Result<RunFailure, Error> {
    let cause_value = cause
        .parse::<crate::dto::DiagnosticCause>()
        .map_err(|_| Error::Storage)?;
    let diagnostic = crate::dto::ErrorDiagnostic::new(cause_value, None, None, None);
    if diagnostic.stage.as_str() != stage || diagnostic.code() != "internal_error" {
        return Err(Error::Storage);
    }
    let failure = RunFailure {
        code: "internal_error".to_owned(),
        stage: diagnostic.stage.as_str().to_owned(),
        cause: cause_value.as_str().to_owned(),
        invariant: None,
        pair_id: pair_id.map(str::to_owned),
        retryable: diagnostic.retryable,
        request_id: new_request_id(),
        at,
    };
    fail(tx, run_id, &failure)?;
    Ok(failure)
}

/// Load the identity, state, and verified input snapshot hash for result
/// commit validation.
pub(crate) fn commit_context(
    tx: &Transaction<'_>,
    run_id: &str,
) -> Result<Option<CommitContext>, Error> {
    let row = tx
        .query_row(
            "SELECT state, input_snapshot_sha256, accepted_context
             FROM queue_runs WHERE run_id = ?1",
            params![run_id],
            |row| {
                // Read the accepted context as a generic SQLite value so a
                // corrupt/NULL/wrong-type persisted value is surfaced to the
                // caller as malformed persisted context (terminal failure)
                // rather than a transient storage read error.
                let value: rusqlite::types::Value = row.get(2)?;
                let accepted_context = match value {
                    rusqlite::types::Value::Blob(bytes) => bytes,
                    rusqlite::types::Value::Text(text) => text.into_bytes(),
                    _ => Vec::new(),
                };
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    accepted_context,
                ))
            },
        )
        .optional()?;
    match row {
        Some((state, input_snapshot_sha256, accepted_context)) => Ok(Some(CommitContext {
            state: QueueState::parse(&state)?,
            input_snapshot_sha256,
            accepted_context,
        })),
        None => Ok(None),
    }
}

/// Load one stored run row for detail projection.
pub(crate) fn load_run(
    conn: &Connection,
    run_id: &str,
) -> Result<Option<StoredRun>, Error> {
    let row = conn
        .query_row(
            "SELECT run_id,
                    state,
                    manifest,
                    versions,
                    exclusions,
                    accepted_at,
                    started_at,
                    finished_at,
                    failure_code,
                    failure_stage,
                    failure_cause,
                    failure_invariant,
                    failure_pair_id,
                    failure_retryable,
                    failure_request_id,
                    failure_at
             FROM queue_runs
             WHERE run_id = ?1",
            params![run_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<i64>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, Option<i64>>(15)?,
                ))
            },
        )
        .optional()?;

    let Some((
        run_id,
        state,
        manifest,
        versions,
        exclusions,
        accepted_at,
        started_at,
        finished_at,
        failure_code,
        failure_stage,
        failure_cause,
        failure_invariant,
        failure_pair_id,
        failure_retryable,
        failure_request_id,
        failure_at,
    )) = row
    else {
        return Ok(None);
    };

    let state = QueueState::parse(&state)?;
    let failure = decode_failure(
        failure_code,
        failure_stage,
        failure_cause,
        failure_invariant,
        failure_pair_id,
        failure_retryable,
        failure_request_id,
        failure_at,
    )?;
    if (state == QueueState::Failed) != failure.is_some() {
        return Err(Error::Storage);
    }

    Ok(Some(StoredRun {
        run_id,
        state,
        manifest,
        versions,
        exclusions,
        accepted_at,
        started_at,
        finished_at,
        failure,
    }))
}

#[allow(clippy::too_many_arguments)]
fn decode_failure(
    code: Option<String>,
    stage: Option<String>,
    cause: Option<String>,
    invariant: Option<String>,
    pair_id: Option<String>,
    retryable: Option<i64>,
    request_id: Option<String>,
    at: Option<i64>,
) -> Result<Option<RunFailure>, Error> {
    match (code, stage, cause, retryable, request_id, at) {
        (Some(code), Some(stage), Some(cause), Some(retryable), Some(request_id), Some(at)) => {
            if retryable != 0 && retryable != 1 {
                return Err(Error::Storage);
            }
            let failure = RunFailure {
                code,
                stage,
                cause,
                invariant,
                pair_id,
                retryable: retryable != 0,
                request_id,
                at,
            };
            validate_failure(&failure)?;
            Ok(Some(failure))
        }
        (None, None, None, None, None, None) if invariant.is_none() && pair_id.is_none() => {
            Ok(None)
        }
        _ => Err(Error::Storage),
    }
}

/// Redacted `ErrorResponse` for a persisted failed run, projected from the
/// stored allowlisted failure values with exact stored correlation identifiers.
pub(crate) fn failure_response(
    run_id: &str,
    failure: &RunFailure,
) -> crate::dto::ErrorResponse {
    project_failure_response(Some(run_id), failure)
}

fn project_failure_response(
    run_id: Option<&str>,
    failure: &RunFailure,
) -> crate::dto::ErrorResponse {
    use crate::dto::{
        Code, DiagnosticCause, DiagnosticInvariant, ErrorDetail, ErrorDiagnostic, ErrorResponse, Id,
    };
    let cause = failure
        .cause
        .parse::<DiagnosticCause>()
        .unwrap_or(DiagnosticCause::UnexpectedFailure);
    let invariant = failure
        .invariant
        .as_deref()
        .and_then(|value| value.parse::<DiagnosticInvariant>().ok());
    let diagnostic = ErrorDiagnostic::new(
        cause,
        invariant,
        run_id.map(str::to_owned),
        failure.pair_id.clone(),
    );
    let code = diagnostic.code();
    let message = if code == "core_output_invalid" {
        FAILURE_CORE_OUTPUT_MESSAGE
    } else {
        FAILURE_INTERNAL_MESSAGE
    };
    ErrorResponse {
        error: ErrorDetail {
            code: Code(code.to_owned()),
            message: message.to_owned(),
            request_id: Id(failure.request_id.clone()),
            field_errors: None,
            diagnostic: Some(diagnostic),
        },
    }
}

pub(crate) fn new_request_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        let mut out = String::with_capacity(32);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        return out;
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("req-{nanos:x}-{sequence:x}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::dto::{
        Id, LoginRequest, RunManifest, SafePath, ScalarMap, Sha256, SubmissionFile,
        UserCreateRequest,
    };
    use crate::identity::Actor;

    const SNAPSHOT_SHA: &str =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CONTENT_SHA: &str =
        "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";

    struct StoredFixture {
        manifest: Vec<u8>,
        payload: Vec<u8>,
        versions: Vec<u8>,
        exclusions: Vec<u8>,
        accepted_context: Vec<u8>,
    }

    fn stored_fixture(run_id: &str) -> StoredFixture {
        let request = RunCreateRequest {
            manifest: RunManifest {
                run_id: Id(run_id.to_owned()),
                mode: Mode::Exhaustive,
                candidate_policy: None,
                languages: None,
                shared_sources: None,
            },
            submissions: vec![SubmissionInput {
                submission_id: Id("sub-a".to_owned()),
                author_key: None,
                files: vec![SubmissionFile {
                    file_id: Id("f1".to_owned()),
                    path: SafePath("a.txt".to_owned()),
                    media_type: MediaType::Text,
                    content_base64: "YQ==".to_owned(),
                    content_sha256: Sha256(CONTENT_SHA.to_owned()),
                }],
            }],
        };
        let versions = VersionManifest {
            input_snapshot_sha256: Sha256(SNAPSHOT_SHA.to_owned()),
            pipeline_version: Id("pipeline-1".to_owned()),
            normalization_versions: vec![Id("normalization-1".to_owned())],
            chunking_version: Id("chunking-1".to_owned()),
            candidate_index_version: None,
            candidate_index_parameters: ScalarMap::default(),
            encoder_artifact_id: Id("encoder-1".to_owned()),
            encoder_artifact_sha256: Sha256(SNAPSHOT_SHA.to_owned()),
            tokenizer_revision: Id("tokenizer-1".to_owned()),
            calibration_version: None,
            threshold_policy_version: Id("threshold-1".to_owned()),
            configuration_version: Id("configuration-1".to_owned()),
            random_seed: 7,
            runtime_version: Id("runtime-1".to_owned()),
            handoff_version: Id("handoff-1".to_owned()),
            replay_provenance: None,
        };
        let accepted = AcceptedContext {
            schema_version: "schema-1".to_owned(),
            policy_version: "policy-1".to_owned(),
            run_id: run_id.to_owned(),
            cohort_id: run_id.to_owned(),
            assignment_id: run_id.to_owned(),
            included_cohort_ids: vec![run_id.to_owned()],
            cross_cohort_authorization_id: None,
            mode: Mode::Exhaustive,
            candidate_policy: None,
            languages: None,
            submissions: vec![AcceptedSubmission {
                submission_id: "sub-a".to_owned(),
                author_key: None,
            }],
            shared_sources: None,
            versions: AcceptedVersionManifest {
                input_snapshot_sha256: SNAPSHOT_SHA.to_owned(),
                pipeline_version: "pipeline-1".to_owned(),
                normalization_versions: vec!["normalization-1".to_owned()],
                chunking_version: "chunking-1".to_owned(),
                candidate_index_version: None,
                candidate_index_parameters: Vec::new(),
                encoder_artifact_id: "encoder-1".to_owned(),
                encoder_artifact_sha256: SNAPSHOT_SHA.to_owned(),
                tokenizer_revision: "tokenizer-1".to_owned(),
                calibration_version: None,
                threshold_policy_version: "threshold-1".to_owned(),
                configuration_version: "configuration-1".to_owned(),
                random_seed: 7,
                runtime_version: "runtime-1".to_owned(),
                handoff_version: "handoff-1".to_owned(),
            },
            input_snapshot_sha256: SNAPSHOT_SHA.to_owned(),
            analysis_context: AcceptedAnalysisContext {
                version: "homework-detector/analysis-context/v1".to_owned(),
                sha256: SNAPSHOT_SHA.to_owned(),
            },
        };
        let summary = ManifestSummary {
            schema_version: Id("schema-1".to_owned()),
            policy_version: Id("policy-1".to_owned()),
            run_id: Id(run_id.to_owned()),
            mode: Mode::Exhaustive,
            candidate_policy: None,
            languages: None,
            shared_sources: None,
        };
        let exclusions = ExclusionLedger {
            items: Vec::new(),
            total: 0,
        };
        StoredFixture {
            manifest: serde_json::to_vec(&summary).unwrap(),
            payload: serde_json::to_vec(&request).unwrap(),
            versions: serde_json::to_vec(&versions).unwrap(),
            exclusions: serde_json::to_vec(&exclusions).unwrap(),
            accepted_context: serde_json::to_vec(&accepted).unwrap(),
        }
    }

    struct TempDb {
        path: PathBuf,
    }

    impl TempDb {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-queue-{}-{}-{}.sqlite",
                std::process::id(),
                tag,
                unique
            ));
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(bootstrap_path(&path));
            Self { path }
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(bootstrap_path(&self.path));
            for suffix in ["-journal", "-wal", "-shm"] {
                let mut sidecar = self.path.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = std::fs::remove_file(PathBuf::from(sidecar));
            }
        }
    }

    fn bootstrap_path(path: &std::path::Path) -> PathBuf {
        PathBuf::from(format!("{}.bootstrap", path.to_string_lossy()))
    }

    struct AuditRow {
        event: String,
        request_id: String,
        principal_id: Option<String>,
        run_id: Option<String>,
        pair_id: Option<String>,
        at: i64,
        error_code: Option<String>,
        stage: Option<String>,
        cause: Option<String>,
        invariant: Option<String>,
    }

    fn provision(store: &mut Store, username: &str, role: Role) -> (String, String) {
        let password = format!("{username}-pass");
        let user = store
            .create_user(
                Actor::Local,
                UserCreateRequest {
                    username: username.to_owned(),
                    password: password.clone(),
                    role,
                },
                "test-setup",
            )
            .unwrap();
        let token = store
            .login(LoginRequest {
                username: username.to_owned(),
                password,
            })
            .unwrap()
            .access_token;
        (user.user_id, token)
    }

    fn accept_request<'a>(
        fixture: &'a StoredFixture,
        run_id: &'a str,
        owner_id: &'a str,
        request_id: &'a str,
        at: i64,
    ) -> NewRun<'a> {
        NewRun {
            run_id,
            owner_id,
            manifest: &fixture.manifest,
            payload: &fixture.payload,
            versions: &fixture.versions,
            exclusions: &fixture.exclusions,
            input_snapshot_sha256: SNAPSHOT_SHA,
            accepted_context: &fixture.accepted_context,
            request_id,
            at,
        }
    }

    fn accept(
        store: &mut Store,
        run_id: &str,
        owner_id: &str,
        request_id: &str,
        at: i64,
    ) -> Result<AcceptedRun, Error> {
        let fixture = stored_fixture(run_id);
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let result = accept_in_tx(
            &tx,
            &accept_request(&fixture, run_id, owner_id, request_id, at),
        );
        match result {
            Ok(accepted) => {
                tx.commit().unwrap();
                Ok(accepted)
            }
            Err(error) => {
                if matches!(&error, Error::Denied(Rejection::QueueSaturated)) {
                    tx.commit().unwrap();
                }
                Err(error)
            }
        }
    }

    fn audit_rows(store: &Store) -> Vec<AuditRow> {
        let mut statement = store
            .conn
            .prepare(
                "SELECT event, request_id, principal_id, run_id, pair_id, at, \
                 error_code, stage, cause, invariant \
                 FROM audit \
                 ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok(AuditRow {
                    event: row.get(0)?,
                    request_id: row.get(1)?,
                    principal_id: row.get(2)?,
                    run_id: row.get(3)?,
                    pair_id: row.get(4)?,
                    at: row.get(5)?,
                    error_code: row.get(6)?,
                    stage: row.get(7)?,
                    cause: row.get(8)?,
                    invariant: row.get(9)?,
                })
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn audit_for_request(store: &Store, request_id: &str) -> Vec<AuditRow> {
        audit_rows(store)
            .into_iter()
            .filter(|row| row.request_id == request_id)
            .collect()
    }

    fn lock_read_snapshot(path: &std::path::Path) -> Connection {
        let reader = Connection::open(path).unwrap();
        reader.execute_batch("BEGIN;").unwrap();
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM queue_runs", [], |row| row.get(0))
            .unwrap();
        reader
    }

    fn count(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn stored(store: &Store, run_id: &str) -> StoredRun {
        load_run(&store.conn, run_id).unwrap().unwrap()
    }

    #[test]
    fn accepts_immutable_record_and_rejects_mutation() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let accepted = accept(&mut store, "run-1", "owner-1", "req-accept", 1_000).unwrap();
        assert_eq!(
            accepted,
            AcceptedRun {
                run_id: "run-1".to_owned(),
                acceptance_seq: 1,
            }
        );

        let fixture = stored_fixture("run-1");
        let row = stored(&store, "run-1");
        assert_eq!(row.state, QueueState::Accepted);
        assert_eq!(row.manifest, fixture.manifest);
        assert_eq!(row.versions, fixture.versions);
        assert_eq!(row.exclusions, fixture.exclusions);
        let (owner_id, snapshot_sha, accepted_context): (String, String, Vec<u8>) = store
            .conn
            .query_row(
                "SELECT owner_id, input_snapshot_sha256, accepted_context \
                 FROM queue_runs WHERE run_id = 'run-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(owner_id, "owner-1");
        assert_eq!(snapshot_sha, SNAPSHOT_SHA);
        assert_eq!(accepted_context, fixture.accepted_context);
        assert_eq!(row.accepted_at, 1_000);
        assert_eq!(row.started_at, None);
        assert_eq!(row.finished_at, None);
        assert_eq!(row.failure, None);

        let audit = audit_for_request(&store, "req-accept");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "run_accepted");
        assert_eq!(audit[0].principal_id.as_deref(), Some("owner-1"));
        assert_eq!(audit[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(audit[0].at, 1_000);

        for sql in [
            "UPDATE queue_runs SET payload = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET manifest = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET versions = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET exclusions = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET owner_id = 'other' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET input_snapshot_sha256 = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET accepted_context = 'tampered' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET acceptance_seq = 99 WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET run_id = 'run-other' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'completed' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed' WHERE run_id = 'run-1'",
            "DELETE FROM queue_runs WHERE run_id = 'run-1'",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }

        let unchanged = stored(&store, "run-1");
        assert_eq!(unchanged.state, QueueState::Accepted);
        assert_eq!(unchanged.manifest, fixture.manifest);
    }

    #[test]
    fn duplicate_wins_over_capacity_and_is_not_audited() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        for index in 0..MAX_WAITING {
            let run_id = format!("run-{index:02}");
            let request_id = format!("req-{index:02}");
            let accepted =
                accept(&mut store, &run_id, "owner-1", &request_id, 10 + index).unwrap();
            assert_eq!(accepted.acceptance_seq, index + 1);
        }

        let audit_before = audit_rows(&store).len();
        let duplicate = accept(&mut store, "run-00", "owner-1", "req-duplicate", 20);
        assert_eq!(duplicate, Err(Error::Denied(Rejection::DuplicateRunId)));
        assert_eq!(audit_rows(&store).len(), audit_before);
        assert!(audit_for_request(&store, "req-duplicate").is_empty());
        assert_eq!(
            count(&store, "SELECT COUNT(*) FROM queue_runs"),
            MAX_WAITING
        );

        let saturated = accept(&mut store, "run-08", "owner-1", "req-saturated", 21);
        assert_eq!(saturated, Err(Error::Denied(Rejection::QueueSaturated)));
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), MAX_WAITING);
        let saturation_audit = audit_for_request(&store, "req-saturated");
        assert_eq!(saturation_audit.len(), 1);
        assert_eq!(saturation_audit[0].event, "queue_saturated");
        assert_eq!(saturation_audit[0].principal_id.as_deref(), Some("owner-1"));
        assert_eq!(saturation_audit[0].run_id.as_deref(), Some("run-08"));
        assert_eq!(saturation_audit[0].at, 21);

        let claimed = claim_next(&mut store, 100).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-00");
        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'accepted'"
            ),
            MAX_WAITING - 1
        );
        let accepted_08 = accept(&mut store, "run-08", "owner-1", "req-08-ok", 101).unwrap();
        assert_eq!(accepted_08.acceptance_seq, MAX_WAITING + 1);
        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'accepted'"
            ),
            MAX_WAITING
        );

        let duplicate_full = accept(&mut store, "run-00", "owner-1", "req-duplicate-full", 102);
        assert_eq!(
            duplicate_full,
            Err(Error::Denied(Rejection::DuplicateRunId))
        );
        assert!(audit_for_request(&store, "req-duplicate-full").is_empty());

        let saturated_again = accept(&mut store, "run-09", "owner-1", "req-saturated-2", 103);
        assert_eq!(
            saturated_again,
            Err(Error::Denied(Rejection::QueueSaturated))
        );
        assert_eq!(
            audit_for_request(&store, "req-saturated-2")[0].event,
            "queue_saturated"
        );
        assert!(claim_next(&mut store, 104).unwrap().is_none());
    }

    #[test]
    fn claim_preserves_acceptance_order_and_rejects_invalid_transitions() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        for (index, run_id) in ["run-z", "run-a", "run-m"].iter().enumerate() {
            let request_id = format!("req-{index}");
            accept(&mut store, run_id, "owner-1", &request_id, 100 + index as i64).unwrap();
        }

        let fixture = stored_fixture("run-z");
        let claimed = claim_next(&mut store, 1_000).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-z");
        assert_eq!(claimed.owner_id, "owner-1");
        assert_eq!(claimed.payload, fixture.payload);
        assert_eq!(claimed.manifest, fixture.manifest);
        assert_eq!(claimed.versions, fixture.versions);
        assert_eq!(claimed.exclusions, fixture.exclusions);
        assert_eq!(claimed.input_snapshot_sha256, SNAPSHOT_SHA);
        assert_eq!(claimed.accepted_at, 100);
        assert_eq!(claimed.started_at, 1_000);

        let running = stored(&store, "run-z");
        assert_eq!(running.state, QueueState::Running);
        assert_eq!(running.started_at, Some(1_000));
        assert_eq!(running.finished_at, None);
        assert_eq!(running.failure, None);

        let started = audit_for_request(&store, "req-0");
        assert_eq!(started.len(), 2);
        assert_eq!(started[1].event, "run_started");
        assert_eq!(started[1].principal_id.as_deref(), Some("owner-1"));
        assert_eq!(started[1].run_id.as_deref(), Some("run-z"));
        assert_eq!(started[1].at, 1_000);

        assert!(claim_next(&mut store, 1_001).unwrap().is_none());
        for sql in [
            "UPDATE queue_runs SET state = 'accepted', started_at = NULL WHERE run_id = 'run-z'",
            "UPDATE queue_runs SET started_at = 999 WHERE run_id = 'run-z'",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        complete(&tx, "run-z", 1_500).unwrap();
        tx.commit().unwrap();
        assert_eq!(stored(&store, "run-z").state, QueueState::Completed);

        let next = claim_next(&mut store, 2_000).unwrap().unwrap();
        assert_eq!(next.run_id, "run-a");
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        complete(&tx, "run-a", 2_100).unwrap();
        tx.commit().unwrap();
        let last = claim_next(&mut store, 3_000).unwrap().unwrap();
        assert_eq!(last.run_id, "run-m");
        assert_eq!(stored(&store, "run-a").finished_at, Some(2_100));
    }

    #[test]
    fn completion_and_failure_transitions_are_audited_and_atomic() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        accept(&mut store, "run-ok", "owner-1", "req-ok", 100).unwrap();
        accept(&mut store, "run-bad", "owner-1", "req-bad", 101).unwrap();
        accept(&mut store, "run-fail", "owner-1", "req-fail", 102).unwrap();

        assert_eq!(
            commit_context(
                &store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap(),
                "run-missing"
            )
            .unwrap(),
            None
        );

        let fixture_ok = stored_fixture("run-ok");
        let claimed = claim_next(&mut store, 200).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-ok");
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let context = commit_context(&tx, "run-ok").unwrap().unwrap();
            assert_eq!(context.state, QueueState::Running);
            assert_eq!(context.input_snapshot_sha256, SNAPSHOT_SHA);
            assert_eq!(context.accepted_context, fixture_ok.accepted_context);
            complete(&tx, "run-ok", 300).unwrap();
            tx.commit().unwrap();
        }
        let completed = stored(&store, "run-ok");
        assert_eq!(completed.state, QueueState::Completed);
        assert_eq!(completed.started_at, Some(200));
        assert_eq!(completed.finished_at, Some(300));
        assert_eq!(completed.failure, None);
        let completed_audit = audit_for_request(&store, "req-ok");
        assert_eq!(completed_audit.len(), 3);
        assert_eq!(completed_audit[2].event, "run_completed");
        assert_eq!(completed_audit[2].at, 300);
        assert_eq!(completed_audit[2].run_id.as_deref(), Some("run-ok"));

        let retry_tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(complete(&retry_tx, "run-ok", 301), Err(Error::Storage));
        drop(retry_tx);
        assert_eq!(stored(&store, "run-ok").finished_at, Some(300));

        let claimed = claim_next(&mut store, 400).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-bad");
        let failure = {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let failure = fail_core_output(
                &tx,
                "run-bad",
                500,
                Some("payload_invariant_invalid"),
                Some("pair-bad"),
            )
            .unwrap();
            tx.commit().unwrap();
            failure
        };
        assert_eq!(failure.code, "core_output_invalid");
        assert_eq!(failure.stage, "core_output_validation");
        assert_eq!(failure.cause, "core_output_invariant_failed");
        assert_eq!(failure.invariant.as_deref(), Some("payload_invariant_invalid"));
        assert_eq!(failure.pair_id.as_deref(), Some("pair-bad"));
        assert!(!failure.retryable);
        assert_eq!(failure.at, 500);
        assert!(!failure.request_id.is_empty());
        assert_ne!(failure.request_id, "req-bad");

        let failed = stored(&store, "run-bad");
        assert_eq!(failed.state, QueueState::Failed);
        assert_eq!(failed.started_at, Some(400));
        assert_eq!(failed.finished_at, Some(500));
        assert_eq!(failed.failure, Some(failure.clone()));
        let failure_audit = audit_for_request(&store, &failure.request_id);
        assert_eq!(failure_audit.len(), 1);
        assert_eq!(failure_audit[0].event, "run_failed");
        assert_eq!(failure_audit[0].run_id.as_deref(), Some("run-bad"));
        assert_eq!(failure_audit[0].pair_id.as_deref(), Some("pair-bad"));
        assert_eq!(
            failure_audit[0].principal_id.as_deref(),
            Some("owner-1")
        );
        assert_eq!(failure_audit[0].at, 500);
        assert_eq!(
            failure_audit[0].error_code.as_deref(),
            Some("core_output_invalid")
        );
        assert_eq!(
            failure_audit[0].stage.as_deref(),
            Some("core_output_validation")
        );
        assert_eq!(
            failure_audit[0].cause.as_deref(),
            Some("core_output_invariant_failed")
        );
        assert_eq!(
            failure_audit[0].invariant.as_deref(),
            Some("payload_invariant_invalid")
        );
        let response = failure_response("run-bad", &failure);
        assert_eq!(response.error.code.0, "core_output_invalid");
        assert_eq!(response.error.request_id.0, failure.request_id);
        assert_eq!(response.error.message, "core output invalid");
        let diagnostic = response.error.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(diagnostic.stage.as_str(), "core_output_validation");
        assert_eq!(diagnostic.cause.as_str(), "core_output_invariant_failed");
        assert_eq!(
            diagnostic.invariant.map(|value| value.as_str()),
            Some("payload_invariant_invalid")
        );
        assert!(!diagnostic.retryable);
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-bad"));
        assert_eq!(diagnostic.pair_id.as_deref(), Some("pair-bad"));

        let fail_tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(complete(&fail_tx, "run-bad", 501), Err(Error::Storage));
        drop(fail_tx);
        let fail_tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            fail_internal(
                &fail_tx,
                "run-bad",
                502,
                "execution",
                "core_execution_failed",
                None
            ),
            Err(Error::Storage)
        );
        drop(fail_tx);

        let claimed = claim_next(&mut store, 600).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-fail");
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER queue_test_fail_audit
                 BEFORE INSERT ON audit
                 BEGIN
                     SELECT RAISE(ABORT, 'audit unavailable');
                 END;",
            )
            .unwrap();
        let audits_before = audit_rows(&store).len();
        let _ = foundation::take_operational_logs();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let error = fail_internal(
            &tx,
            "run-fail",
            700,
            "persistence",
            "transaction_failed",
            Some("pair-fail"),
        )
        .unwrap_err();
        let Error::Detection(detail) = error else {
            panic!("expected projected detection failure");
        };
        assert_eq!(detail.code.0, "internal_error");
        assert_eq!(detail.message, "internal error");
        assert!(!detail.request_id.0.is_empty());
        let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(diagnostic.stage.as_str(), "persistence");
        assert_eq!(diagnostic.cause.as_str(), "transaction_failed");
        assert!(diagnostic.retryable);
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-fail"));
        assert_eq!(diagnostic.pair_id.as_deref(), Some("pair-fail"));
        let logs = foundation::take_operational_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0],
            foundation::operational_failure_line(
                "run_failed",
                &detail.request_id.0,
                "internal_error",
                "persistence",
                "transaction_failed",
                None,
                true,
                Some("run-fail"),
                Some("pair-fail"),
            )
        );
        drop(tx);
        assert_eq!(audit_rows(&store).len(), audits_before);
        let still_running = stored(&store, "run-fail");
        assert_eq!(still_running.state, QueueState::Running);
        assert_eq!(still_running.failure, None);
        assert_eq!(still_running.finished_at, None);
    }

    #[test]
    fn recovery_interrupts_running_and_resumes_accepted_in_order() {
        let temp = TempDb::new("restart");

        {
            let mut store = Store::create(&temp.path).unwrap();
            accept(&mut store, "run-z", "owner-1", "req-z", 100).unwrap();
            accept(&mut store, "run-a", "owner-1", "req-a", 101).unwrap();
            accept(&mut store, "run-m", "owner-1", "req-m", 102).unwrap();
            let claimed = claim_next(&mut store, 1_000).unwrap().unwrap();
            assert_eq!(claimed.run_id, "run-z");
        }

        let first_failure_request;
        {
            let mut store = Store::open(&temp.path).unwrap();
            let report = recover_on_startup(&mut store, 2_000).unwrap();
            assert_eq!(report.interrupted.len(), 1);
            let interrupted = &report.interrupted[0];
            assert_eq!(interrupted.run_id, "run-z");
            assert!(!interrupted.failure_request_id.is_empty());
            first_failure_request = interrupted.failure_request_id.clone();

            let failed = stored(&store, "run-z");
            assert_eq!(failed.state, QueueState::Failed);
            assert_eq!(failed.accepted_at, 100);
            assert_eq!(failed.started_at, Some(1_000));
            assert_eq!(failed.finished_at, Some(2_000));
            let failure = failed.failure.unwrap();
            assert_eq!(failure.code, "internal_error");
            assert_eq!(failure.stage, "execution");
            assert_eq!(failure.cause, "worker_interrupted");
            assert_eq!(failure.invariant, None);
            assert_eq!(failure.pair_id, None);
            assert!(!failure.retryable);
            assert_eq!(failure.request_id, first_failure_request);
            assert_eq!(failure.at, 2_000);

            let audit = audit_for_request(&store, &first_failure_request);
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].event, "run_interrupted");
            assert_eq!(audit[0].principal_id, None);
            assert_eq!(audit[0].run_id.as_deref(), Some("run-z"));
            assert_eq!(audit[0].pair_id, None);
            assert_eq!(audit[0].invariant, None);
            assert_eq!(audit[0].at, 2_000);
            assert_eq!(
                audit[0].error_code.as_deref(),
                Some("internal_error")
            );
            assert_eq!(audit[0].stage.as_deref(), Some("execution"));
            assert_eq!(audit[0].cause.as_deref(), Some("worker_interrupted"));

            assert_eq!(stored(&store, "run-a").state, QueueState::Accepted);
            assert_eq!(stored(&store, "run-m").state, QueueState::Accepted);
            let next = claim_next(&mut store, 3_000).unwrap().unwrap();
            assert_eq!(next.run_id, "run-a");
        }

        {
            let mut store = Store::open(&temp.path).unwrap();
            let report = recover_on_startup(&mut store, 4_000).unwrap();
            assert_eq!(report.interrupted.len(), 1);
            assert_eq!(report.interrupted[0].run_id, "run-a");
            assert_ne!(
                report.interrupted[0].failure_request_id,
                first_failure_request
            );
            let failed = stored(&store, "run-a");
            assert_eq!(failed.state, QueueState::Failed);
            assert_eq!(
                failed.failure.unwrap().request_id,
                report.interrupted[0].failure_request_id
            );
            assert_eq!(stored(&store, "run-m").state, QueueState::Accepted);
            assert!(recover_on_startup(&mut store, 5_000).unwrap().interrupted.is_empty());
            let next = claim_next(&mut store, 6_000).unwrap().unwrap();
            assert_eq!(next.run_id, "run-m");
        }
    }

    #[test]
    fn authorization_services_authorize_owner_and_admin_and_conceal_denials_with_audit() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let (owner_id, owner_token) = provision(&mut store, "owner-1", Role::Member);
        let (other_id, other_token) = provision(&mut store, "other-1", Role::Member);
        let (_, admin_token) = provision(&mut store, "admin-1", Role::Admin);
        accept(&mut store, "run-1", &owner_id, "req-accept", 100).unwrap();

        let read_run = |store: &mut Store, token: &str, run_id: &str, request_id: &str| {
            crate::runs::get_run(store, token, run_id, request_id, 200)
        };
        let read_coverage = |store: &mut Store, token: &str, run_id: &str, request_id: &str| {
            crate::results::get_run_coverage(store, token, run_id, request_id, 200)
        };

        let owner_detail = read_run(&mut store, &owner_token, "run-1", "req-owner").unwrap();
        assert_eq!(owner_detail.run_id.0, "run-1");
        assert!(audit_for_request(&store, "req-owner").is_empty());
        let admin_detail = read_run(&mut store, &admin_token, "run-1", "req-admin").unwrap();
        assert_eq!(admin_detail.run_id.0, "run-1");

        assert_eq!(
            read_run(&mut store, &other_token, "run-1", "req-other"),
            Err(Error::Denied(Rejection::NotFound))
        );
        let denial = audit_for_request(&store, "req-other");
        assert_eq!(denial.len(), 1);
        assert_eq!(denial[0].event, "ownership_denied");
        assert_eq!(denial[0].principal_id.as_deref(), Some(other_id.as_str()));
        assert_eq!(denial[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(denial[0].at, 200);

        assert_eq!(
            read_run(&mut store, &owner_token, "run-missing", "req-absent"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert!(audit_for_request(&store, "req-absent").is_empty());

        assert_eq!(
            read_run(&mut store, "", "run-1", "req-missing-token"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let auth_audit = audit_for_request(&store, "req-missing-token");
        assert_eq!(auth_audit.len(), 1);
        assert_eq!(auth_audit[0].event, "auth_missing");
        assert_eq!(auth_audit[0].principal_id, None);

        let invalid_token = "f".repeat(64);
        assert_eq!(
            read_run(&mut store, &invalid_token, "run-1", "req-invalid-token"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let invalid_audit = audit_for_request(&store, "req-invalid-token");
        assert_eq!(invalid_audit.len(), 1);
        assert_eq!(invalid_audit[0].event, "auth_invalid");
        assert_eq!(invalid_audit[0].principal_id, None);

        let oversized = "x".repeat(crate::runs::MAX_DETECTION_ID_BYTES + 1);
        assert_eq!(
            read_run(&mut store, &owner_token, &oversized, "req-oversized"),
            Err(Error::Denied(Rejection::ValidationFailed))
        );
        assert!(audit_for_request(&store, "req-oversized").is_empty());
        assert_eq!(
            read_run(&mut store, "", &oversized, "req-oversized-auth"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let oversized_auth = audit_for_request(&store, "req-oversized-auth");
        assert_eq!(oversized_auth.len(), 1);
        assert_eq!(oversized_auth[0].event, "auth_missing");
        let max_run_id = "y".repeat(crate::runs::MAX_DETECTION_ID_BYTES);
        assert_eq!(
            read_run(&mut store, &owner_token, &max_run_id, "req-max-id"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert!(audit_for_request(&store, "req-max-id").is_empty());

        assert_eq!(
            read_coverage(&mut store, &owner_token, "run-1", "req-not-ready"),
            Err(Error::Denied(Rejection::RunNotReady))
        );
        assert!(audit_for_request(&store, "req-not-ready").is_empty());
        let claimed = claim_next(&mut store, 300).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-1");
        assert_eq!(
            read_coverage(
                &mut store,
                &owner_token,
                "run-1",
                "req-running-not-ready"
            ),
            Err(Error::Denied(Rejection::RunNotReady))
        );
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            complete(&tx, "run-1", 400).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            read_coverage(&mut store, &other_token, "run-1", "req-ready-other"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            audit_for_request(&store, "req-ready-other")[0].event,
            "ownership_denied"
        );
        for (token, request_id) in [
            (&owner_token, "req-ready-owner"),
            (&admin_token, "req-ready-admin"),
        ] {
            let error = read_coverage(&mut store, token, "run-1", request_id).unwrap_err();
            let Error::Detection(detail) = error else {
                panic!("authorized ready read must pass authorization then fail corrupt coverage");
            };
            let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
            assert_eq!(diagnostic.stage.as_str(), "persistence");
            assert_eq!(diagnostic.cause.as_str(), "storage_corrupt");
            assert!(!diagnostic.retryable);
        }

        let (orphan_owner_id, orphan_owner_token) =
            provision(&mut store, "orphan-owner", Role::Member);
        accept(&mut store, "run-orphan", &orphan_owner_id, "req-orphan", 500).unwrap();
        store
            .delete_user(Actor::Local, &orphan_owner_id, "test-delete")
            .unwrap();
        assert_eq!(
            read_run(&mut store, &orphan_owner_token, "run-orphan", "req-orphan-token"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(audit_for_request(&store, "req-orphan-token").len(), 1);
        let orphan_detail =
            read_run(&mut store, &admin_token, "run-orphan", "req-orphan-admin").unwrap();
        assert_eq!(orphan_detail.run_id.0, "run-orphan");
        assert_eq!(
            read_run(&mut store, &other_token, "run-orphan", "req-orphan-other"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            audit_for_request(&store, "req-orphan-other")[0].event,
            "ownership_denied"
        );

        let (reused_id, reused_token) = provision(&mut store, "orphan-owner", Role::Member);
        assert_ne!(reused_id, orphan_owner_id);
        assert_eq!(
            read_run(&mut store, &reused_token, "run-orphan", "req-orphan-reused"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            audit_for_request(&store, "req-orphan-reused")[0].event,
            "ownership_denied"
        );

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let actor = authenticate_audited(&tx, &owner_token, "req-split", 900).unwrap();
        assert_eq!(actor.user_id, owner_id);
        authorize_run_audited(&tx, &actor, "run-1", true, "req-split", 900).unwrap();
        tx.commit().unwrap();

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let other_actor = authenticate_audited(&tx, &other_token, "req-split-other", 901).unwrap();
        assert_eq!(
            authorize_run_audited(&tx, &other_actor, "run-1", true, "req-split-other", 901),
            Err(Error::Denied(Rejection::NotFound))
        );
        tx.commit().unwrap();
        let split_denial = audit_for_request(&store, "req-split-other");
        assert_eq!(split_denial.len(), 1);
        assert_eq!(split_denial[0].event, "ownership_denied");
        assert_eq!(split_denial[0].principal_id.as_deref(), Some(other_id.as_str()));

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            authenticate_audited(&tx, "", "req-split-missing", 902),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        tx.commit().unwrap();
        let split_auth = audit_for_request(&store, "req-split-missing");
        assert_eq!(split_auth.len(), 1);
        assert_eq!(split_auth[0].event, "auth_missing");
    }

    #[test]
    fn audit_failure_rolls_back_acceptance_and_returns_storage_on_denial() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let (owner_id, _owner_token) = provision(&mut store, "owner-1", Role::Member);
        let (_other_id, other_token) = provision(&mut store, "other-1", Role::Member);
        accept(&mut store, "run-1", &owner_id, "req-accept", 100).unwrap();
        let audits_before = audit_rows(&store).len();

        store
            .conn
            .execute_batch(
                "CREATE TRIGGER queue_test_fail_audit
                 BEFORE INSERT ON audit
                 BEGIN
                     SELECT RAISE(ABORT, 'audit unavailable');
                 END;",
            )
            .unwrap();

        let denied = crate::runs::get_run(&mut store, &other_token, "run-1", "req-denied", 110);
        let Error::Detection(detail) = denied.unwrap_err() else {
            panic!("audit failure during denial must fail closed as detection error");
        };
        let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(diagnostic.stage.as_str(), "persistence");
        assert_eq!(diagnostic.cause.as_str(), "storage_unavailable");
        assert!(diagnostic.retryable);
        assert_eq!(audit_rows(&store).len(), audits_before);

        let rollout_fixture = stored_fixture("run-rollback");
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let result = accept_in_tx(
            &tx,
            &accept_request(
                &rollout_fixture,
                "run-rollback",
                "owner-1",
                "req-rollback",
                120,
            ),
        );
        assert_eq!(result, Err(Error::Storage));
        drop(tx);
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 1);
        assert!(load_run(&store.conn, "run-rollback").unwrap().is_none());
        assert_eq!(audit_rows(&store).len(), audits_before);

        store
            .conn
            .execute_batch("DROP TRIGGER queue_test_fail_audit;")
            .unwrap();
    }

    #[test]
    fn persisted_corrupt_before_claim_fails_terminally_and_queue_proceeds() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let (owner_id, token) = provision(&mut store, "corrupt-owner", Role::Member);
        let corrupt_runs = [
            ("run-bad-payload", "payload"),
            ("run-bad-context", "accepted_context"),
            ("run-bad-manifest", "manifest"),
            ("run-bad-versions", "versions"),
            ("run-bad-exclusions", "exclusions"),
            ("run-bad-id-mismatch", "payload_other"),
        ];
        for (index, (run_id, _)) in corrupt_runs.iter().enumerate() {
            accept(
                &mut store,
                run_id,
                &owner_id,
                &format!("req-accept-{index}"),
                100 + index as i64,
            )
            .unwrap();
        }
        accept(&mut store, "run-good", &owner_id, "req-good", 200).unwrap();

        // Model corrupt persisted bytes discovered before any worker result
        // exists. Dropping the immutability trigger allows the test to
        // reproduce a damaged database record directly.
        store
            .conn
            .execute_batch("DROP TRIGGER queue_runs_preserve_immutable")
            .unwrap();
        let bad = b"{not valid json".to_vec();
        let other_payload = stored_fixture("run-other").payload;
        for (run_id, kind) in corrupt_runs {
            let (column, bytes): (&str, &[u8]) = match kind {
                "payload" => ("payload", bad.as_slice()),
                "accepted_context" => ("accepted_context", bad.as_slice()),
                "manifest" => ("manifest", bad.as_slice()),
                "versions" => ("versions", bad.as_slice()),
                "exclusions" => ("exclusions", bad.as_slice()),
                "payload_other" => ("payload", other_payload.as_slice()),
                _ => unreachable!(),
            };
            let sql = format!("UPDATE queue_runs SET {column} = ?1 WHERE run_id = ?2");
            let changed = store.conn.execute(&sql, params![bytes, run_id]).unwrap();
            assert_eq!(changed, 1, "{run_id}");
        }

        // The first claim fails every corrupt accepted job terminally in
        // acceptance order and returns the next valid job in the same call,
        // without needing any prepared handoff.
        let claimed = claim_next(&mut store, 1_000).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-good");
        assert_eq!(claimed.started_at, 1_000);
        assert_eq!(stored(&store, "run-good").state, QueueState::Running);
        assert_eq!(audit_for_request(&store, "req-good")[1].event, "run_started");

        let mut failure_request_ids = std::collections::BTreeSet::new();
        for (run_id, kind) in corrupt_runs {
            let failed = stored(&store, run_id);
            assert_eq!(failed.state, QueueState::Failed, "{run_id}");
            assert_eq!(failed.started_at, None, "{run_id}");
            assert_eq!(failed.finished_at, Some(1_000), "{run_id}");
            let failure = failed.failure.expect("persisted corrupt failure");
            assert_eq!(failure.code, "internal_error");
            assert_eq!(failure.stage, "persistence");
            assert_eq!(failure.cause, "storage_corrupt");
            assert_eq!(failure.invariant, None);
            assert_eq!(failure.pair_id, None);
            assert!(!failure.retryable);
            assert_eq!(failure.at, 1_000);
            assert!(!failure.request_id.is_empty());
            assert!(failure_request_ids.insert(failure.request_id.clone()));

            let audit = audit_for_request(&store, &failure.request_id);
            assert_eq!(audit.len(), 1, "{run_id}");
            assert_eq!(audit[0].event, "run_failed");
            assert_eq!(audit[0].principal_id.as_deref(), Some(owner_id.as_str()));
            assert_eq!(audit[0].run_id.as_deref(), Some(run_id));
            assert_eq!(audit[0].pair_id, None);
            assert_eq!(audit[0].invariant, None);
            assert_eq!(audit[0].at, 1_000);
            assert_eq!(audit[0].error_code.as_deref(), Some("internal_error"));
            assert_eq!(audit[0].stage.as_deref(), Some("persistence"));
            assert_eq!(audit[0].cause.as_deref(), Some("storage_corrupt"));

            let detail_corrupt = matches!(kind, "manifest" | "versions" | "exclusions");
            let get_request_id = format!("req-get-{run_id}");
            let outcome = crate::runs::get_run(&mut store, &token, run_id, &get_request_id, 1_500);
            if detail_corrupt {
                let Error::Detection(detail) = outcome.unwrap_err() else {
                    panic!("{run_id} must return a redacted detection failure");
                };
                assert_eq!(detail.code.0, "internal_error");
                assert_eq!(detail.message, "internal error");
                assert_eq!(detail.request_id.0, get_request_id);
                let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
                assert_eq!(diagnostic.stage.as_str(), "persistence");
                assert_eq!(diagnostic.cause.as_str(), "storage_corrupt");
                assert_eq!(diagnostic.invariant, None);
                assert!(!diagnostic.retryable);
                assert_eq!(diagnostic.run_id.as_deref(), Some(run_id));
                assert_eq!(diagnostic.pair_id, None);
            } else {
                let detail = outcome.expect("job-only corruption keeps detail readable");
                assert_eq!(detail.state, crate::dto::RunState::Failed);
                let response = detail.failure.expect("stored failure projection");
                assert_eq!(response, failure_response(run_id, &failure));
            }
            assert_eq!(
                stored(&store, run_id).failure,
                Some(failure),
                "{run_id} terminal failure must remain unchanged"
            );
        }
        assert_eq!(failure_request_ids.len(), corrupt_runs.len());

        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            complete(&tx, "run-good", 1_100).unwrap();
            tx.commit().unwrap();
        }
        assert!(claim_next(&mut store, 1_200).unwrap().is_none());

        // A corrupt job that is the only accepted work is failed terminally
        // and claim_next returns None with no prepared handoff.
        accept(&mut store, "run-alone", &owner_id, "req-alone", 2_000).unwrap();
        store
            .conn
            .execute(
                "UPDATE queue_runs SET payload = ?1 WHERE run_id = 'run-alone'",
                params![b"{bad".as_slice()],
            )
            .unwrap();
        assert!(claim_next(&mut store, 2_100).unwrap().is_none());
        let alone = stored(&store, "run-alone");
        assert_eq!(alone.state, QueueState::Failed);
        assert_eq!(alone.started_at, None);
        assert_eq!(alone.finished_at, Some(2_100));
        let alone_failure = alone.failure.unwrap();
        assert_eq!(alone_failure.code, "internal_error");
        assert_eq!(alone_failure.stage, "persistence");
        assert_eq!(alone_failure.cause, "storage_corrupt");
        assert_eq!(
            audit_for_request(&store, &alone_failure.request_id)[0].event,
            "run_failed"
        );
        let alone_detail =
            crate::runs::get_run(&mut store, &token, "run-alone", "req-get-alone", 2_200).unwrap();
        assert_eq!(alone_detail.state, crate::dto::RunState::Failed);
        assert_eq!(
            alone_detail.failure.expect("stored failure projection"),
            failure_response("run-alone", &alone_failure)
        );
        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'accepted'"
            ),
            0
        );
    }

    #[test]
    fn failure_rows_enforce_exact_mapping_and_immutability() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        accept(&mut store, "run-1", "owner-1", "req-accept", 100).unwrap();
        let claimed = claim_next(&mut store, 200).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-1");

        let invalid_updates = [
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'core_output_invalid', failure_stage = 'core_output_validation', \
             failure_cause = 'core_output_invariant_failed', failure_invariant = NULL, \
             failure_retryable = 0, failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'core_output_invalid', failure_stage = 'core_output_validation', \
             failure_cause = 'core_output_invariant_failed', failure_invariant = 'pair_identity', \
             failure_retryable = 1, failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'internal_error', failure_stage = 'persistence', \
             failure_cause = 'storage_corrupt', failure_retryable = 1, \
             failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'internal_error', failure_stage = 'persistence', \
             failure_cause = 'storage_unavailable', failure_retryable = 0, \
             failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'internal_error', failure_stage = 'persistence', \
             failure_cause = 'storage_corrupt', failure_invariant = 'pair_identity', \
             failure_retryable = 0, failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'internal_error', failure_stage = 'queue', \
             failure_cause = 'queue_io_failed', failure_retryable = 0, \
             failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET state = 'failed', finished_at = 300, \
             failure_code = 'internal_error', failure_stage = 'core_execution', \
             failure_cause = 'core_execution_failed', failure_pair_id = '', \
             failure_retryable = 0, failure_request_id = 'req-f', failure_at = 300 \
             WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET failure_pair_id = 'pair-early' WHERE run_id = 'run-1'",
        ];
        for sql in invalid_updates {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        assert_eq!(stored(&store, "run-1").state, QueueState::Running);

        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            fail_core_output(&tx, "run-1", 400, Some("pair_identity"), None).unwrap();
            tx.commit().unwrap();
        }
        let failed = stored(&store, "run-1");
        assert_eq!(failed.state, QueueState::Failed);
        let failure = failed.failure.expect("failure");
        assert_eq!(failure.invariant.as_deref(), Some("pair_identity"));
        assert_eq!(failure.pair_id, None);
        for sql in [
            "UPDATE queue_runs SET failure_pair_id = 'pair-late' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET failure_invariant = 'pair_orientation' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET failure_request_id = 'other' WHERE run_id = 'run-1'",
            "UPDATE queue_runs SET failure_code = 'internal_error' WHERE run_id = 'run-1'",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        let unchanged = stored(&store, "run-1").failure.expect("failure");
        assert_eq!(unchanged, failure);
    }

    #[test]
    fn decode_failure_rejects_invalid_rows() {
        let valid = decode_failure(
            Some("internal_error".to_owned()),
            Some("execution".to_owned()),
            Some("worker_interrupted".to_owned()),
            None,
            Some("pair-1".to_owned()),
            Some(0),
            Some("req-1".to_owned()),
            Some(1),
        )
        .unwrap()
        .expect("valid failure");
        assert_eq!(valid.pair_id.as_deref(), Some("pair-1"));
        assert_eq!(valid.retryable, false);

        let valid_retryable = decode_failure(
            Some("internal_error".to_owned()),
            Some("persistence".to_owned()),
            Some("storage_unavailable".to_owned()),
            None,
            None,
            Some(1),
            Some("req-1".to_owned()),
            Some(1),
        )
        .unwrap()
        .expect("valid retryable failure");
        assert!(valid_retryable.retryable);

        let invalid_cases: Vec<(
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
        )> = vec![
            (
                Some("internal_error".to_owned()),
                Some("response_projection".to_owned()),
                Some("serialization_failed".to_owned()),
                None,
                None,
                Some(1),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("core_output_invalid".to_owned()),
                Some("core_output_validation".to_owned()),
                Some("core_output_invariant_failed".to_owned()),
                None,
                None,
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("persistence".to_owned()),
                Some("storage_corrupt".to_owned()),
                Some("pair_identity".to_owned()),
                None,
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("persistence".to_owned()),
                Some("storage_unavailable".to_owned()),
                None,
                None,
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("worker_interrupted".to_owned()),
                None,
                Some(String::new()),
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("worker_interrupted".to_owned()),
                Some("pair_identity".to_owned()),
                None,
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("worker_interrupted".to_owned()),
                None,
                None,
                Some(0),
                Some(String::new()),
                Some(1),
            ),
            (
                Some("internal_error".to_owned()),
                Some("execution".to_owned()),
                Some("not_a_cause".to_owned()),
                None,
                None,
                Some(0),
                Some("req-1".to_owned()),
                Some(1),
            ),
        ];
        for (code, stage, cause, invariant, pair_id, retryable, request_id, at) in invalid_cases {
            assert!(
                decode_failure(code, stage, cause, invariant, pair_id, retryable, request_id, at)
                    .is_err()
            );
        }
    }

    #[test]
    fn core_failure_and_request_id_round_trip_across_reopen() {
        let temp = TempDb::new("core-roundtrip");
        let first_response;
        let failure_before;
        {
            let mut store = Store::create(&temp.path).unwrap();
            accept(&mut store, "run-core", "owner-1", "req-accept", 100).unwrap();
            assert_eq!(claim_next(&mut store, 200).unwrap().unwrap().run_id, "run-core");
            let failure;
            {
                let tx = store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                failure = fail_core_output(
                    &tx,
                    "run-core",
                    300,
                    Some("evidence_hash_mismatch"),
                    Some("pair-core"),
                )
                .unwrap();
                tx.commit().unwrap();
            }
            failure_before = failure.clone();
            first_response = failure_response("run-core", &failure);
            let audit = audit_for_request(&store, &failure.request_id);
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].run_id.as_deref(), Some("run-core"));
            assert_eq!(audit[0].pair_id.as_deref(), Some("pair-core"));
            assert_eq!(audit[0].invariant.as_deref(), Some("evidence_hash_mismatch"));
        }

        let reopened = Store::open(&temp.path).unwrap();
        let stored_run = load_run(&reopened.conn, "run-core").unwrap().unwrap();
        let failure = stored_run.failure.expect("persisted failure");
        assert_eq!(failure, failure_before);
        assert_eq!(failure.request_id, failure_before.request_id);
        assert_eq!(failure.pair_id.as_deref(), Some("pair-core"));
        let second_response = failure_response("run-core", &failure);
        assert_eq!(second_response, first_response);
        let audit = audit_for_request(&reopened, &failure.request_id);
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "run_failed");
        assert_eq!(audit[0].pair_id.as_deref(), Some("pair-core"));
        assert_eq!(audit[0].invariant.as_deref(), Some("evidence_hash_mismatch"));
        let diagnostic = second_response
            .error
            .diagnostic
            .as_ref()
            .expect("diagnostic");
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-core"));
        assert_eq!(diagnostic.pair_id.as_deref(), Some("pair-core"));
        assert_eq!(
            diagnostic.invariant.map(|value| value.as_str()),
            Some("evidence_hash_mismatch")
        );
        assert!(!diagnostic.retryable);
        assert_eq!(second_response.error.code.0, "core_output_invalid");
        assert_eq!(second_response.error.message, "core output invalid");
    }

    #[test]
    fn claim_commit_failure_logs_staged_corrupt_failure_and_returns_detection() {
        let temp = TempDb::new("claim-commit-stage");
        let mut store = Store::create(&temp.path).unwrap();
        accept(&mut store, "run-corrupt", "owner-1", "req-accept", 100).unwrap();
        store
            .conn
            .execute_batch("DROP TRIGGER queue_runs_preserve_immutable;")
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE queue_runs SET payload = ?1 WHERE run_id = 'run-corrupt'",
                params![b"{bad".as_slice()],
            )
            .unwrap();
        store
            .conn
            .busy_timeout(std::time::Duration::from_millis(0))
            .unwrap();
        let reader = lock_read_snapshot(&temp.path);
        let _ = foundation::take_operational_logs();
        let error = claim_next(&mut store, 200).unwrap_err();
        let Error::Detection(detail) = error else {
            panic!("expected correlated detection failure");
        };
        let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(detail.code.0, "internal_error");
        assert_eq!(detail.message, "internal error");
        assert_eq!(diagnostic.stage.as_str(), "persistence");
        assert_eq!(diagnostic.cause.as_str(), "storage_corrupt");
        assert_eq!(diagnostic.invariant, None);
        assert!(!diagnostic.retryable);
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-corrupt"));
        assert_eq!(diagnostic.pair_id, None);
        let logs = foundation::take_operational_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0],
            foundation::operational_failure_line(
                "run_failed",
                &detail.request_id.0,
                "internal_error",
                "persistence",
                "storage_corrupt",
                None,
                false,
                Some("run-corrupt"),
                None,
            )
        );
        reader.execute_batch("ROLLBACK;").unwrap();
        drop(reader);
        let stored_run = stored(&store, "run-corrupt");
        assert_eq!(stored_run.state, QueueState::Accepted);
        assert_eq!(stored_run.failure, None);
    }

    #[test]
    fn claim_commit_failure_without_staged_failure_logs_transaction_failed() {
        let temp = TempDb::new("claim-commit-synthetic");
        let mut store = Store::create(&temp.path).unwrap();
        accept(&mut store, "run-valid", "owner-1", "req-accept", 100).unwrap();
        store
            .conn
            .busy_timeout(std::time::Duration::from_millis(0))
            .unwrap();
        let reader = lock_read_snapshot(&temp.path);
        let _ = foundation::take_operational_logs();
        let error = claim_next(&mut store, 200).unwrap_err();
        let Error::Detection(detail) = error else {
            panic!("expected correlated detection failure");
        };
        let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(detail.code.0, "internal_error");
        assert_eq!(diagnostic.stage.as_str(), "persistence");
        assert_eq!(diagnostic.cause.as_str(), "transaction_failed");
        assert_eq!(diagnostic.invariant, None);
        assert!(diagnostic.retryable);
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-valid"));
        assert_eq!(diagnostic.pair_id, None);
        let logs = foundation::take_operational_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0],
            foundation::operational_failure_line(
                "run_failed",
                &detail.request_id.0,
                "internal_error",
                "persistence",
                "transaction_failed",
                None,
                true,
                Some("run-valid"),
                None,
            )
        );
        reader.execute_batch("ROLLBACK;").unwrap();
        drop(reader);
        let stored_run = stored(&store, "run-valid");
        assert_eq!(stored_run.state, QueueState::Accepted);
        assert_eq!(stored_run.started_at, None);
    }

    #[test]
    fn recovery_commit_failure_logs_staged_interruption_and_returns_detection() {
        let temp = TempDb::new("recovery-commit");
        let mut store = Store::create(&temp.path).unwrap();
        accept(&mut store, "run-recover", "owner-1", "req-accept", 100).unwrap();
        assert_eq!(
            claim_next(&mut store, 200).unwrap().unwrap().run_id,
            "run-recover"
        );
        store
            .conn
            .busy_timeout(std::time::Duration::from_millis(0))
            .unwrap();
        let reader = lock_read_snapshot(&temp.path);
        let _ = foundation::take_operational_logs();
        let error = recover_on_startup(&mut store, 300).unwrap_err();
        let Error::Detection(detail) = error else {
            panic!("expected correlated detection failure");
        };
        let diagnostic = detail.diagnostic.as_ref().expect("diagnostic");
        assert_eq!(detail.code.0, "internal_error");
        assert_eq!(diagnostic.stage.as_str(), "execution");
        assert_eq!(diagnostic.cause.as_str(), "worker_interrupted");
        assert_eq!(diagnostic.invariant, None);
        assert!(!diagnostic.retryable);
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-recover"));
        assert_eq!(diagnostic.pair_id, None);
        let logs = foundation::take_operational_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0],
            foundation::operational_failure_line(
                "run_interrupted",
                &detail.request_id.0,
                "internal_error",
                "execution",
                "worker_interrupted",
                None,
                false,
                Some("run-recover"),
                None,
            )
        );
        reader.execute_batch("ROLLBACK;").unwrap();
        drop(reader);
        let stored_run = stored(&store, "run-recover");
        assert_eq!(stored_run.state, QueueState::Running);
        assert_eq!(stored_run.failure, None);
        assert_eq!(stored_run.finished_at, None);
    }
}
