//! Transactional result ingestion, pair queries, and on-read evidence projection.
//!
//! Results are ingested only from a validated native Core handoff while the run
//! is `running`, and the result snapshot, pair metadata, evidence references,
//! and lifecycle transition commit atomically. Invalid handoffs leave no partial
//! result rows and record a redacted failed run instead.
//!
//! Evidence storage keeps metadata only. Excerpt bytes are projected on read
//! from the immutable snapshot rows after exact byte-range, length, hash, and
//! authorization checks.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use homework_core::pipeline::PipelineHandoff;
use homework_core::{PreparedRun, SnapshotFile};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::dto::{
    CandidateRecallStatus, CoverageLedger, DiagnosticCause, DiagnosticInvariant, ErrorDiagnostic,
    EvidenceMatch, EvidenceSide, EvidenceSpan, Id, Mode, PairDetail, PairOrderingBy,
    PairOrderingTieBreaker, PairPage, PairPageOrdering, PairRecord, PairReview, PairStatus,
    ReviewStatus, RunCreateRequest, VerifiedEvidenceMatch, VerifiedEvidenceSpan, View,
};
use crate::foundation::{self, Error, Store};
use crate::mapping;
use crate::policy::Rejection;
use crate::queue::{self, QueueState};
use crate::runs::{corrupt_failure, finish, storage_failure, transaction_failure, ServiceFailure};

fn owned(value: Option<&str>) -> Option<String> {
    value.map(str::to_owned)
}

fn diagnostic(
    cause: DiagnosticCause,
    invariant: Option<DiagnosticInvariant>,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ErrorDiagnostic {
    ErrorDiagnostic::new(cause, invariant, owned(run_id), owned(pair_id))
}

fn storage_diagnostic(
    error: &rusqlite::Error,
    run_id: &str,
    pair_id: Option<&str>,
) -> ErrorDiagnostic {
    let cause = match foundation::classify_storage_error(error) {
        DiagnosticCause::StorageCorrupt => DiagnosticCause::StorageCorrupt,
        _ => DiagnosticCause::StorageUnavailable,
    };
    diagnostic(cause, None, Some(run_id), pair_id)
}

fn transaction_diagnostic(
    error: &rusqlite::Error,
    run_id: &str,
    pair_id: Option<&str>,
) -> ErrorDiagnostic {
    let cause = match foundation::classify_storage_error(error) {
        DiagnosticCause::StorageCorrupt => DiagnosticCause::StorageCorrupt,
        _ => DiagnosticCause::TransactionFailed,
    };
    diagnostic(cause, None, Some(run_id), pair_id)
}

fn corrupt_diagnostic(run_id: &str, pair_id: Option<&str>) -> ErrorDiagnostic {
    diagnostic(DiagnosticCause::StorageCorrupt, None, Some(run_id), pair_id)
}

fn transaction_failed_diagnostic(run_id: &str, pair_id: Option<&str>) -> ErrorDiagnostic {
    diagnostic(DiagnosticCause::TransactionFailed, None, Some(run_id), pair_id)
}

fn serialization_diagnostic(run_id: &str, pair_id: Option<&str>) -> ErrorDiagnostic {
    diagnostic(DiagnosticCause::SerializationFailed, None, Some(run_id), pair_id)
}

fn unexpected_diagnostic(run_id: &str, pair_id: Option<&str>) -> ErrorDiagnostic {
    diagnostic(DiagnosticCause::UnexpectedFailure, None, Some(run_id), pair_id)
}

fn evidence_verification_failure(run_id: &str, pair_id: &str) -> ServiceFailure {
    ServiceFailure::detection(
        DiagnosticCause::EvidenceVerificationFailed,
        None,
        Some(run_id),
        Some(pair_id),
    )
}

/// Requested pair-list filters, view, and page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPairsQuery {
    pub view: View,
    pub status: Option<PairStatus>,
    pub submission_id: Option<String>,
    pub page: u64,
    pub limit: u64,
}

impl Default for ListPairsQuery {
    fn default() -> Self {
        Self {
            view: View::All,
            status: None,
            submission_id: None,
            page: 1,
            limit: 50,
        }
    }
}

/// Create the result tables and review schema.
pub fn init(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS run_results (
            run_id TEXT PRIMARY KEY NOT NULL,
            input_snapshot_sha256 TEXT NOT NULL,
            coverage TEXT NOT NULL,
            versions TEXT NOT NULL,
            exclusions TEXT NOT NULL,
            committed_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS run_snapshot_files (
            run_id TEXT NOT NULL,
            submission_id TEXT NOT NULL,
            file_id TEXT NOT NULL,
            content_sha256 TEXT NOT NULL,
            content BLOB NOT NULL,
            PRIMARY KEY (run_id, submission_id, file_id)
        );

        CREATE TABLE IF NOT EXISTS run_pairs (
            run_id TEXT NOT NULL,
            pair_id TEXT NOT NULL,
            native_rank INTEGER,
            status TEXT NOT NULL CHECK (status IN ('evaluated', 'partial', 'not_evaluated')),
            fully_explained INTEGER NOT NULL CHECK (fully_explained IN (0, 1)),
            left_submission_id TEXT NOT NULL,
            right_submission_id TEXT NOT NULL,
            evidence_count INTEGER NOT NULL CHECK (evidence_count >= 0),
            pair_record TEXT NOT NULL,
            evidence TEXT NOT NULL,
            PRIMARY KEY (run_id, pair_id)
        );

        CREATE INDEX IF NOT EXISTS run_pairs_id_order
            ON run_pairs (run_id, pair_id);

        CREATE INDEX IF NOT EXISTS run_pairs_review_order
            ON run_pairs (run_id, native_rank, pair_id);
        "#,
    )?;
    crate::reviews::init(tx)?;
    Ok(())
}

