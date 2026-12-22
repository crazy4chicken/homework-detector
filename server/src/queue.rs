//! Durable bounded run queue and startup recovery.
//!
//! This module is an internal server library boundary, not HTTP. Acceptance
//! authenticates and authorizes the submitting token in the same immediate
//! transaction as the queue mutation and audit record. Run payloads, manifest
//! summaries, and scopes are opaque validated data and are stored immutably.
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

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::foundation::{self, Error, Store};
use crate::identity::{self, Action, Scope};
use crate::policy::Rejection;

/// Maximum number of accepted runs waiting for the single worker.
pub const MAX_WAITING: i64 = 8;

const RUN_STATE_ACCEPTED: &str = "accepted";
const RUN_STATE_RUNNING: &str = "running";
const RUN_STATE_FAILED: &str = "failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    Accepted,
    Running,
    Failed,
}

impl QueueState {
    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            RUN_STATE_ACCEPTED => Ok(Self::Accepted),
            RUN_STATE_RUNNING => Ok(Self::Running),
            RUN_STATE_FAILED => Ok(Self::Failed),
            _ => Err(Error::Storage),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    pub code: String,
    pub stage: String,
    pub cause: String,
    pub invariant: Option<String>,
    pub retryable: bool,
    pub request_id: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSnapshot {
    pub run_id: String,
    pub state: QueueState,
    pub manifest: Vec<u8>,
    pub scopes: Vec<Scope>,
    pub accepted_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub failure: Option<RunFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedRun {
    pub run_id: String,
    pub acceptance_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    pub run_id: String,
    pub payload: Vec<u8>,
    pub manifest: Vec<u8>,
    pub scopes: Vec<Scope>,
    pub accepted_at: i64,
    pub started_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedRun {
    pub run_id: String,
    pub failure_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub interrupted: Vec<InterruptedRun>,
}

pub struct AcceptRequest<'a> {
    pub run_id: &'a str,
    pub payload: &'a [u8],
    pub manifest: &'a [u8],
    pub scopes: &'a [Scope],
    pub token: &'a str,
    pub request_id: &'a str,
    pub at: i64,
}

/// Create the queue tables, constraints, and immutability protections.
pub(crate) fn init(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS queue_runs (
            run_id TEXT PRIMARY KEY NOT NULL,
            acceptance_seq INTEGER NOT NULL UNIQUE,
            state TEXT NOT NULL CHECK (state IN ('accepted', 'running', 'failed')),
            payload BLOB NOT NULL,
            manifest BLOB NOT NULL,
            request_id TEXT NOT NULL,
            principal_id TEXT NOT NULL,
            accepted_at INTEGER NOT NULL,
            started_at INTEGER,
            finished_at INTEGER,
            failure_code TEXT,
            failure_stage TEXT,
            failure_cause TEXT,
            failure_invariant TEXT,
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
                    AND failure_retryable IS NULL
                    AND failure_request_id IS NULL
                    AND failure_at IS NULL)
                OR
                (state = 'failed'
                    AND finished_at IS NOT NULL
                    AND failure_code IS NOT NULL
                    AND failure_stage IS NOT NULL
                    AND failure_cause IS NOT NULL
                    AND failure_retryable IN (0, 1)
                    AND failure_request_id IS NOT NULL
                    AND failure_at = finished_at)
            )
        );

        CREATE TABLE IF NOT EXISTS queue_run_scopes (
            run_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            assignment_id TEXT NOT NULL,
            cohort_id TEXT NOT NULL,
            PRIMARY KEY (run_id, position),
            FOREIGN KEY (run_id) REFERENCES queue_runs (run_id)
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
            payload,
            manifest,
            request_id,
            principal_id,
            accepted_at
        ON queue_runs
        BEGIN
            SELECT RAISE(ABORT, 'queue run immutable field');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_runs_state_transitions
        BEFORE UPDATE OF state ON queue_runs
        WHEN NOT (
            (OLD.state = 'accepted' AND NEW.state = 'running')
            OR (OLD.state = 'running' AND NEW.state = 'failed')
        )
        BEGIN
            SELECT RAISE(ABORT, 'queue run state transition');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_runs_retained
        BEFORE DELETE ON queue_runs
        BEGIN
            SELECT RAISE(ABORT, 'queue run retained');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_run_scopes_preserve
        BEFORE UPDATE ON queue_run_scopes
        BEGIN
            SELECT RAISE(ABORT, 'queue run scopes immutable');
        END;

        CREATE TRIGGER IF NOT EXISTS queue_run_scopes_retained
        BEFORE DELETE ON queue_run_scopes
        BEGIN
            SELECT RAISE(ABORT, 'queue run scopes retained');
        END;
        "#,
    )?;
    Ok(())
}