/// Validate a native Core handoff and commit all results and the completed
/// lifecycle transition atomically.
///
/// The run must already be `running`. Any invalid handoff, accepted-context
/// drift, or stored input identity mismatch writes no result rows, transitions
/// the run to `failed` with the redacted `core_output_invalid` failure and
/// its exact invariant/known pair correlation, commits that failure, and
/// returns the stored failure as a synchronous detection error. A malformed
/// persisted payload or accepted context transitions terminally to `failed`
/// with the redacted `internal_error` persistence failure and audit, commits
/// it, and returns that stored failure as a detection error so the queue
/// cannot stall. Transient storage failures roll back and leave the run
/// `running`.
pub fn commit_results(
    store: &mut Store,
    run_id: &str,
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
    at: i64,
) -> Result<(), Error> {
    match commit_results_inner(store, run_id, prepared, handoff, at) {
        Ok(()) => Ok(()),
        Err(CommitOutcome::Terminal(error)) => Err(error),
        Err(CommitOutcome::Detection(diagnostic)) => {
            let request_id = store.new_failure_request_id().unwrap_or_else(|_| run_id.to_owned());
            Err(store.detection_failure(&request_id, None, diagnostic))
        }
    }
}

fn commit_results_inner(
    store: &mut Store,
    run_id: &str,
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
    at: i64,
) -> Result<(), CommitOutcome> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| {
            CommitOutcome::Detection(storage_diagnostic(&error, run_id, None))
        })?;

    let context = match queue::commit_context(&tx, run_id) {
        Ok(Some(context)) if context.state == QueueState::Running => context,
        Ok(Some(_)) => {
            return Err(CommitOutcome::Detection(unexpected_diagnostic(run_id, None)))
        }
        Ok(None) => return Err(CommitOutcome::Detection(corrupt_diagnostic(run_id, None))),
        Err(error @ Error::Detection(_)) => return Err(CommitOutcome::Terminal(error)),
        Err(_) => return Err(CommitOutcome::Detection(corrupt_diagnostic(run_id, None))),
    };

    let data = match build_commit_data(&tx, run_id, prepared, handoff, &context) {
        Ok(data) => data,
        Err(CommitFailure::CoreOutput { invariant, pair_id }) => {
            let failure = match queue::fail_core_output(
                &tx,
                run_id,
                at,
                Some(invariant.as_str()),
                pair_id.as_deref(),
            ) {
                Ok(failure) => failure,
                Err(error @ Error::Detection(_)) => {
                    return Err(CommitOutcome::Terminal(error));
                }
                Err(_) => {
                    return Err(CommitOutcome::Detection(corrupt_diagnostic(
                        run_id,
                        pair_id.as_deref(),
                    )))
                }
            };
            if tx.commit().is_err() {
                return Err(CommitOutcome::Terminal(queue::terminal_commit_failure(
                    run_id, &failure,
                )));
            }
            return Err(CommitOutcome::Terminal(Error::Detection(
                queue::failure_response(run_id, &failure).error,
            )));
        }
        Err(CommitFailure::MalformedPersisted) => {
            let failure = match queue::fail_internal(
                &tx,
                run_id,
                at,
                "persistence",
                "storage_corrupt",
                None,
            ) {
                Ok(failure) => failure,
                Err(error @ Error::Detection(_)) => {
                    return Err(CommitOutcome::Terminal(error));
                }
                Err(_) => {
                    return Err(CommitOutcome::Detection(corrupt_diagnostic(run_id, None)))
                }
            };
            if tx.commit().is_err() {
                return Err(CommitOutcome::Terminal(queue::terminal_commit_failure(
                    run_id, &failure,
                )));
            }
            return Err(CommitOutcome::Terminal(Error::Detection(
                queue::failure_response(run_id, &failure).error,
            )));
        }
        Err(CommitFailure::Detection(diagnostic)) => {
            return Err(CommitOutcome::Detection(diagnostic))
        }
    };

    persist_commit_data(&tx, run_id, &context.input_snapshot_sha256, prepared, &data, at)
        .map_err(|diagnostic| CommitOutcome::Detection(diagnostic))?;
    queue::complete(&tx, run_id, at).map_err(|error| match error {
        Error::Detection(detail) => CommitOutcome::Terminal(Error::Detection(detail)),
        _ => CommitOutcome::Detection(transaction_failed_diagnostic(run_id, None)),
    })?;
    tx.commit()
        .map_err(|error| CommitOutcome::Detection(transaction_diagnostic(&error, run_id, None)))?;
    Ok(())
}

enum CommitOutcome {
    Terminal(Error),
    Detection(ErrorDiagnostic),
}

/// Read the committed coverage ledger for an owned run.
pub fn get_run_coverage(
    store: &mut Store,
    token: &str,
    run_id: &str,
    request_id: &str,
    at: i64,
) -> Result<CoverageLedger, Error> {
    let outcome = get_run_coverage_inner(store, token, run_id, request_id, at);
    finish(store, request_id, outcome)
}

fn get_run_coverage_inner(
    store: &mut Store,
    token: &str,
    run_id: &str,
    request_id: &str,
    at: i64,
) -> Result<CoverageLedger, ServiceFailure> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| storage_failure(error, None, None))?;

    let actor = match queue::authenticate_audited(&tx, token, request_id, at) {
        Ok(actor) => actor,
        Err(error) => match error {
            Error::Denied(rejection) => {
                tx.commit()
                    .map_err(|error| transaction_failure(error, None, None))?;
                return Err(ServiceFailure::Denied(rejection));
            }
            other => return Err(crate::runs::error_failure(other, None, None)),
        },
    };
    let actor_id = actor.user_id.as_str();
    let outcome = (|tx: Transaction<'_>| -> Result<CoverageLedger, ServiceFailure> {
        crate::runs::ensure_detection_id(run_id)
            .map_err(|error| crate::runs::error_failure(error, None, None))?;
        match queue::authorize_run_audited(&tx, &actor, run_id, true, request_id, at) {
            Ok(()) => {}
            Err(error) => {
                return match error {
                    Error::Denied(rejection) => {
                        tx.commit()
                            .map_err(|error| transaction_failure(error, None, None))?;
                        Err(ServiceFailure::Denied(rejection))
                    }
                    other => Err(crate::runs::error_failure(other, None, None)),
                };
            }
        }

        let coverage = load_coverage(&tx, run_id)?;
        tx.commit()
            .map_err(|error| transaction_failure(error, Some(run_id), None))?;
        Ok(coverage)
    })(tx);
    outcome.map_err(|failure| failure.with_actor(Some(actor_id)))
}

/// Read one page of pair records for an owned, completed run.
pub fn list_run_pairs(
    store: &mut Store,
    token: &str,
    run_id: &str,
    query: &ListPairsQuery,
    request_id: &str,
    at: i64,
) -> Result<PairPage, Error> {
    let outcome = list_run_pairs_inner(store, token, run_id, query, request_id, at);
    finish(store, request_id, outcome)
}

fn list_run_pairs_inner(
    store: &mut Store,
    token: &str,
    run_id: &str,
    query: &ListPairsQuery,
    request_id: &str,
    at: i64,
) -> Result<PairPage, ServiceFailure> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| storage_failure(error, None, None))?;

    let actor = match queue::authenticate_audited(&tx, token, request_id, at) {
        Ok(actor) => actor,
        Err(error) => match error {
            Error::Denied(rejection) => {
                tx.commit()
                    .map_err(|error| transaction_failure(error, None, None))?;
                return Err(ServiceFailure::Denied(rejection));
            }
            other => return Err(crate::runs::error_failure(other, None, None)),
        },
    };

    let actor_id = actor.user_id.as_str();
    let outcome = (|tx: Transaction<'_>| -> Result<PairPage, ServiceFailure> {
        if query.page == 0 || query.limit == 0 || query.limit > 200 {
            return Err(ServiceFailure::Denied(Rejection::MalformedRequest));
        }
        crate::runs::ensure_detection_id(run_id)
            .map_err(|error| crate::runs::error_failure(error, None, None))?;
        if let Some(submission_id) = query.submission_id.as_deref() {
            crate::runs::ensure_detection_id(submission_id)
                .map_err(|error| crate::runs::error_failure(error, None, None))?;
        }

        match queue::authorize_run_audited(&tx, &actor, run_id, true, request_id, at) {
            Ok(()) => {}
            Err(error) => {
                return match error {
                    Error::Denied(rejection) => {
                        tx.commit()
                            .map_err(|error| transaction_failure(error, None, None))?;
                        Err(ServiceFailure::Denied(rejection))
                    }
                    other => Err(crate::runs::error_failure(other, None, None)),
                };
            }
        }

    let coverage = load_coverage(&tx, run_id)?;
    let review_queue = query.view == View::ReviewQueue;
    let status_text = query.status.map(pair_status_code);

    let count_sql = if review_queue {
        "SELECT COUNT(*) FROM run_pairs \
         WHERE run_id = ?1 \
           AND status IN ('evaluated', 'partial') \
           AND fully_explained = 0 \
           AND (?2 IS NULL OR status = ?2) \
           AND (?3 IS NULL OR left_submission_id = ?3 OR right_submission_id = ?3)"
    } else {
        "SELECT COUNT(*) FROM run_pairs \
         WHERE run_id = ?1 \
           AND (?2 IS NULL OR status = ?2) \
           AND (?3 IS NULL OR left_submission_id = ?3 OR right_submission_id = ?3)"
    };

    let total: i64 = tx
        .query_row(
            count_sql,
            params![run_id, status_text, query.submission_id.as_deref()],
            |row| row.get(0),
        )
        .map_err(|error| storage_failure(error, Some(run_id), None))?;
    if total < 0 {
        return Err(corrupt_failure(Some(run_id), None));
    }
    let total = total as u64;

    let offset = (query.page - 1).checked_mul(query.limit);
    let mut items = Vec::new();
    if let Some(offset) = offset {
        if offset < total {
            let page_sql = if review_queue {
                "SELECT pair_id, pair_record FROM run_pairs \
                 WHERE run_id = ?1 \
                   AND status IN ('evaluated', 'partial') \
                   AND fully_explained = 0 \
                   AND (?2 IS NULL OR status = ?2) \
                   AND (?3 IS NULL OR left_submission_id = ?3 OR right_submission_id = ?3) \
                 ORDER BY native_rank IS NULL ASC, native_rank ASC, pair_id ASC \
                 LIMIT ?4 OFFSET ?5"
            } else {
                "SELECT pair_id, pair_record FROM run_pairs \
                 WHERE run_id = ?1 \
                   AND (?2 IS NULL OR status = ?2) \
                   AND (?3 IS NULL OR left_submission_id = ?3 OR right_submission_id = ?3) \
                 ORDER BY pair_id ASC \
                 LIMIT ?4 OFFSET ?5"
            };

            let offset_i64 = match i64::try_from(offset) {
                Ok(value) => value,
                Err(_) => return Err(unexpected_for_query(Some(run_id))),
            };
            let limit_i64 = match i64::try_from(query.limit) {
                Ok(value) => value,
                Err(_) => return Err(unexpected_for_query(Some(run_id))),
            };
            let mut statement = tx
                .prepare(page_sql)
                .map_err(|error| storage_failure(error, Some(run_id), None))?;
            let rows = statement
                .query_map(
                    params![
                        run_id,
                        status_text,
                        query.submission_id.as_deref(),
                        limit_i64,
                        offset_i64
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(|error| storage_failure(error, Some(run_id), None))?;
            for row in rows {
                let (pair_id, record_json) = row
                    .map_err(|error| storage_failure(error, Some(run_id), None))?;
                let mut record: PairRecord = serde_json::from_str(&record_json)
                    .map_err(|_| corrupt_failure(Some(run_id), Some(pair_id.as_str())))?;
                if record.pair_id.0.as_str() != pair_id.as_str() {
                    return Err(corrupt_failure(Some(run_id), Some(pair_id.as_str())));
                }
                let reviewed = crate::reviews::reviewed(&tx, run_id, &pair_id)?;
                record.review_status = if reviewed {
                    ReviewStatus::Reviewed
                } else {
                    ReviewStatus::Unreviewed
                };
                items.push(record);
            }
        }
    }

    let (by, tie_breaker) = if review_queue {
        (PairOrderingBy::ReviewPriority, PairOrderingTieBreaker::PairId)
    } else {
        (PairOrderingBy::PairId, PairOrderingTieBreaker::PairId)
    };

    let page = PairPage {
        items,
        page: query.page,
        limit: query.limit,
        total,
        view: query.view,
        ordering: PairPageOrdering { by, tie_breaker },
        coverage_caveats: coverage_caveats(&coverage),
    };
    tx.commit()
        .map_err(|error| transaction_failure(error, Some(run_id), None))?;
    Ok(page)
    })(tx);
    outcome.map_err(|failure| failure.with_actor(Some(actor_id)))
}