/// Authenticate a submission and durably accept it into the bounded queue.
///
/// Authorization, duplicate and capacity checks, the immutable run record, its
/// scopes, and the audit entry all live in one immediate transaction. A denial
/// audit failure aborts the whole operation as a storage failure instead of
/// fabricating a denial.
pub fn accept_run(store: &mut Store, request: AcceptRequest<'_>) -> Result<AcceptedRun, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    let principal = match identity::authorize(&tx, request.token, Action::Submit, request.scopes) {
        Ok(principal) => principal,
        Err(Error::Denied(rejection)) => {
            audit_denial(
                &tx,
                request.token,
                rejection,
                request.request_id,
                None,
                request.at,
            )?;
            tx.commit()?;
            return Err(Error::Denied(rejection));
        }
        Err(other) => return Err(other),
    };

    let duplicate: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE run_id = ?1)",
        params![request.run_id],
        |row| row.get(0),
    )?;
    if duplicate != 0 {
        return Err(Error::Denied(Rejection::DuplicateRunId));
    }

    let waiting: i64 = tx.query_row(
        "SELECT COUNT(*) FROM queue_runs WHERE state = ?1",
        params![RUN_STATE_ACCEPTED],
        |row| row.get(0),
    )?;
    if waiting >= MAX_WAITING {
        foundation::audit(
            &tx,
            "queue_saturated",
            request.request_id,
            Some(principal.as_str()),
            Some(request.run_id),
            request.at,
        )?;
        tx.commit()?;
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
            state,
            payload,
            manifest,
            request_id,
            principal_id,
            accepted_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            request.run_id,
            acceptance_seq,
            RUN_STATE_ACCEPTED,
            request.payload,
            request.manifest,
            request.request_id,
            principal.as_str(),
            request.at,
        ],
    )?;
    for (position, scope) in request.scopes.iter().enumerate() {
        tx.execute(
            "INSERT INTO queue_run_scopes (run_id, position, assignment_id, cohort_id)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                request.run_id,
                position as i64,
                scope.assignment_id.as_str(),
                scope.cohort_id.as_str(),
            ],
        )?;
    }
    foundation::audit(
        &tx,
        "run_accepted",
        request.request_id,
        Some(principal.as_str()),
        Some(request.run_id),
        request.at,
    )?;
    tx.commit()?;

    Ok(AcceptedRun {
        run_id: request.run_id.to_owned(),
        acceptance_seq,
    })
}

/// Claim the next accepted run, preserving acceptance order.
///
/// Claiming while a run is already `running` returns `None`.
///
/// # Scheduler exclusivity precondition
///
/// The caller MUST hold single-scheduler exclusivity across startup recovery,
/// this claim, and the entire execution of the returned job. The immediate
/// transaction only serializes state changes; it does not prevent another
/// connection from calling [`recover_on_startup`] while the claimed job is
/// still executing. No lock file is used; enforcing exclusivity is the caller's
/// responsibility.
pub fn claim_next(store: &mut Store, at: i64) -> Result<Option<ClaimedJob>, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    let running: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE state = ?1)",
        params![RUN_STATE_RUNNING],
        |row| row.get(0),
    )?;
    if running != 0 {
        tx.commit()?;
        return Ok(None);
    }

    let next = tx
        .query_row(
            "SELECT run_id, payload, manifest, request_id, principal_id, accepted_at
             FROM queue_runs
             WHERE state = ?1
             ORDER BY acceptance_seq ASC, run_id ASC
             LIMIT 1",
            params![RUN_STATE_ACCEPTED],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;

    let Some((run_id, payload, manifest, request_id, principal_id, accepted_at)) = next else {
        tx.commit()?;
        return Ok(None);
    };

    let scopes = load_scopes(&tx, &run_id)?;
    let changed = tx.execute(
        "UPDATE queue_runs
         SET state = ?1, started_at = ?2
         WHERE run_id = ?3 AND state = ?4",
        params![RUN_STATE_RUNNING, at, run_id, RUN_STATE_ACCEPTED],
    )?;
    if changed != 1 {
        return Err(Error::Storage);
    }
    foundation::audit(
        &tx,
        "run_started",
        &request_id,
        Some(principal_id.as_str()),
        Some(run_id.as_str()),
        at,
    )?;
    tx.commit()?;

    Ok(Some(ClaimedJob {
        run_id,
        payload,
        manifest,
        scopes,
        accepted_at,
        started_at: at,
    }))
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
/// claimed job. The immediate transaction does not prevent recovering a job
/// that another live worker still owns after its claim committed; no lock file
/// is used, so enforcing exclusivity is the caller's responsibility.
pub fn recover_on_startup(store: &mut Store, at: i64) -> Result<RecoveryReport, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    let running = {
        let mut statement = tx.prepare(
            "SELECT run_id
             FROM queue_runs
             WHERE state = ?1
             ORDER BY acceptance_seq ASC, run_id ASC",
        )?;
        let rows = statement
            .query_map(params![RUN_STATE_RUNNING], |row| row.get::<_, String>(0))?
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
            retryable: false,
            request_id: new_request_id(&tx)?,
            at,
        };
        let changed = tx.execute(
            "UPDATE queue_runs
             SET state = ?1,
                 finished_at = ?2,
                 failure_code = ?3,
                 failure_stage = ?4,
                 failure_cause = ?5,
                 failure_invariant = ?6,
                 failure_retryable = ?7,
                 failure_request_id = ?8,
                 failure_at = ?9
             WHERE run_id = ?10 AND state = ?11",
            params![
                RUN_STATE_FAILED,
                failure.at,
                failure.code.as_str(),
                failure.stage.as_str(),
                failure.cause.as_str(),
                failure.invariant.as_deref(),
                if failure.retryable { 1_i64 } else { 0_i64 },
                failure.request_id.as_str(),
                failure.at,
                run_id,
                RUN_STATE_RUNNING,
            ],
        )?;
        if changed != 1 {
            return Err(Error::Storage);
        }
        foundation::audit_interrupted(&tx, &run_id, at, &failure)?;
        interrupted.push(InterruptedRun {
            run_id,
            failure_request_id: failure.request_id,
        });
    }
    tx.commit()?;
    Ok(RecoveryReport { interrupted })
}