fn unexpected_for_query(run_id: Option<&str>) -> ServiceFailure {
    ServiceFailure::detection(DiagnosticCause::UnexpectedFailure, None, run_id, None)
}

/// Read a pair detail with verified, authorized evidence and review history.
pub fn get_run_pair(
    store: &mut Store,
    token: &str,
    run_id: &str,
    pair_id: &str,
    request_id: &str,
    at: i64,
) -> Result<PairDetail, Error> {
    let outcome = get_run_pair_inner(store, token, run_id, pair_id, request_id, at);
    finish(store, request_id, outcome)
}

fn get_run_pair_inner(
    store: &mut Store,
    token: &str,
    run_id: &str,
    pair_id: &str,
    request_id: &str,
    at: i64,
) -> Result<PairDetail, ServiceFailure> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| storage_failure(error, None, None))?;

    let actor = match queue::authenticate_audited(&tx, token, request_id, at) {
        Ok(actor) => actor,
        Err(error) => match error {
            Error::Denied(rejection) => {
                tx.commit()
                    .map_err(|error| transaction_failure(error, None, None))?;
                return Err(ServiceFailure::Denied(rejection));
            }
            other => return Err(crate::runs::error_failure(other, None, None)),
        },
    };
    let actor_id = actor.user_id.as_str();
    let outcome = (|tx: Transaction<'_>| -> Result<PairDetail, ServiceFailure> {
        crate::runs::ensure_detection_id(run_id)
            .map_err(|error| crate::runs::error_failure(error, None, None))?;
        crate::runs::ensure_detection_id(pair_id)
            .map_err(|error| crate::runs::error_failure(error, None, None))?;
        match queue::authorize_run_audited(&tx, &actor, run_id, true, request_id, at) {
            Ok(()) => {}
            Err(error) => {
                return match error {
                    Error::Denied(rejection) => {
                        tx.commit()
                            .map_err(|error| transaction_failure(error, None, None))?;
                        Err(ServiceFailure::Denied(rejection))
                    }
                    other => Err(crate::runs::error_failure(other, None, None)),
                };
            }
        }

        let mut detail = load_pair(&tx, run_id, pair_id)?;

        detail.reviews = crate::reviews::history(&tx, run_id, pair_id)?;
        detail.review_status = if crate::reviews::reviewed(&tx, run_id, pair_id)? {
            ReviewStatus::Reviewed
        } else {
            ReviewStatus::Unreviewed
        };

        foundation::audit_pair(
            &tx,
            "evidence_accessed",
            request_id,
            Some(actor.user_id.as_str()),
            Some(run_id),
            Some(pair_id),
            at,
        )
        .map_err(|_| transaction_failed_service_failure(run_id, Some(pair_id)))?;
        tx.commit()
            .map_err(|error| transaction_failure(error, Some(run_id), Some(pair_id)))?;
        Ok(detail)
    })(tx);
    outcome.map_err(|failure| failure.with_actor(Some(actor_id)))
}