/// Read a run after authenticating `token` against the run's stored scopes.
///
/// Authentication and role precede resource lookup so an unauthenticated token
/// or wrong role is never concealed as `not_found`. Absent runs and runs
/// outside the token's explicit scope tuples both return concealed
/// `Error::Denied(Rejection::NotFound)`; a recognized denial is audited.
pub fn read_run(
    store: &mut Store,
    token: &str,
    run_id: &str,
    request_id: &str,
    at: i64,
) -> Result<RunSnapshot, Error> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    // A permitted role fails this empty-scope probe with NotFound; it only
    // establishes authentication and role before any run lookup and is not
    // itself audited.
    match identity::authorize(&tx, token, Action::Read, &[]) {
        Ok(_) | Err(Error::Denied(Rejection::NotFound)) => {}
        Err(Error::Denied(rejection)) => {
            audit_denial(&tx, token, rejection, request_id, None, at)?;
            tx.commit()?;
            return Err(Error::Denied(rejection));
        }
        Err(other) => return Err(other),
    }

    // Check stored scope tuples before any run data is read; an absent run has
    // no stored tuples and is concealed as not_found without a denial audit.
    let scopes = load_scopes(&tx, run_id)?;
    if scopes.is_empty() {
        return Err(Error::Denied(Rejection::NotFound));
    }

    match identity::authorize(&tx, token, Action::Read, &scopes) {
        Ok(_) => {}
        Err(Error::Denied(rejection)) => {
            let concealed = match rejection {
                Rejection::NotFound | Rejection::ScopeDenied => Rejection::NotFound,
                other => other,
            };
            audit_denial(&tx, token, concealed, request_id, Some(run_id), at)?;
            tx.commit()?;
            return Err(Error::Denied(concealed));
        }
        Err(other) => return Err(other),
    }

    let Some(snapshot) = load_run_metadata(&tx, run_id, scopes)? else {
        return Err(Error::Denied(Rejection::NotFound));
    };
    tx.commit()?;
    Ok(snapshot)
}

fn load_run_metadata(
    conn: &rusqlite::Connection,
    run_id: &str,
    scopes: Vec<Scope>,
) -> Result<Option<RunSnapshot>, Error> {
    let row = conn
        .query_row(
            "SELECT run_id,
                    state,
                    manifest,
                    accepted_at,
                    started_at,
                    finished_at,
                    failure_code,
                    failure_stage,
                    failure_cause,
                    failure_invariant,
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
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<i64>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<i64>>(12)?,
                ))
            },
        )
        .optional()?;

    let Some((
        run_id,
        state,
        manifest,
        accepted_at,
        started_at,
        finished_at,
        failure_code,
        failure_stage,
        failure_cause,
        failure_invariant,
        failure_retryable,
        failure_request_id,
        failure_at,
    )) = row
    else {
        return Ok(None);
    };

    let state = QueueState::parse(&state)?;
    let failure = match (
        failure_code,
        failure_stage,
        failure_cause,
        failure_retryable,
        failure_request_id,
        failure_at,
    ) {
        (Some(code), Some(stage), Some(cause), Some(retryable), Some(request_id), Some(at)) => {
            Some(RunFailure {
                code,
                stage,
                cause,
                invariant: failure_invariant,
                retryable: retryable != 0,
                request_id,
                at,
            })
        }
        (None, None, None, None, None, None) if failure_invariant.is_none() => None,
        _ => return Err(Error::Storage),
    };
    if (state == QueueState::Failed) != failure.is_some() {
        return Err(Error::Storage);
    }

    Ok(Some(RunSnapshot {
        run_id,
        state,
        manifest,
        scopes,
        accepted_at,
        started_at,
        finished_at,
        failure,
    }))
}

fn audit_denial(
    tx: &Transaction<'_>,
    token: &str,
    rejection: Rejection,
    request_id: &str,
    run_id: Option<&str>,
    at: i64,
) -> Result<(), Error> {
    let resolved = if token.is_empty() {
        None
    } else {
        identity::principal(tx, token)?
    };
    let event = denial_event(token, rejection, resolved.is_some());
    foundation::audit(tx, event, request_id, resolved.as_deref(), run_id, at)
}

fn denial_event(token: &str, rejection: Rejection, principal_known: bool) -> &'static str {
    match rejection {
        Rejection::Unauthenticated if token.is_empty() => "auth_missing",
        Rejection::Unauthenticated if !principal_known => "auth_invalid",
        Rejection::Unauthenticated => "auth_revoked",
        Rejection::InsufficientRole => "auth_role_denied",
        Rejection::ScopeDenied | Rejection::NotFound => "auth_scope_denied",
        _ => "auth_denied",
    }
}