fn transaction_failed_service_failure(run_id: &str, pair_id: Option<&str>) -> ServiceFailure {
    ServiceFailure::detection(
        DiagnosticCause::TransactionFailed,
        None,
        Some(run_id),
        pair_id,
    )
}

/// Load one stored pair as metadata without verifying or encoding excerpts.
///
/// Returns the stored pair record and metadata-only evidence list. Absent pairs
/// are concealed as `not_found`; corrupt stored metadata is a storage error.
fn load_pair_metadata(
    tx: &Transaction<'_>,
    run_id: &str,
    pair_id: &str,
) -> Result<(PairRecord, Vec<EvidenceMatch>), ServiceFailure> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT pair_record, evidence FROM run_pairs WHERE run_id = ?1 AND pair_id = ?2",
            params![run_id, pair_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| storage_failure(error, Some(run_id), None))?;
    let Some((record_json, evidence_json)) = row else {
        return Err(ServiceFailure::Denied(Rejection::NotFound));
    };

    let record: PairRecord = serde_json::from_str(&record_json)
        .map_err(|_| corrupt_failure(Some(run_id), Some(pair_id)))?;
    let evidence: Vec<EvidenceMatch> = serde_json::from_str(&evidence_json)
        .map_err(|_| corrupt_failure(Some(run_id), Some(pair_id)))?;
    if record.pair_id.0.as_str() != pair_id {
        return Err(corrupt_failure(Some(run_id), Some(pair_id)));
    }
    if record.evidence_count != evidence.len() as u64 {
        return Err(corrupt_failure(Some(run_id), Some(pair_id)));
    }
    Ok((record, evidence))
}

/// Read stored evidence identifiers for review validation without verifying or
/// encoding any excerpt bytes.
pub(crate) fn load_pair_evidence_ids(
    tx: &Transaction<'_>,
    run_id: &str,
    pair_id: &str,
) -> Result<Vec<Id>, ServiceFailure> {
    crate::runs::ensure_detection_id(run_id)
        .map_err(|error| crate::runs::error_failure(error, None, None))?;
    crate::runs::ensure_detection_id(pair_id)
        .map_err(|error| crate::runs::error_failure(error, None, None))?;
    let (_record, evidence) = load_pair_metadata(tx, run_id, pair_id)?;
    Ok(evidence
        .into_iter()
        .map(|item| item.evidence_id)
        .collect())
}

/// Load one stored pair and re-verify its evidence from immutable bytes.
///
/// Excerpt verification and encoding occur only here for authorized pair
/// detail projection. Returns an un-reviewed base detail with empty review
/// history; callers with review authority append history and derive status.
pub(crate) fn load_pair(
    tx: &Transaction<'_>,
    run_id: &str,
    pair_id: &str,
) -> Result<PairDetail, ServiceFailure> {
    crate::runs::ensure_detection_id(run_id)
        .map_err(|error| crate::runs::error_failure(error, None, None))?;
    crate::runs::ensure_detection_id(pair_id)
        .map_err(|error| crate::runs::error_failure(error, None, None))?;
    let (record, evidence) = load_pair_metadata(tx, run_id, pair_id)?;
    let verified = verify_stored_evidence(tx, run_id, pair_id, &record, &evidence)?;
    Ok(detail_from_record(
        record,
        verified,
        Vec::new(),
        ReviewStatus::Unreviewed,
    ))
}

enum CommitFailure {
    CoreOutput {
        invariant: DiagnosticInvariant,
        pair_id: Option<String>,
    },
    MalformedPersisted,
    Detection(ErrorDiagnostic),
}

fn core_failure(
    invariant: DiagnosticInvariant,
    pair_id: Option<&str>,
) -> CommitFailure {
    CommitFailure::CoreOutput {
        invariant,
        pair_id: owned(pair_id),
    }
}

fn mapping_failure(failure: mapping::MappingFailure) -> CommitFailure {
    CommitFailure::CoreOutput {
        invariant: failure.invariant,
        pair_id: failure.pair_id,
    }
}

struct PairRow {
    pair_id: String,
    native_rank: Option<i64>,
    status: &'static str,
    fully_explained: bool,
    left_submission_id: String,
    right_submission_id: String,
    evidence_count: i64,
    pair_record: String,
    evidence: String,
}

struct CommitData {
    coverage: String,
    versions: String,
    exclusions: String,
    pairs: Vec<PairRow>,
}

fn build_commit_data(
    tx: &Transaction<'_>,
    run_id: &str,
    prepared: &PreparedRun,
    handoff: &PipelineHandoff,
    context: &queue::CommitContext,
) -> Result<CommitData, CommitFailure> {
    let computed_snapshot = prepared.verify_input_snapshot_sha256().map_err(|_| {
        core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None)
    })?;
    if computed_snapshot.as_str() != context.input_snapshot_sha256
        || handoff.input_snapshot_sha256.as_str() != computed_snapshot.as_str()
    {
        return Err(core_failure(
            DiagnosticInvariant::PayloadInvariantInvalid,
            None,
        ));
    }

    let request = load_stored_request(tx, run_id)?;
    validate_stored_request(&request, prepared)?;
    let accepted: queue::AcceptedContext =
        serde_json::from_slice(&context.accepted_context).map_err(|_| CommitFailure::MalformedPersisted)?;
    mapping::verify_accepted_context(prepared, handoff, &request, &accepted)
        .map_err(|failure| mapping_failure(failure))?;

    let (coverage, projected) = mapping::project(prepared, handoff).map_err(mapping_failure)?;
    let versions = mapping::versions(prepared, handoff).map_err(mapping_failure)?;
    let _ = mapping::handoff_exclusions(prepared, handoff).map_err(mapping_failure)?;
    let exclusions = mapping::exclusions(&request, prepared).map_err(mapping_failure)?;

    let mut seen_pairs = BTreeSet::new();
    let mut pairs = Vec::with_capacity(projected.len());
    for pair in &projected {
        let pair_id = pair.record.pair_id.0.as_str();
        if !seen_pairs.insert(pair.record.pair_id.0.clone()) {
            return Err(core_failure(
                DiagnosticInvariant::DuplicatePair,
                Some(pair_id),
            ));
        }
        if pair.record.evidence_count != pair.evidence.len() as u64 {
            return Err(core_failure(
                DiagnosticInvariant::EvidenceMatchInvalid,
                Some(pair_id),
            ));
        }
        let native_rank = match pair.rank {
            Some(rank) => Some(i64::try_from(rank).map_err(|_| {
                core_failure(DiagnosticInvariant::OrderingInvalid, Some(pair_id))
            })?),
            None => None,
        };
        let pair_record = serde_json::to_string(&pair.record).map_err(|_| {
            CommitFailure::Detection(serialization_diagnostic(run_id, Some(pair_id)))
        })?;
        let evidence = serde_json::to_string(&pair.evidence).map_err(|_| {
            CommitFailure::Detection(serialization_diagnostic(run_id, Some(pair_id)))
        })?;
        let evidence_count = i64::try_from(pair.record.evidence_count).map_err(|_| {
            core_failure(DiagnosticInvariant::EvidenceMatchInvalid, Some(pair_id))
        })?;
        pairs.push(PairRow {
            pair_id: pair.record.pair_id.0.clone(),
            native_rank,
            status: pair_status_code(pair.record.status),
            fully_explained: pair.record.fully_explained,
            left_submission_id: pair.record.left_submission_id.0.clone(),
            right_submission_id: pair.record.right_submission_id.0.clone(),
            evidence_count,
            pair_record,
            evidence,
        });
    }

    let coverage = serde_json::to_string(&coverage)
        .map_err(|_| CommitFailure::Detection(serialization_diagnostic(run_id, None)))?;
    let versions = serde_json::to_string(&versions)
        .map_err(|_| CommitFailure::Detection(serialization_diagnostic(run_id, None)))?;
    let exclusions = serde_json::to_string(&exclusions)
        .map_err(|_| CommitFailure::Detection(serialization_diagnostic(run_id, None)))?;

    Ok(CommitData {
        coverage,
        versions,
        exclusions,
        pairs,
    })
}