fn load_scopes(conn: &rusqlite::Connection, run_id: &str) -> Result<Vec<Scope>, Error> {
    let mut statement = conn.prepare(
        "SELECT assignment_id, cohort_id
         FROM queue_run_scopes
         WHERE run_id = ?1
         ORDER BY position ASC",
    )?;
    let scopes = statement
        .query_map(params![run_id], |row| {
            Ok(Scope {
                assignment_id: row.get(0)?,
                cohort_id: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(scopes)
}

fn new_request_id(tx: &Transaction<'_>) -> Result<String, Error> {
    let id: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rusqlite::params;
    use serde_json::json;

    use super::*;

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
            Self { path }
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
            for suffix in ["-journal", "-wal", "-shm"] {
                let mut sidecar = self.path.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = std::fs::remove_file(PathBuf::from(sidecar));
            }
        }
    }

    struct AuditRow {
        event: String,
        request_id: String,
        principal_id: Option<String>,
        run_id: Option<String>,
        at: i64,
        error_code: Option<String>,
        stage: Option<String>,
        cause: Option<String>,
    }

    fn token(ch: char) -> String {
        ch.to_string().repeat(64)
    }

    fn scope(assignment_id: &str, cohort_id: &str) -> Scope {
        Scope {
            assignment_id: assignment_id.to_owned(),
            cohort_id: cohort_id.to_owned(),
        }
    }

    fn provision(
        store: &mut Store,
        token_value: &str,
        principal: &str,
        roles: &[&str],
        scopes: &[(&str, &str)],
    ) {
        let input = json!({
            "token": token_value,
            "principal_id": principal,
            "roles": roles,
            "scopes": scopes
                .iter()
                .map(|(assignment_id, cohort_id)| json!({
                    "assignment_id": assignment_id,
                    "cohort_id": cohort_id,
                }))
                .collect::<Vec<_>>(),
        });
        store.provision(input.to_string().as_bytes()).unwrap();
    }

    fn revoke(store: &mut Store, token_value: &str) {
        let input = json!({ "token": token_value });
        store.revoke(input.to_string().as_bytes()).unwrap();
    }

    fn accept_request<'a>(
        run_id: &'a str,
        payload: &'a [u8],
        manifest: &'a [u8],
        scopes: &'a [Scope],
        token_value: &'a str,
        request_id: &'a str,
        at: i64,
    ) -> AcceptRequest<'a> {
        AcceptRequest {
            run_id,
            payload,
            manifest,
            scopes,
            token: token_value,
            request_id,
            at,
        }
    }

    fn audit_rows(store: &Store) -> Vec<AuditRow> {
        let mut statement = store
            .conn
            .prepare(
                "SELECT event, request_id, principal_id, run_id, at, \
                 error_code, stage, cause \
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
                    at: row.get(4)?,
                    error_code: row.get(5)?,
                    stage: row.get(6)?,
                    cause: row.get(7)?,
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

    fn count(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn read_as(store: &mut Store, token: &str, run_id: &str) -> Result<RunSnapshot, Error> {
        read_run(store, token, run_id, "req-test-read", 1)
    }

    fn stored_payload(store: &Store, run_id: &str) -> Vec<u8> {
        store
            .conn
            .query_row(
                "SELECT payload FROM queue_runs WHERE run_id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn accepts_immutable_job_and_preserves_scopes_and_manifest() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1"), ("assignment-2", "cohort-2")],
        );

        let payload = vec![0x00, 0xff, b'o', b'p', b'a', b'q', b'u', b'e'];
        let manifest = br#"{"manifest":"summary","count":3}"#.to_vec();
        let scopes = vec![
            scope("assignment-2", "cohort-2"),
            scope("assignment-1", "cohort-1"),
        ];

        let accepted = accept_run(
            &mut store,
            accept_request(
                "run-1",
                &payload,
                &manifest,
                &scopes,
                &submitter,
                "req-accept",
                1_000,
            ),
        )
        .unwrap();
        assert_eq!(
            accepted,
            AcceptedRun {
                run_id: "run-1".to_owned(),
                acceptance_seq: 1,
            }
        );

        let snapshot = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(snapshot.state, QueueState::Accepted);
        assert_eq!(stored_payload(&store, "run-1"), payload);
        assert_eq!(snapshot.manifest, manifest);
        assert_eq!(snapshot.scopes, scopes);
        assert_eq!(snapshot.accepted_at, 1_000);
        assert_eq!(snapshot.started_at, None);
        assert_eq!(snapshot.finished_at, None);
        assert_eq!(snapshot.failure, None);

        let accepted_audits = audit_for_request(&store, "req-accept");
        assert_eq!(accepted_audits.len(), 1);
        assert_eq!(accepted_audits[0].event, "run_accepted");
        assert_eq!(
            accepted_audits[0].principal_id.as_deref(),
            Some("submitter-1")
        );
        assert_eq!(accepted_audits[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(accepted_audits[0].at, 1_000);

        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_runs SET payload = ?1 WHERE run_id = ?2",
                    params![b"tampered".as_slice(), "run-1"],
                )
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_runs SET manifest = ?1 WHERE run_id = ?2",
                    params![b"tampered".as_slice(), "run-1"],
                )
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_runs SET acceptance_seq = 99 WHERE run_id = ?1",
                    params!["run-1"],
                )
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_runs SET run_id = 'run-other' WHERE run_id = ?1",
                    params!["run-1"],
                )
                .is_err()
        );
        assert!(
            store
                .conn
                .execute("DELETE FROM queue_runs WHERE run_id = ?1", params!["run-1"],)
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_run_scopes SET assignment_id = 'tampered' WHERE run_id = ?1",
                    params!["run-1"],
                )
                .is_err()
        );
        assert!(
            store
                .conn
                .execute(
                    "DELETE FROM queue_run_scopes WHERE run_id = ?1",
                    params!["run-1"],
                )
                .is_err()
        );

        let unchanged = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(stored_payload(&store, "run-1"), payload);
        assert_eq!(unchanged.manifest, manifest);
        assert_eq!(unchanged.scopes, scopes);

        let claimed = claim_next(&mut store, 2_000).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-1");
        assert_eq!(claimed.payload, payload);
        assert_eq!(claimed.manifest, manifest);
        assert_eq!(claimed.scopes, scopes);
        assert_eq!(claimed.accepted_at, 1_000);
        assert_eq!(claimed.started_at, 2_000);

        let running = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(running.state, QueueState::Running);
        assert_eq!(running.started_at, Some(2_000));
        assert_eq!(running.failure, None);

        let started_audits = audit_rows(&store)
            .into_iter()
            .filter(|row| row.event == "run_started")
            .collect::<Vec<_>>();
        assert_eq!(started_audits.len(), 1);
        assert_eq!(started_audits[0].request_id, "req-accept");
        assert_eq!(
            started_audits[0].principal_id.as_deref(),
            Some("submitter-1")
        );
        assert_eq!(started_audits[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(started_audits[0].at, 2_000);

        assert!(claim_next(&mut store, 2_001).unwrap().is_none());
        assert!(
            store
                .conn
                .execute(
                    "UPDATE queue_runs SET state = 'accepted', started_at = NULL WHERE run_id = ?1",
                    params!["run-1"],
                )
                .is_err()
        );
        assert_eq!(
            read_as(&mut store, &submitter, "run-1").unwrap().state,
            QueueState::Running
        );
    }

    #[test]
    fn duplicate_wins_over_capacity_and_is_not_audited() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];

        let accepted = accept_run(
            &mut store,
            accept_request(
                "run-1",
                b"original",
                b"original-manifest",
                &scopes,
                &submitter,
                "req-1",
                100,
            ),
        )
        .unwrap();
        assert_eq!(accepted.acceptance_seq, 1);
        let audit_before = audit_rows(&store).len();

        let duplicate = accept_run(
            &mut store,
            accept_request(
                "run-1",
                b"replacement",
                b"replacement-manifest",
                &scopes,
                &submitter,
                "req-duplicate",
                101,
            ),
        );
        assert_eq!(duplicate, Err(Error::Denied(Rejection::DuplicateRunId)));
        assert_eq!(audit_rows(&store).len(), audit_before);
        assert!(audit_for_request(&store, "req-duplicate").is_empty());

        let snapshot = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(
            stored_payload(&store, "run-1").as_slice(),
            b"original".as_slice()
        );
        assert_eq!(
            snapshot.manifest.as_slice(),
            b"original-manifest".as_slice()
        );
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 1);

        let unauthenticated_duplicate = accept_run(
            &mut store,
            accept_request(
                "run-1",
                b"replacement",
                b"replacement-manifest",
                &scopes,
                "not-a-token",
                "req-unauth-duplicate",
                102,
            ),
        );
        assert_eq!(
            unauthenticated_duplicate,
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let denied = audit_for_request(&store, "req-unauth-duplicate");
        assert_eq!(denied.len(), 1);
        assert_eq!(denied[0].event, "auth_invalid");
        assert_eq!(denied[0].principal_id, None);
        assert_eq!(denied[0].run_id, None);
        assert_eq!(denied[0].at, 102);
        assert_eq!(
            stored_payload(&store, "run-1").as_slice(),
            b"original".as_slice()
        );
    }

    #[test]
    fn bounds_one_running_plus_eight_waiting_and_audits_saturation() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-cap",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];

        for index in 0..MAX_WAITING {
            let run_id = format!("run-{index:02}");
            let request_id = format!("req-{index:02}");
            let payload = format!("payload-{index}");
            let manifest = format!("manifest-{index}");
            let accepted = accept_run(
                &mut store,
                accept_request(
                    &run_id,
                    payload.as_bytes(),
                    manifest.as_bytes(),
                    &scopes,
                    &submitter,
                    &request_id,
                    10 + index,
                ),
            )
            .unwrap();
            assert_eq!(accepted.acceptance_seq, index + 1);
        }

        let saturated = accept_run(
            &mut store,
            accept_request(
                "run-08",
                b"payload-08",
                b"manifest-08",
                &scopes,
                &submitter,
                "req-08",
                20,
            ),
        );
        assert_eq!(saturated, Err(Error::Denied(Rejection::QueueSaturated)));
        assert_eq!(
            read_as(&mut store, &submitter, "run-08"),
            Err(Error::Denied(Rejection::NotFound))
        );
        let saturation_audit = audit_for_request(&store, "req-08");
        assert_eq!(saturation_audit.len(), 1);
        assert_eq!(saturation_audit[0].event, "queue_saturated");
        assert_eq!(
            saturation_audit[0].principal_id.as_deref(),
            Some("submitter-cap")
        );
        assert_eq!(saturation_audit[0].run_id.as_deref(), Some("run-08"));
        assert_eq!(saturation_audit[0].at, 20);

        let audit_before_duplicate = audit_rows(&store).len();
        let duplicate_full = accept_run(
            &mut store,
            accept_request(
                "run-00",
                b"other",
                b"other",
                &scopes,
                &submitter,
                "req-full-duplicate",
                21,
            ),
        );
        assert_eq!(
            duplicate_full,
            Err(Error::Denied(Rejection::DuplicateRunId))
        );
        assert_eq!(audit_rows(&store).len(), audit_before_duplicate);
        assert!(audit_for_request(&store, "req-full-duplicate").is_empty());

        let claimed = claim_next(&mut store, 100).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-00");
        assert!(claim_next(&mut store, 101).unwrap().is_none());

        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'accepted'"
            ),
            7
        );
        let accepted_08 = accept_run(
            &mut store,
            accept_request(
                "run-08",
                b"payload-08",
                b"manifest-08",
                &scopes,
                &submitter,
                "req-08-ok",
                102,
            ),
        )
        .unwrap();
        assert_eq!(accepted_08.acceptance_seq, 9);

        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'accepted'"
            ),
            8
        );
        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM queue_runs WHERE state = 'running'"
            ),
            1
        );

        let saturated_again = accept_run(
            &mut store,
            accept_request(
                "run-09",
                b"payload-09",
                b"manifest-09",
                &scopes,
                &submitter,
                "req-09",
                103,
            ),
        );
        assert_eq!(
            saturated_again,
            Err(Error::Denied(Rejection::QueueSaturated))
        );
        assert_eq!(
            read_as(&mut store, &submitter, "run-09"),
            Err(Error::Denied(Rejection::NotFound))
        );
        let second_saturation = audit_for_request(&store, "req-09");
        assert_eq!(second_saturation.len(), 1);
        assert_eq!(second_saturation[0].event, "queue_saturated");
        assert_eq!(second_saturation[0].run_id.as_deref(), Some("run-09"));
        assert_eq!(second_saturation[0].at, 103);
    }

    #[test]
    fn authentication_and_scope_failures_are_audited_without_runs() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        let reviewer = token('b');
        let revoked = token('c');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        provision(
            &mut store,
            &reviewer,
            "reviewer-1",
            &["reviewer"],
            &[("assignment-1", "cohort-1")],
        );
        provision(
            &mut store,
            &revoked,
            "revoked-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        revoke(&mut store, &revoked);

        let scopes = vec![scope("assignment-1", "cohort-1")];
        let payload = b"payload";
        let manifest = b"manifest";

        let missing = accept_run(
            &mut store,
            accept_request(
                "run-missing",
                payload,
                manifest,
                &scopes,
                "",
                "req-missing",
                1,
            ),
        );
        assert_eq!(missing, Err(Error::Denied(Rejection::Unauthenticated)));

        let invalid = accept_run(
            &mut store,
            accept_request(
                "run-invalid",
                payload,
                manifest,
                &scopes,
                "not-a-provisioned-token",
                "req-invalid",
                2,
            ),
        );
        assert_eq!(invalid, Err(Error::Denied(Rejection::Unauthenticated)));

        let revoked_result = accept_run(
            &mut store,
            accept_request(
                "run-revoked",
                payload,
                manifest,
                &scopes,
                &revoked,
                "req-revoked",
                3,
            ),
        );
        assert_eq!(
            revoked_result,
            Err(Error::Denied(Rejection::Unauthenticated))
        );

        let wrong_role = accept_run(
            &mut store,
            accept_request(
                "run-role", payload, manifest, &scopes, &reviewer, "req-role", 4,
            ),
        );
        assert_eq!(wrong_role, Err(Error::Denied(Rejection::InsufficientRole)));

        let out_of_scope = vec![scope("assignment-2", "cohort-2")];
        let scope_denied = accept_run(
            &mut store,
            accept_request(
                "run-scope",
                payload,
                manifest,
                &out_of_scope,
                &submitter,
                "req-scope",
                5,
            ),
        );
        assert_eq!(scope_denied, Err(Error::Denied(Rejection::ScopeDenied)));

        let empty_scopes: Vec<Scope> = Vec::new();
        let empty_denied = accept_run(
            &mut store,
            accept_request(
                "run-empty",
                payload,
                manifest,
                &empty_scopes,
                &submitter,
                "req-empty",
                6,
            ),
        );
        assert_eq!(empty_denied, Err(Error::Denied(Rejection::ScopeDenied)));

        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 0);
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_run_scopes"), 0);

        let cases = [
            ("req-missing", "auth_missing", None, 1),
            ("req-invalid", "auth_invalid", None, 2),
            ("req-revoked", "auth_revoked", Some("revoked-1"), 3),
            ("req-role", "auth_role_denied", Some("reviewer-1"), 4),
            ("req-scope", "auth_scope_denied", Some("submitter-1"), 5),
            ("req-empty", "auth_scope_denied", Some("submitter-1"), 6),
        ];
        for (request_id, event, principal, at) in cases {
            let rows = audit_for_request(&store, request_id);
            assert_eq!(rows.len(), 1, "request {request_id}");
            assert_eq!(rows[0].event, event, "request {request_id}");
            assert_eq!(rows[0].principal_id.as_deref(), principal);
            assert_eq!(rows[0].run_id, None);
            assert_eq!(rows[0].at, at);
        }

        let valid = accept_run(
            &mut store,
            accept_request(
                "run-valid",
                payload,
                manifest,
                &scopes,
                &submitter,
                "req-valid",
                7,
            ),
        )
        .unwrap();
        assert_eq!(valid.acceptance_seq, 1);
        assert_eq!(
            read_as(&mut store, &submitter, "run-valid").unwrap().state,
            QueueState::Accepted
        );
        for row in audit_rows(&store) {
            assert!(!row.event.contains(submitter.as_str()));
            assert!(!row.request_id.contains(submitter.as_str()));
            assert!(
                row.principal_id
                    .as_deref()
                    .map_or(true, |value| !value.contains(submitter.as_str()))
            );
        }
    }

    #[test]
    fn read_run_authorizes_stored_scopes_and_conceals_not_found() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        let reviewer = token('b');
        let other_scope_submitter = token('c');
        let unrecognized = token('d');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1"), ("assignment-2", "cohort-2")],
        );
        provision(
            &mut store,
            &reviewer,
            "reviewer-1",
            &["reviewer"],
            &[("assignment-1", "cohort-1")],
        );
        provision(
            &mut store,
            &other_scope_submitter,
            "submitter-2",
            &["run_submitter"],
            &[("assignment-3", "cohort-3")],
        );
        let scopes = vec![
            scope("assignment-1", "cohort-1"),
            scope("assignment-2", "cohort-2"),
        ];
        accept_run(
            &mut store,
            accept_request(
                "run-1",
                b"payload",
                b"manifest",
                &scopes,
                &submitter,
                "req-accept",
                100,
            ),
        )
        .unwrap();

        let read = read_run(&mut store, &submitter, "run-1", "req-read-submitter", 200).unwrap();
        assert_eq!(read.run_id, "run-1");
        assert_eq!(read.state, QueueState::Accepted);
        assert_eq!(read.manifest.as_slice(), b"manifest".as_slice());
        assert_eq!(read.scopes, scopes);
        assert!(audit_for_request(&store, "req-read-submitter").is_empty());

        let reviewer_denied = read_run(
            &mut store,
            &reviewer,
            "run-1",
            "req-read-reviewer-denied",
            201,
        );
        assert_eq!(reviewer_denied, Err(Error::Denied(Rejection::NotFound)));
        let audit = audit_for_request(&store, "req-read-reviewer-denied");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "auth_scope_denied");
        assert_eq!(audit[0].principal_id.as_deref(), Some("reviewer-1"));
        assert_eq!(audit[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(audit[0].at, 201);

        let scope_denied = read_run(
            &mut store,
            &other_scope_submitter,
            "run-1",
            "req-read-scope-denied",
            202,
        );
        assert_eq!(scope_denied, Err(Error::Denied(Rejection::NotFound)));
        let audit = audit_for_request(&store, "req-read-scope-denied");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "auth_scope_denied");
        assert_eq!(audit[0].principal_id.as_deref(), Some("submitter-2"));
        assert_eq!(audit[0].run_id.as_deref(), Some("run-1"));
        assert_eq!(audit[0].at, 202);

        let absent = read_run(
            &mut store,
            &submitter,
            "run-missing",
            "req-read-absent",
            203,
        );
        assert_eq!(absent, Err(Error::Denied(Rejection::NotFound)));
        assert!(audit_for_request(&store, "req-read-absent").is_empty());

        let missing_token = read_run(&mut store, "", "run-1", "req-read-missing", 204);
        assert_eq!(
            missing_token,
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let audit = audit_for_request(&store, "req-read-missing");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "auth_missing");
        assert_eq!(audit[0].principal_id, None);
        assert_eq!(audit[0].run_id, None);
        assert_eq!(audit[0].at, 204);

        let invalid_token = read_run(&mut store, &unrecognized, "run-1", "req-read-invalid", 205);
        assert_eq!(
            invalid_token,
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let audit = audit_for_request(&store, "req-read-invalid");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event, "auth_invalid");
        assert_eq!(audit[0].principal_id, None);
        assert_eq!(audit[0].run_id, None);
        assert_eq!(audit[0].at, 205);

        let stored = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(stored.state, QueueState::Accepted);
    }

    #[test]
    fn acceptance_audit_failure_rolls_back_everything() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];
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

        let result = accept_run(
            &mut store,
            accept_request(
                "run-rollback",
                b"payload",
                b"manifest",
                &scopes,
                &submitter,
                "req-rollback",
                10,
            ),
        );
        assert_eq!(result, Err(Error::Storage));
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 0);
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_run_scopes"), 0);
        assert_eq!(audit_rows(&store).len(), audits_before);
        assert_eq!(
            read_as(&mut store, &submitter, "run-rollback"),
            Err(Error::Denied(Rejection::NotFound))
        );
    }

    #[test]
    fn scope_insert_failure_rolls_back_run_and_audit() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];
        let audits_before = audit_rows(&store).len();

        store
            .conn
            .execute_batch(
                "CREATE TRIGGER queue_test_fail_scope
                 BEFORE INSERT ON queue_run_scopes
                 BEGIN
                     SELECT RAISE(ABORT, 'scope insertion failed');
                 END;",
            )
            .unwrap();

        let result = accept_run(
            &mut store,
            accept_request(
                "run-rollback",
                b"payload",
                b"manifest",
                &scopes,
                &submitter,
                "req-rollback",
                10,
            ),
        );
        assert_eq!(result, Err(Error::Storage));
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 0);
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_run_scopes"), 0);
        assert_eq!(audit_rows(&store).len(), audits_before);
        assert!(audit_for_request(&store, "req-rollback").is_empty());
    }

    #[test]
    fn denial_audit_failure_returns_storage_instead_of_denial() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let reviewer = token('b');
        provision(
            &mut store,
            &reviewer,
            "reviewer-1",
            &["reviewer"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];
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

        let result = accept_run(
            &mut store,
            accept_request(
                "run-denied",
                b"payload",
                b"manifest",
                &scopes,
                &reviewer,
                "req-denied",
                10,
            ),
        );
        assert_eq!(result, Err(Error::Storage));
        assert_eq!(count(&store, "SELECT COUNT(*) FROM queue_runs"), 0);
        assert_eq!(audit_rows(&store).len(), audits_before);
        assert!(audit_for_request(&store, "req-denied").is_empty());
    }

    #[test]
    fn recovery_audit_failure_rolls_back_failed_transition() {
        let mut store = Store::create(std::path::Path::new(":memory:")).unwrap();
        let submitter = token('a');
        provision(
            &mut store,
            &submitter,
            "submitter-1",
            &["run_submitter"],
            &[("assignment-1", "cohort-1")],
        );
        let scopes = vec![scope("assignment-1", "cohort-1")];
        accept_run(
            &mut store,
            accept_request(
                "run-1",
                b"payload",
                b"manifest",
                &scopes,
                &submitter,
                "req-1",
                100,
            ),
        )
        .unwrap();
        let claimed = claim_next(&mut store, 200).unwrap().unwrap();
        assert_eq!(claimed.run_id, "run-1");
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

        let result = recover_on_startup(&mut store, 300);
        assert_eq!(result, Err(Error::Storage));
        let snapshot = read_as(&mut store, &submitter, "run-1").unwrap();
        assert_eq!(snapshot.state, QueueState::Running);
        assert_eq!(snapshot.started_at, Some(200));
        assert_eq!(snapshot.finished_at, None);
        assert_eq!(snapshot.failure, None);
        assert_eq!(audit_rows(&store).len(), audits_before);
    }

    #[test]
    fn restart_reopen_interrupts_running_and_resumes_accepted_in_order() {
        let temp = TempDb::new("restart");
        let submitter = token('a');
        let scopes = vec![scope("assignment-1", "cohort-1")];
        let payload_z = vec![0x00, b'z', 0xff];
        let payload_a = vec![0x01, b'a', 0xfe];
        let payload_m = vec![0x02, b'm', 0xfd];
        let manifest_z = br#"{"run":"z"}"#.to_vec();
        let manifest_a = br#"{"run":"a"}"#.to_vec();
        let manifest_m = br#"{"run":"m"}"#.to_vec();

        {
            let mut store = Store::create(&temp.path).unwrap();
            provision(
                &mut store,
                &submitter,
                "submitter-1",
                &["run_submitter"],
                &[("assignment-1", "cohort-1")],
            );
            accept_run(
                &mut store,
                accept_request(
                    "run-z",
                    &payload_z,
                    &manifest_z,
                    &scopes,
                    &submitter,
                    "req-z",
                    100,
                ),
            )
            .unwrap();
            accept_run(
                &mut store,
                accept_request(
                    "run-a",
                    &payload_a,
                    &manifest_a,
                    &scopes,
                    &submitter,
                    "req-a",
                    101,
                ),
            )
            .unwrap();
            accept_run(
                &mut store,
                accept_request(
                    "run-m",
                    &payload_m,
                    &manifest_m,
                    &scopes,
                    &submitter,
                    "req-m",
                    102,
                ),
            )
            .unwrap();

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

            let failed = read_as(&mut store, &submitter, "run-z").unwrap();
            assert_eq!(failed.state, QueueState::Failed);
            assert_eq!(failed.accepted_at, 100);
            assert_eq!(failed.started_at, Some(1_000));
            assert_eq!(failed.finished_at, Some(2_000));
            assert_eq!(stored_payload(&store, "run-z"), payload_z);
            assert_eq!(failed.manifest, manifest_z);
            assert_eq!(failed.scopes, scopes);
            let failure = failed.failure.unwrap();
            assert_eq!(failure.code, "internal_error");
            assert_eq!(failure.stage, "execution");
            assert_eq!(failure.cause, "worker_interrupted");
            assert_eq!(failure.invariant, None);
            assert!(!failure.retryable);
            assert_eq!(failure.request_id, first_failure_request);
            assert_eq!(failure.at, 2_000);
            assert_ne!(failure.request_id, "req-z");

            let audit = audit_for_request(&store, &first_failure_request);
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].event, "run_interrupted");
            assert_eq!(audit[0].principal_id, None);
            assert_eq!(audit[0].run_id.as_deref(), Some("run-z"));
            assert_eq!(audit[0].at, 2_000);
            assert_eq!(audit[0].error_code.as_deref(), Some(failure.code.as_str()));
            assert_eq!(audit[0].stage.as_deref(), Some(failure.stage.as_str()));
            assert_eq!(audit[0].cause.as_deref(), Some(failure.cause.as_str()));

            assert_eq!(
                read_as(&mut store, &submitter, "run-a").unwrap().state,
                QueueState::Accepted
            );
            assert_eq!(
                read_as(&mut store, &submitter, "run-m").unwrap().state,
                QueueState::Accepted
            );

            let next = claim_next(&mut store, 3_000).unwrap().unwrap();
            assert_eq!(next.run_id, "run-a");
            assert_eq!(next.payload, payload_a);
            assert_eq!(next.manifest, manifest_a);
            assert_eq!(next.scopes, scopes);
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

            let failed = read_as(&mut store, &submitter, "run-a").unwrap();
            assert_eq!(failed.state, QueueState::Failed);
            let failure = failed.failure.unwrap();
            assert_eq!(failure.request_id, report.interrupted[0].failure_request_id);
            assert_eq!(failure.at, 4_000);
            let audit = audit_for_request(&store, &failure.request_id);
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].event, "run_interrupted");
            assert_eq!(audit[0].principal_id, None);
            assert_eq!(audit[0].run_id.as_deref(), Some("run-a"));
            assert_eq!(audit[0].at, 4_000);
            assert_eq!(audit[0].error_code.as_deref(), Some(failure.code.as_str()));
            assert_eq!(audit[0].stage.as_deref(), Some(failure.stage.as_str()));
            assert_eq!(audit[0].cause.as_deref(), Some(failure.cause.as_str()));

            assert_eq!(
                read_as(&mut store, &submitter, "run-m").unwrap().state,
                QueueState::Accepted
            );

            let second_recovery = recover_on_startup(&mut store, 5_000).unwrap();
            assert!(second_recovery.interrupted.is_empty());

            let next = claim_next(&mut store, 6_000).unwrap().unwrap();
            assert_eq!(next.run_id, "run-m");
            assert_eq!(next.payload, payload_m);
            assert_eq!(next.manifest, manifest_m);
            assert_eq!(next.scopes, scopes);
        }
    }
}