fn load_stored_request(
    tx: &Transaction<'_>,
    run_id: &str,
) -> Result<RunCreateRequest, CommitFailure> {
    let payload: Option<rusqlite::types::Value> = tx
        .query_row(
            "SELECT payload FROM queue_runs WHERE run_id = ?1",
            params![run_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| {
            CommitFailure::Detection(storage_diagnostic(&error, run_id, None))
        })?;
    let payload = match payload {
        Some(rusqlite::types::Value::Blob(bytes)) => bytes,
        Some(rusqlite::types::Value::Text(text)) => text.into_bytes(),
        _ => return Err(CommitFailure::MalformedPersisted),
    };
    let request: RunCreateRequest =
        serde_json::from_slice(&payload).map_err(|_| CommitFailure::MalformedPersisted)?;
    if request.manifest.run_id.0.as_str() != run_id {
        return Err(CommitFailure::MalformedPersisted);
    }
    Ok(request)
}

fn validate_stored_request(
    request: &RunCreateRequest,
    prepared: &PreparedRun,
) -> Result<(), CommitFailure> {
    let mode_matches = matches!(
        (request.manifest.mode, *prepared.mode()),
        (Mode::Exhaustive, homework_core::ComparisonMode::Exhaustive)
            | (Mode::Candidate, homework_core::ComparisonMode::Candidate)
    );
    if !mode_matches
        || request.manifest.candidate_policy.is_some() != prepared.candidate_policy().is_some()
    {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }

    let mut submission_files: BTreeMap<String, BTreeMap<String, &SnapshotFile>> = BTreeMap::new();
    for submission in prepared.submissions() {
        let entry = submission_files
            .entry(submission.submission_id().to_owned())
            .or_default();
        for file in submission.files() {
            entry.insert(file.file_id().to_owned(), file);
        }
    }
    let mut source_files: BTreeMap<String, BTreeMap<String, &SnapshotFile>> = BTreeMap::new();
    let mut source_provenance: BTreeMap<String, &str> = BTreeMap::new();
    for source in prepared.sources() {
        source_provenance.insert(
            source.registry_id().to_owned(),
            source.provenance(),
        );
        let entry = source_files
            .entry(source.registry_id().to_owned())
            .or_default();
        for file in source.files() {
            entry.insert(file.file_id().to_owned(), file);
        }
    }

    let mut excluded_submission_files = BTreeSet::new();
    let mut excluded_submission_owners = BTreeSet::new();
    let mut excluded_source_files = BTreeSet::new();
    let mut excluded_source_owners = BTreeSet::new();
    for exclusion in prepared.exclusions() {
        match &exclusion.owner {
            homework_core::input::ExclusionOwner::Submission(owner) => {
                let owner_id: String = (&**owner).to_owned();
                match &exclusion.file_id {
                    Some(file_id) => {
                        excluded_submission_files.insert((owner_id, file_id.clone()));
                    }
                    None => {
                        excluded_submission_owners.insert(owner_id);
                    }
                }
            }
            homework_core::input::ExclusionOwner::SharedSource(owner) => {
                let owner_id: String = (&**owner).to_owned();
                match &exclusion.file_id {
                    Some(file_id) => {
                        excluded_source_files.insert((owner_id, file_id.clone()));
                    }
                    None => {
                        excluded_source_owners.insert(owner_id);
                    }
                }
            }
        }
    }

    if request.submissions.len() != prepared.submissions().len() {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    let mut seen_submission = BTreeSet::new();
    for submission in &request.submissions {
        let Some(files) = submission_files.get(&submission.submission_id.0) else {
            return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
        };
        for file in &submission.files {
            if let Some(snapshot) = files.get(&file.file_id.0) {
                verify_submitted_file(file, snapshot)?;
                if !seen_submission
                    .insert((submission.submission_id.0.clone(), file.file_id.0.clone()))
                {
                    return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
                }
                continue;
            }
            if !is_excluded(
                &submission.submission_id.0,
                &file.file_id.0,
                &excluded_submission_files,
                &excluded_submission_owners,
            ) {
                return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
            }
        }
    }
    if seen_submission.len() != count_snapshot_files(&submission_files) {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }

    let shared_sources = request.manifest.shared_sources.as_deref().unwrap_or(&[]);
    if shared_sources.len() != prepared.sources().len() {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    let mut seen_sources = BTreeSet::new();
    for source in shared_sources {
        let Some(files) = source_files.get(&source.registry_id.0) else {
            return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
        };
        let Some(stored_provenance) = source_provenance.get(&source.registry_id.0) else {
            return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
        };
        if *stored_provenance != shared_source_provenance_code(source.provenance) {
            return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
        }
        for file in &source.files {
            if let Some(snapshot) = files.get(&file.file_id.0) {
                verify_submitted_file(file, snapshot)?;
                if !seen_sources.insert((source.registry_id.0.clone(), file.file_id.0.clone())) {
                    return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
                }
                continue;
            }
            if !is_excluded(
                &source.registry_id.0,
                &file.file_id.0,
                &excluded_source_files,
                &excluded_source_owners,
            ) {
                return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
            }
        }
    }
    if seen_sources.len() != count_snapshot_files(&source_files) {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    Ok(())
}

fn count_snapshot_files(files: &BTreeMap<String, BTreeMap<String, &SnapshotFile>>) -> usize {
    files.values().map(BTreeMap::len).sum()
}

fn shared_source_provenance_code(provenance: crate::dto::SharedSourceProvenance) -> &'static str {
    match provenance {
        crate::dto::SharedSourceProvenance::StarterFile => "starter_file",
        crate::dto::SharedSourceProvenance::Template => "template",
        crate::dto::SharedSourceProvenance::LicensedSnippet => "licensed_snippet",
        crate::dto::SharedSourceProvenance::CommonLibrary => "common_library",
        crate::dto::SharedSourceProvenance::ApprovedPriorExample => "approved_prior_example",
    }
}

fn is_excluded(
    owner_id: &str,
    file_id: &str,
    excluded_files: &BTreeSet<(String, String)>,
    excluded_owners: &BTreeSet<String>,
) -> bool {
    excluded_owners.contains(owner_id)
        || excluded_files.contains(&(owner_id.to_owned(), file_id.to_owned()))
}

fn verify_submitted_file(
    file: &crate::dto::SubmissionFile,
    snapshot: &SnapshotFile,
) -> Result<(), CommitFailure> {
    if file.content_sha256.0.as_str() != snapshot.content_sha256() {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    if media_type_code(file.media_type) != core_media_type_code(*snapshot.media_type()) {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    let decoded = STANDARD
        .decode(file.content_base64.as_bytes())
        .map_err(|_| core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None))?;
    if decoded.as_slice() != snapshot.text().as_bytes() {
        return Err(core_failure(DiagnosticInvariant::PayloadInvariantInvalid, None));
    }
    Ok(())
}

fn media_type_code(media_type: crate::dto::MediaType) -> &'static str {
    match media_type {
        crate::dto::MediaType::Text => "text",
        crate::dto::MediaType::Code => "code",
        crate::dto::MediaType::Mixed => "mixed",
    }
}

fn core_media_type_code(media_type: homework_core::MediaType) -> &'static str {
    match media_type {
        homework_core::MediaType::Text => "text",
        homework_core::MediaType::Code => "code",
        homework_core::MediaType::Mixed => "mixed",
    }
}

fn persist_commit_data(
    tx: &Transaction<'_>,
    run_id: &str,
    input_snapshot_sha256: &str,
    prepared: &PreparedRun,
    data: &CommitData,
    at: i64,
) -> Result<(), ErrorDiagnostic> {
    for submission in prepared.submissions() {
        for file in submission.files() {
            tx.execute(
                "INSERT INTO run_snapshot_files \
                 (run_id, submission_id, file_id, content_sha256, content) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    run_id,
                    submission.submission_id(),
                    file.file_id(),
                    file.content_sha256(),
                    file.text().as_bytes()
                ],
            )
            .map_err(|error| transaction_diagnostic(&error, run_id, None))?;
        }
    }
    tx.execute(
        "INSERT INTO run_results \
         (run_id, input_snapshot_sha256, coverage, versions, exclusions, committed_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            run_id,
            input_snapshot_sha256,
            data.coverage,
            data.versions,
            data.exclusions,
            at
        ],
    )
    .map_err(|error| transaction_diagnostic(&error, run_id, None))?;
    for pair in &data.pairs {
        tx.execute(
            "INSERT INTO run_pairs \
             (run_id, pair_id, native_rank, status, fully_explained, left_submission_id, \
              right_submission_id, evidence_count, pair_record, evidence) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                run_id,
                pair.pair_id,
                pair.native_rank,
                pair.status,
                pair.fully_explained,
                pair.left_submission_id,
                pair.right_submission_id,
                pair.evidence_count,
                pair.pair_record,
                pair.evidence
            ],
        )
        .map_err(|error| transaction_diagnostic(&error, run_id, Some(pair.pair_id.as_str())))?;
    }
    Ok(())
}

fn load_coverage(tx: &Transaction<'_>, run_id: &str) -> Result<CoverageLedger, ServiceFailure> {
    let coverage_json: Option<String> = tx
        .query_row(
            "SELECT coverage FROM run_results WHERE run_id = ?1",
            params![run_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| storage_failure(error, Some(run_id), None))?;
    let Some(coverage_json) = coverage_json else {
        return Err(corrupt_failure(Some(run_id), None));
    };
    serde_json::from_str(&coverage_json).map_err(|_| corrupt_failure(Some(run_id), None))
}

fn verify_stored_evidence(
    tx: &Transaction<'_>,
    run_id: &str,
    pair_id: &str,
    record: &PairRecord,
    evidence: &[EvidenceMatch],
) -> Result<Vec<VerifiedEvidenceMatch>, ServiceFailure> {
    let mut seen = BTreeSet::new();
    let mut verified = Vec::with_capacity(evidence.len());
    for item in evidence {
        if !seen.insert(item.evidence_id.0.clone()) {
            return Err(evidence_verification_failure(run_id, pair_id));
        }
        if item.left.side != EvidenceSide::Left || item.right.side != EvidenceSide::Right {
            return Err(evidence_verification_failure(run_id, pair_id));
        }
        let left = verify_span_for(
            tx,
            run_id,
            pair_id,
            &record.left_submission_id.0,
            &item.left,
        )?;
        let right = verify_span_for(
            tx,
            run_id,
            pair_id,
            &record.right_submission_id.0,
            &item.right,
        )?;
        verified.push(VerifiedEvidenceMatch {
            evidence_id: item.evidence_id.clone(),
            left,
            right,
            annotations: item.annotations.clone(),
        });
    }
    Ok(verified)
}

fn verify_span_for(
    tx: &Transaction<'_>,
    run_id: &str,
    pair_id: &str,
    submission_id: &str,
    span: &EvidenceSpan,
) -> Result<VerifiedEvidenceSpan, ServiceFailure> {
    let file_id = span.file_id.0.as_str();
    let stored: Option<(Vec<u8>, String)> = tx
        .query_row(
            "SELECT content, content_sha256 FROM run_snapshot_files \
             WHERE run_id = ?1 AND submission_id = ?2 AND file_id = ?3",
            params![run_id, submission_id, file_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| storage_failure(error, Some(run_id), Some(pair_id)))?;
    let Some((content, stored_sha256)) = stored else {
        return Err(evidence_verification_failure(run_id, pair_id));
    };
    if stored_sha256.as_str() != span.content_sha256.0.as_str() {
        return Err(evidence_verification_failure(run_id, pair_id));
    }
    mapping::verify_span(span, &content)
        .map_err(|_| evidence_verification_failure(run_id, pair_id))
}

fn detail_from_record(
    record: PairRecord,
    evidence: Vec<VerifiedEvidenceMatch>,
    reviews: Vec<PairReview>,
    review_status: ReviewStatus,
) -> PairDetail {
    PairDetail {
        pair_id: record.pair_id,
        left_submission_id: record.left_submission_id,
        right_submission_id: record.right_submission_id,
        mode: record.mode,
        status: record.status,
        reason_codes: record.reason_codes,
        raw_similarity: record.raw_similarity,
        cohort_relative: record.cohort_relative,
        calibrated_risk: record.calibrated_risk,
        alternative_explanations: record.alternative_explanations,
        fully_explained: record.fully_explained,
        evidence_count: record.evidence_count,
        review_status,
        versions: record.versions,
        evidence,
        reviews,
    }
}

fn pair_status_code(status: PairStatus) -> &'static str {
    match status {
        PairStatus::Evaluated => "evaluated",
        PairStatus::Partial => "partial",
        PairStatus::NotEvaluated => "not_evaluated",
    }
}

fn coverage_caveats(coverage: &CoverageLedger) -> Vec<String> {
    let mut caveats = Vec::new();
    if coverage.incomplete_coverage {
        caveats.push("coverage_incomplete".to_owned());
    }
    if coverage.not_evaluated_pairs > 0 {
        caveats.push("not_evaluated_pairs_present".to_owned());
    }
    if coverage.partial_pairs > 0 {
        caveats.push("partial_pairs_present".to_owned());
    }
    if coverage.mode == Mode::Candidate {
        caveats.push("candidate_mode_coverage".to_owned());
    }
    if coverage.candidate_recall.status == CandidateRecallStatus::Unknown {
        caveats.push("candidate_recall_unknown".to_owned());
    }
    if coverage.approximate_index.is_some() {
        caveats.push("approximate_index_used".to_owned());
    }
    caveats
}
