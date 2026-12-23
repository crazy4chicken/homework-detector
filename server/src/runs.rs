//! Single-batch run acceptance, native Core typed preparation, and run detail
//! reads.
//!
//! One run is one comparison batch. The authenticated account creating the run
//! becomes its permanent owner. Request limits and semantic validation precede
//! duplicate and capacity checks, and preparation reuses the native Core typed
//! `RunInput`/`PreparedRun` boundary with `assignment_id = cohort_id = run_id`
//! and batch-local shared sources. No scores, evidence, or execution results
//! are fabricated here.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, TransactionBehavior};

use crate::dto::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, CoverageLedger, DiagnosticCause,
    DiagnosticInvariant, ErrorDiagnostic, ExclusionLedger, Id, ManifestSummary, Mode, RunAccepted,
    RunAcceptedStatus, RunCreateRequest, RunDetail, RunManifest, ScalarMap, ScalarValue,
    SharedSourceProvenance, SharedSourceSummary, SubmissionFile, Timestamp, VersionManifest,
};
use crate::foundation::{self, Error, Store};
use crate::policy::{Rejection, RunLimitAccount};

/// Internal failure outcome of a detection service call before projection.
#[derive(Debug)]
pub(crate) enum ServiceFailure {
    Denied(Rejection),
    Detection {
        diagnostic: ErrorDiagnostic,
        actor: Option<String>,
    },
}

fn owned(value: Option<&str>) -> Option<String> {
    value.map(str::to_owned)
}

impl ServiceFailure {
    pub(crate) fn detection(
        cause: DiagnosticCause,
        invariant: Option<DiagnosticInvariant>,
        run_id: Option<&str>,
        pair_id: Option<&str>,
    ) -> Self {
        Self::Detection {
            diagnostic: ErrorDiagnostic::new(cause, invariant, owned(run_id), owned(pair_id)),
            actor: None,
        }
    }

    pub(crate) fn with_actor(mut self, actor: Option<&str>) -> Self {
        let Some(actor) = actor else {
            return self;
        };
        if let Self::Detection { actor: slot, .. } = &mut self {
            if slot.is_none() {
                *slot = Some(actor.to_owned());
            }
        }
        self
    }
}

/// Project a detection service outcome, auditing synchronous internal failures
/// once through the store after any transaction has been rolled back.
pub(crate) fn finish<T>(
    store: &Store,
    request_id: &str,
    result: Result<T, ServiceFailure>,
) -> Result<T, Error> {
    match result {
        Ok(value) => Ok(value),
        Err(ServiceFailure::Denied(rejection)) => Err(Error::Denied(rejection)),
        Err(ServiceFailure::Detection { diagnostic, actor }) => Err(store.detection_failure(
            request_id,
            actor.as_deref(),
            diagnostic,
        )),
    }
}

pub(crate) fn storage_failure(
    error: rusqlite::Error,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ServiceFailure {
    let cause = match foundation::classify_storage_error(&error) {
        DiagnosticCause::StorageCorrupt => DiagnosticCause::StorageCorrupt,
        _ => DiagnosticCause::StorageUnavailable,
    };
    ServiceFailure::detection(cause, None, run_id, pair_id)
}

pub(crate) fn transaction_failure(
    error: rusqlite::Error,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ServiceFailure {
    let cause = match foundation::classify_storage_error(&error) {
        DiagnosticCause::StorageCorrupt => DiagnosticCause::StorageCorrupt,
        _ => DiagnosticCause::TransactionFailed,
    };
    ServiceFailure::detection(cause, None, run_id, pair_id)
}

pub(crate) fn corrupt_failure(run_id: Option<&str>, pair_id: Option<&str>) -> ServiceFailure {
    ServiceFailure::detection(DiagnosticCause::StorageCorrupt, None, run_id, pair_id)
}

pub(crate) fn serialization_failure(run_id: Option<&str>, pair_id: Option<&str>) -> ServiceFailure {
    ServiceFailure::detection(
        DiagnosticCause::SerializationFailed,
        None,
        run_id,
        pair_id,
    )
}

pub(crate) fn unexpected_failure(run_id: Option<&str>, pair_id: Option<&str>) -> ServiceFailure {
    ServiceFailure::detection(
        DiagnosticCause::UnexpectedFailure,
        None,
        run_id,
        pair_id,
    )
}

pub(crate) fn core_output_failure(
    invariant: DiagnosticInvariant,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ServiceFailure {
    ServiceFailure::detection(
        DiagnosticCause::CoreOutputInvariantFailed,
        Some(invariant),
        run_id,
        pair_id,
    )
}

pub(crate) fn mapping_failure(
    failure: crate::mapping::MappingFailure,
    run_id: Option<&str>,
) -> ServiceFailure {
    core_output_failure(failure.invariant, run_id, failure.pair_id.as_deref())
}

pub(crate) fn transaction_error_failure(
    error: Error,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ServiceFailure {
    match error {
        Error::Denied(rejection) => ServiceFailure::Denied(rejection),
        Error::Detection(detail) => match detail.diagnostic {
            Some(diagnostic) => ServiceFailure::Detection {
                diagnostic,
                actor: None,
            },
            None => unexpected_failure(run_id, pair_id),
        },
        Error::Storage | Error::InternalError | Error::CoreOutputInvalid | Error::InvalidInput => {
            ServiceFailure::detection(DiagnosticCause::TransactionFailed, None, run_id, pair_id)
        }
    }
}

pub(crate) fn error_failure(
    error: Error,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) -> ServiceFailure {
    match error {
        Error::Denied(rejection) => ServiceFailure::Denied(rejection),
        Error::Detection(detail) => match detail.diagnostic {
            Some(diagnostic) => ServiceFailure::Detection {
                diagnostic,
                actor: None,
            },
            None => unexpected_failure(run_id, pair_id),
        },
        Error::Storage => ServiceFailure::detection(
            DiagnosticCause::StorageUnavailable,
            None,
            run_id,
            pair_id,
        ),
        Error::InternalError => unexpected_failure(run_id, pair_id),
        Error::CoreOutputInvalid => {
            core_output_failure(DiagnosticInvariant::ModelOutputInvalid, run_id, pair_id)
        }
        Error::InvalidInput => unexpected_failure(run_id, pair_id),
    }
}

/// Maximum UTF-8 byte length of a client-supplied detection identifier before
/// any expansion, lookup, or Core call. Response identifiers preserve their
/// full Core-emitted values.
pub(crate) const MAX_DETECTION_ID_BYTES: usize = 128;

/// Reject a client-supplied detection identifier longer than 128 UTF-8 bytes
/// before it is expanded, looked up, or passed to Core.
pub(crate) fn ensure_detection_id(value: &str) -> Result<(), Error> {
    if value.len() > MAX_DETECTION_ID_BYTES {
        Err(Error::Denied(Rejection::ValidationFailed))
    } else {
        Ok(())
    }
}

/// Trusted deployment version inputs supplied by the server, never the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deployment {
    /// Trusted manifest schema version recorded in the response manifest
    /// summary.
    pub schema_version: String,
    /// Trusted policy version recorded in the response manifest summary.
    pub policy_version: String,
    /// Trusted Core version manifest seed. `input_snapshot_sha256` is a seed
    /// only: preparation computes and installs the real verified digest.
    pub versions: homework_core::VersionManifest,
}

struct ResultSnapshot {
    coverage: String,
    versions: String,
    exclusions: String,
}

enum PrepareFailure {
    Configuration,
    Denied(Rejection),
    CoreOutput(DiagnosticInvariant),
    Unexpected,
}

/// Validate, limit-check, and prepare one batch request with the native Core
/// typed boundary, returning both the prepared run and the exact validated
/// Core manifest used for execution.
pub fn prepare_with_manifest(
    request: &RunCreateRequest,
    deployment: &Deployment,
) -> Result<(homework_core::PreparedRun, homework_core::RunManifest), Error> {
    prepare_typed(request, deployment).map_err(|failure| match failure {
        PrepareFailure::Configuration | PrepareFailure::Unexpected => Error::InternalError,
        PrepareFailure::Denied(rejection) => Error::Denied(rejection),
        PrepareFailure::CoreOutput(_) => Error::CoreOutputInvalid,
    })
}

fn prepare_typed(
    request: &RunCreateRequest,
    deployment: &Deployment,
) -> Result<(homework_core::PreparedRun, homework_core::RunManifest), PrepareFailure> {
    validate_deployment(deployment).map_err(|_| PrepareFailure::Configuration)?;
    check_request_limits(request).map_err(|error| match error {
        Error::Denied(rejection) => PrepareFailure::Denied(rejection),
        _ => PrepareFailure::Unexpected,
    })?;
    validate_request(request).map_err(|error| match error {
        Error::Denied(rejection) => PrepareFailure::Denied(rejection),
        _ => PrepareFailure::Unexpected,
    })?;

    let mut input = build_input(request, deployment);
    let digest = input
        .produce_input_snapshot_sha256()
        .map_err(map_core_prepare_error)?;
    input.manifest.versions.input_snapshot_sha256 = digest;
    let manifest = input.manifest.clone();
    let prepared = input.prepare().map_err(map_core_prepare_error)?;
    prepared
        .verify_input_snapshot_sha256()
        .map_err(|_| PrepareFailure::CoreOutput(DiagnosticInvariant::PayloadInvariantInvalid))?;
    Ok((prepared, manifest))
}

/// Validate and prepare one batch request with the native Core typed boundary.
pub fn prepare(
    request: &RunCreateRequest,
    deployment: &Deployment,
) -> Result<homework_core::PreparedRun, Error> {
    Ok(prepare_with_manifest(request, deployment)?.0)
}

/// Authenticate the account, validate and prepare the batch, and durably
/// accept it into the bounded queue in one immediate transaction.
pub fn create_run(
    store: &mut Store,
    token: &str,
    request: RunCreateRequest,
    deployment: Deployment,
    request_id: &str,
    at: i64,
) -> Result<RunAccepted, Error> {
    let outcome = create_run_inner(store, token, &request, &deployment, request_id, at);
    finish(store, request_id, outcome)
}

fn create_run_inner(
    store: &mut Store,
    token: &str,
    request: &RunCreateRequest,
    deployment: &Deployment,
    request_id: &str,
    at: i64,
) -> Result<RunAccepted, ServiceFailure> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| storage_failure(error, None, None))?;

    let user = match crate::queue::authenticate_audited(&tx, token, request_id, at) {
        Ok(user) => user,
        Err(error) => {
            if matches!(&error, Error::Denied(Rejection::Unauthenticated)) {
                tx.commit()
                    .map_err(|error| transaction_failure(error, None, None))?;
                return Err(ServiceFailure::Denied(Rejection::Unauthenticated));
            }
            return Err(error_failure(error, None, None));
        }
    };

    let actor_id = user.user_id.as_str();
    let outcome = (|tx: rusqlite::Transaction<'_>| -> Result<RunAccepted, ServiceFailure> {
        let (prepared, manifest) =
            prepare_typed(request, deployment).map_err(|failure| match failure {
                PrepareFailure::Denied(rejection) => ServiceFailure::Denied(rejection),
                PrepareFailure::Configuration => ServiceFailure::detection(
                    DiagnosticCause::InvalidConfiguration,
                    None,
                    None,
                    None,
                ),
                PrepareFailure::CoreOutput(invariant) => {
                    core_output_failure(invariant, Some(request.manifest.run_id.0.as_str()), None)
                }
                PrepareFailure::Unexpected => {
                    unexpected_failure(Some(request.manifest.run_id.0.as_str()), None)
                }
            })?;
        let run_id = request.manifest.run_id.0.as_str();
        let accepted_context = build_accepted_context(request, &prepared, &manifest)
            .map_err(|invariant| core_output_failure(invariant, Some(run_id), None))?;
        let summary = manifest_summary(&request.manifest, deployment);
        let pending_versions = crate::mapping::pending_versions(&prepared)
            .map_err(|failure| mapping_failure(failure, Some(run_id)))?;
        let exclusions = crate::mapping::exclusions(request, &prepared)
            .map_err(|failure| mapping_failure(failure, Some(run_id)))?;
        let input_snapshot_sha256 = prepared.versions().input_snapshot_sha256.clone();

        let manifest_bytes = serde_json::to_vec(&summary)
            .map_err(|_| serialization_failure(Some(run_id), None))?;
        let payload_bytes =
            serde_json::to_vec(request).map_err(|_| serialization_failure(Some(run_id), None))?;
        let versions_bytes = serde_json::to_vec(&pending_versions)
            .map_err(|_| serialization_failure(Some(run_id), None))?;
        let exclusions_bytes = serde_json::to_vec(&exclusions)
            .map_err(|_| serialization_failure(Some(run_id), None))?;
        let accepted_context_bytes = serde_json::to_vec(&accepted_context)
            .map_err(|_| serialization_failure(Some(run_id), None))?;

        let new_run = crate::queue::NewRun {
            run_id,
            owner_id: user.user_id.as_str(),
            manifest: &manifest_bytes,
            payload: &payload_bytes,
            versions: &versions_bytes,
            exclusions: &exclusions_bytes,
            input_snapshot_sha256: &input_snapshot_sha256,
            accepted_context: &accepted_context_bytes,
            request_id,
            at,
        };
        match crate::queue::accept_in_tx(&tx, &new_run) {
            Ok(accepted) => {
                tx.commit()
                    .map_err(|error| transaction_failure(error, Some(run_id), None))?;
                Ok(RunAccepted {
                    run_id: Id(accepted.run_id),
                    status: RunAcceptedStatus::Accepted,
                })
            }
            Err(Error::Denied(rejection @ Rejection::QueueSaturated)) => {
                tx.commit()
                    .map_err(|error| transaction_failure(error, Some(run_id), None))?;
                Err(ServiceFailure::Denied(rejection))
            }
            Err(Error::Denied(rejection)) => Err(ServiceFailure::Denied(rejection)),
            Err(Error::Storage) => Err(ServiceFailure::detection(
                DiagnosticCause::QueueIoFailed,
                None,
                Some(run_id),
                None,
            )),
            Err(Error::Detection(detail)) => Err(match detail.diagnostic {
                Some(diagnostic) => ServiceFailure::Detection {
                    diagnostic,
                    actor: None,
                },
                None => unexpected_failure(Some(run_id), None),
            }),
            Err(_) => Err(unexpected_failure(Some(run_id), None)),
        }
    })(tx);
    outcome.map_err(|failure| failure.with_actor(Some(actor_id)))
}

/// Read one run detail for the run owner or an administrator.
///
/// Pending runs report `coverage` null and pending version provenance with
/// `replay_provenance` null. Completed runs read the committed result snapshot.
/// Absent and unauthorized runs are concealed as `not_found`.
pub fn get_run(
    store: &mut Store,
    token: &str,
    run_id: &str,
    request_id: &str,
    at: i64,
) -> Result<RunDetail, Error> {
    let outcome = get_run_inner(store, token, run_id, request_id, at);
    finish(store, request_id, outcome)
}

fn get_run_inner(
    store: &mut Store,
    token: &str,
    run_id: &str,
    request_id: &str,
    at: i64,
) -> Result<RunDetail, ServiceFailure> {
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| storage_failure(error, None, None))?;
    let user = match crate::queue::authenticate_audited(&tx, token, request_id, at) {
        Ok(user) => user,
        Err(error) => {
            return match error {
                Error::Denied(rejection) => {
                    tx.commit()
                        .map_err(|error| transaction_failure(error, None, None))?;
                    Err(ServiceFailure::Denied(rejection))
                }
                other => Err(error_failure(other, None, None)),
            };
        }
    };
    let actor_id = user.user_id.as_str();
    let outcome = (|tx: rusqlite::Transaction<'_>| -> Result<RunDetail, ServiceFailure> {
        if let Err(error) = ensure_detection_id(run_id) {
            return match error {
                Error::Denied(rejection) => {
                    tx.commit()
                        .map_err(|error| transaction_failure(error, None, None))?;
                    Err(ServiceFailure::Denied(rejection))
                }
                other => Err(error_failure(other, None, None)),
            };
        }
        if let Err(error) =
            crate::queue::authorize_run_audited(&tx, &user, run_id, false, request_id, at)
        {
            return match error {
                Error::Denied(rejection) => {
                    tx.commit()
                        .map_err(|error| transaction_failure(error, None, None))?;
                    Err(ServiceFailure::Denied(rejection))
                }
                other => Err(error_failure(other, None, None)),
            };
        }
        let Some(stored) = crate::queue::load_run(&tx, run_id)
            .map_err(|_| corrupt_failure(Some(run_id), None))?
        else {
            return Err(corrupt_failure(Some(run_id), None));
        };
        let snapshot = load_result_snapshot(&tx, run_id)
            .map_err(|error| storage_failure(error, Some(run_id), None))?;
        tx.commit()
            .map_err(|error| transaction_failure(error, Some(run_id), None))?;

        let corrupt = || corrupt_failure(Some(run_id), None);
        let manifest: ManifestSummary =
            serde_json::from_slice(&stored.manifest).map_err(|_| corrupt())?;
        let failure = match (&stored.state, &stored.failure) {
            (crate::queue::QueueState::Failed, Some(failure)) => {
                Some(crate::queue::failure_response(&stored.run_id, failure))
            }
            (crate::queue::QueueState::Failed, None) => return Err(corrupt()),
            (_, None) => None,
            (_, Some(_)) => return Err(corrupt()),
        };

        let (coverage, versions, exclusions) = match stored.state {
            crate::queue::QueueState::Completed => {
                let snapshot = snapshot.ok_or_else(|| corrupt_failure(Some(run_id), None))?;
                let coverage: CoverageLedger =
                    serde_json::from_str(&snapshot.coverage).map_err(|_| corrupt())?;
                let versions: VersionManifest =
                    serde_json::from_str(&snapshot.versions).map_err(|_| corrupt())?;
                let exclusions: ExclusionLedger =
                    serde_json::from_str(&snapshot.exclusions).map_err(|_| corrupt())?;
                if versions.replay_provenance.is_none() {
                    return Err(corrupt());
                }
                (Some(coverage), versions, exclusions)
            }
            crate::queue::QueueState::Failed => match snapshot {
                Some(snapshot) => {
                    let coverage: CoverageLedger =
                        serde_json::from_str(&snapshot.coverage).map_err(|_| corrupt())?;
                    let versions: VersionManifest =
                        serde_json::from_str(&snapshot.versions).map_err(|_| corrupt())?;
                    let exclusions: ExclusionLedger =
                        serde_json::from_str(&snapshot.exclusions).map_err(|_| corrupt())?;
                    (Some(coverage), versions, exclusions)
                }
                None => {
                    let pending_versions: VersionManifest =
                        serde_json::from_slice(&stored.versions).map_err(|_| corrupt())?;
                    let pending_exclusions: ExclusionLedger =
                        serde_json::from_slice(&stored.exclusions).map_err(|_| corrupt())?;
                    (None, pending_versions, pending_exclusions)
                }
            },
            crate::queue::QueueState::Accepted | crate::queue::QueueState::Running => {
                if snapshot.is_some() {
                    return Err(corrupt());
                }
                let pending_versions: VersionManifest =
                    serde_json::from_slice(&stored.versions).map_err(|_| corrupt())?;
                let pending_exclusions: ExclusionLedger =
                    serde_json::from_slice(&stored.exclusions).map_err(|_| corrupt())?;
                (None, pending_versions, pending_exclusions)
            }
        };

        let created_at = Timestamp(
            timestamp(stored.accepted_at)
                .map_err(|_| serialization_failure(Some(run_id), None))?,
        );
        let updated_ms = stored
            .finished_at
            .or(stored.started_at)
            .unwrap_or(stored.accepted_at);
        let updated_at = Timestamp(
            timestamp(updated_ms).map_err(|_| serialization_failure(Some(run_id), None))?,
        );

        Ok(RunDetail {
            run_id: Id(stored.run_id),
            state: stored.state.wire_state(),
            manifest,
            coverage,
            exclusions,
            versions,
            failure,
            created_at,
            updated_at,
        })
    })(tx);
    outcome.map_err(|failure| failure.with_actor(Some(actor_id)))
}

/// Convert Unix milliseconds to an RFC 3339 UTC timestamp string.
///
/// The deterministic wire form is `YYYY-MM-DDTHH:MM:SS.mmmZ`. Values whose UTC
/// year falls outside `0000..=9999` are rejected as an internal error.
pub fn timestamp(at: i64) -> Result<String, Error> {
    const MILLIS_PER_DAY: i64 = 86_400_000;
    let days = at.div_euclid(MILLIS_PER_DAY);
    let millis_of_day = at.rem_euclid(MILLIS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    if !(0..=9999).contains(&year) {
        return Err(Error::InternalError);
    }
    let total_seconds = millis_of_day / 1000;
    let millis = millis_of_day % 1000;
    let hour = total_seconds / 3600;
    let minute = (total_seconds % 3600) / 60;
    let second = total_seconds % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

/// Gregorian calendar date for a day count relative to 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

fn validate_deployment(deployment: &Deployment) -> Result<(), Error> {
    if deployment.schema_version.is_empty() || deployment.policy_version.is_empty() {
        return Err(Error::InternalError);
    }
    Ok(())
}

fn check_request_limits(request: &RunCreateRequest) -> Result<(), Error> {
    let mut limits = RunLimitAccount::new();
    for submission in &request.submissions {
        limits.count_submission().map_err(Error::Denied)?;
        for file in &submission.files {
            limits
                .account_file(&file.content_base64)
                .map_err(Error::Denied)?;
        }
    }
    if let Some(shared_sources) = &request.manifest.shared_sources {
        for source in shared_sources {
            for file in &source.files {
                limits
                    .account_file(&file.content_base64)
                    .map_err(Error::Denied)?;
            }
        }
    }
    Ok(())
}

fn invalid_request() -> Error {
    Error::Denied(Rejection::ValidationFailed)
}

fn validate_request(request: &RunCreateRequest) -> Result<(), Error> {
    validate_request_identifiers(request)?;
    let manifest = &request.manifest;
    if manifest.run_id.0.is_empty() {
        return Err(invalid_request());
    }
    match manifest.mode {
        Mode::Exhaustive => {
            if manifest.candidate_policy.is_some() {
                return Err(invalid_request());
            }
        }
        Mode::Candidate => {
            let Some(policy) = &manifest.candidate_policy else {
                return Err(invalid_request());
            };
            validate_candidate_policy(policy)?;
        }
    }
    if let Some(languages) = &manifest.languages {
        if languages.iter().any(|language| language.0.is_empty()) {
            return Err(invalid_request());
        }
    }
    if let Some(shared_sources) = &manifest.shared_sources {
        let mut registry_ids: BTreeSet<&str> = BTreeSet::new();
        for source in shared_sources {
            if source.registry_id.0.is_empty() || !registry_ids.insert(source.registry_id.0.as_str())
            {
                return Err(invalid_request());
            }
            if source.files.is_empty() {
                return Err(invalid_request());
            }
            validate_files(&source.files)?;
        }
    }
    if request.submissions.is_empty() {
        return Err(invalid_request());
    }
    let mut submission_ids: BTreeSet<&str> = BTreeSet::new();
    for submission in &request.submissions {
        if submission.submission_id.0.is_empty()
            || !submission_ids.insert(submission.submission_id.0.as_str())
        {
            return Err(invalid_request());
        }
        if submission
            .author_key
            .as_ref()
            .is_some_and(|key| key.0.is_empty())
        {
            return Err(invalid_request());
        }
        if submission.files.is_empty() {
            return Err(invalid_request());
        }
        validate_files(&submission.files)?;
    }
    Ok(())
}

/// Bound every client-supplied detection identifier before any expansion,
/// set allocation, lookup, or Core call.
fn validate_request_identifiers(request: &RunCreateRequest) -> Result<(), Error> {
    let manifest = &request.manifest;
    ensure_detection_id(&manifest.run_id.0)?;
    if let Some(policy) = &manifest.candidate_policy {
        ensure_detection_id(&policy.blocking_policy_version.0)?;
        if let Some(index) = &policy.approximate_index {
            ensure_detection_id(&index.version.0)?;
        }
    }
    if let Some(shared_sources) = &manifest.shared_sources {
        for source in shared_sources {
            ensure_detection_id(&source.registry_id.0)?;
            for file in &source.files {
                ensure_detection_id(&file.file_id.0)?;
            }
        }
    }
    for submission in &request.submissions {
        ensure_detection_id(&submission.submission_id.0)?;
        if let Some(author_key) = &submission.author_key {
            ensure_detection_id(&author_key.0)?;
        }
        for file in &submission.files {
            ensure_detection_id(&file.file_id.0)?;
        }
    }
    Ok(())
}

fn validate_candidate_policy(policy: &CandidatePolicy) -> Result<(), Error> {
    if policy.signals.len() < 2
        || policy
            .signals
            .iter()
            .enumerate()
            .any(|(index, signal)| policy.signals[..index].contains(signal))
    {
        return Err(invalid_request());
    }
    if policy.blocking_policy_version.0.is_empty() {
        return Err(invalid_request());
    }
    if let Some(index) = &policy.approximate_index {
        if index.version.0.is_empty() {
            return Err(invalid_request());
        }
    }
    Ok(())
}

fn validate_files(files: &[SubmissionFile]) -> Result<(), Error> {
    for file in files {
        if file.file_id.0.is_empty() || file.content_base64.is_empty() {
            return Err(invalid_request());
        }
    }
    Ok(())
}

fn map_core_prepare_error(error: homework_core::DetectionError) -> PrepareFailure {
    match error.code.as_str() {
        "submission_limit_exceeded" | "aggregate_size_limit_exceeded" => {
            PrepareFailure::Denied(Rejection::RunLimitsExceeded)
        }
        "invalid_version_hash" | "missing_version" => PrepareFailure::Configuration,
        "snapshot_digest_mismatch" => {
            PrepareFailure::CoreOutput(DiagnosticInvariant::PayloadInvariantInvalid)
        }
        "missing_trusted_membership" => PrepareFailure::Unexpected,
        _ => PrepareFailure::Denied(Rejection::ValidationFailed),
    }
}

fn build_input(request: &RunCreateRequest, deployment: &Deployment) -> homework_core::RunInput {
    let manifest = &request.manifest;
    let run_id = manifest.run_id.0.as_str();
    let shared_sources = match &manifest.shared_sources {
        Some(sources) => sources
            .iter()
            .map(|source| homework_core::SharedSource {
                registry_id: source.registry_id.0.clone(),
                provenance: provenance_literal(source.provenance).to_owned(),
                cohort_id: run_id.to_owned(),
                assignment_id: run_id.to_owned(),
                files: core_files(&source.files),
            })
            .collect(),
        None => Vec::new(),
    };
    let core_manifest = homework_core::RunManifest {
        schema_version: deployment.schema_version.clone(),
        policy_version: deployment.policy_version.clone(),
        run_id: run_id.to_owned(),
        cohort_id: run_id.to_owned(),
        assignment_id: run_id.to_owned(),
        comparison_scope: homework_core::ComparisonScope {
            cohort_ids: vec![run_id.to_owned()],
            cross_cohort_authorized: false,
        },
        mode: core_mode(manifest.mode),
        candidate_policy: manifest
            .candidate_policy
            .as_ref()
            .map(core_candidate_policy),
        shared_sources,
        collaboration_groups: Vec::new(),
        versions: deployment.versions.clone(),
    };
    let submissions = request
        .submissions
        .iter()
        .map(|submission| homework_core::Submission {
            submission_id: submission.submission_id.0.clone(),
            author_key: submission.author_key.as_ref().map(|key| key.0.clone()),
            language: None,
            files: core_files(&submission.files),
        })
        .collect();
    let mut submission_cohorts = BTreeMap::new();
    for submission in &request.submissions {
        submission_cohorts.insert(submission.submission_id.0.clone(), run_id.to_owned());
    }
    homework_core::RunInput {
        manifest: core_manifest,
        submissions,
        trusted_context: homework_core::TrustedRunContext {
            submission_cohorts,
            cross_cohort_authorization: None,
        },
    }
}

fn core_mode(mode: Mode) -> homework_core::ComparisonMode {
    match mode {
        Mode::Exhaustive => homework_core::ComparisonMode::Exhaustive,
        Mode::Candidate => homework_core::ComparisonMode::Candidate,
    }
}

fn core_signal(signal: CandidateSignal) -> homework_core::CandidateSignal {
    match signal {
        CandidateSignal::ExactHash => homework_core::CandidateSignal::ExactHash,
        CandidateSignal::LexicalFingerprint => homework_core::CandidateSignal::LexicalFingerprint,
        CandidateSignal::EncoderRetrieval => homework_core::CandidateSignal::EncoderRetrieval,
    }
}

pub(crate) fn core_candidate_policy(policy: &CandidatePolicy) -> homework_core::CandidatePolicy {
    homework_core::CandidatePolicy {
        signals: policy.signals.iter().copied().map(core_signal).collect(),
        budget_pair_ceiling: policy.budget_pair_ceiling,
        blocking_policy_version: policy.blocking_policy_version.0.clone(),
        approximate_index: policy
            .approximate_index
            .as_ref()
            .map(core_candidate_index),
    }
}

fn core_candidate_index(index: &CandidateIndexSpec) -> homework_core::CandidateIndexSpec {
    homework_core::CandidateIndexSpec {
        version: index.version.0.clone(),
        parameters: core_parameters(&index.parameters),
    }
}

fn core_parameters(parameters: &ScalarMap) -> Vec<homework_core::NamedParameter> {
    parameters
        .0
        .iter()
        .map(|(name, value)| homework_core::NamedParameter {
            name: name.clone(),
            value: match value {
                ScalarValue::Integer(value) => value.to_string(),
                ScalarValue::Number(value) => value.to_string(),
                ScalarValue::Boolean(value) => value.to_string(),
                ScalarValue::String(value) => value.clone(),
            },
        })
        .collect()
}

fn core_media(media_type: crate::dto::MediaType) -> homework_core::MediaType {
    match media_type {
        crate::dto::MediaType::Text => homework_core::MediaType::Text,
        crate::dto::MediaType::Code => homework_core::MediaType::Code,
        crate::dto::MediaType::Mixed => homework_core::MediaType::Mixed,
    }
}

fn core_files(files: &[SubmissionFile]) -> Vec<homework_core::RawFile> {
    files
        .iter()
        .map(|file| homework_core::RawFile {
            file_id: file.file_id.0.clone(),
            filename: file.path.0.clone(),
            media_type: core_media(file.media_type),
            content_base64: file.content_base64.clone(),
            content_sha256: file.content_sha256.0.clone(),
        })
        .collect()
}

pub(crate) fn provenance_literal(provenance: SharedSourceProvenance) -> &'static str {
    match provenance {
        SharedSourceProvenance::StarterFile => "starter_file",
        SharedSourceProvenance::Template => "template",
        SharedSourceProvenance::LicensedSnippet => "licensed_snippet",
        SharedSourceProvenance::CommonLibrary => "common_library",
        SharedSourceProvenance::ApprovedPriorExample => "approved_prior_example",
    }
}

/// Build the exact immutable accepted context persisted at acceptance.
///
/// Binds trusted deployment schema/policy and full Core version inputs,
/// validated mode/candidate policy/languages, single-batch scope, submission
/// author grouping, declared batch shared sources, the sealed input snapshot
/// digest, and the Core effective analysis-context provenance.
fn build_accepted_context(
    request: &RunCreateRequest,
    prepared: &homework_core::PreparedRun,
    manifest: &homework_core::RunManifest,
) -> Result<crate::queue::AcceptedContext, DiagnosticInvariant> {
    let effective = homework_core::replay::EffectiveAnalysisContext::from_prepared(prepared, manifest)
        .map_err(|_| DiagnosticInvariant::PayloadInvariantInvalid)?;
    let provenance = effective.provenance();
    let input_snapshot_sha256 = prepared
        .verify_input_snapshot_sha256()
        .map_err(|_| DiagnosticInvariant::PayloadInvariantInvalid)?;
    Ok(crate::queue::AcceptedContext {
        schema_version: effective.schema_version,
        policy_version: effective.policy_version,
        run_id: effective.run_id,
        cohort_id: effective.cohort_id,
        assignment_id: effective.assignment_id,
        included_cohort_ids: effective.included_cohort_ids,
        cross_cohort_authorization_id: effective.cross_cohort_authorization_id,
        mode: dto_mode(effective.mode),
        candidate_policy: request.manifest.candidate_policy.clone(),
        languages: request.manifest.languages.as_ref().map(|languages| {
            languages
                .iter()
                .map(|language| language.0.clone())
                .collect()
        }),
        submissions: request
            .submissions
            .iter()
            .map(|submission| crate::queue::AcceptedSubmission {
                submission_id: submission.submission_id.0.clone(),
                author_key: submission.author_key.as_ref().map(|key| key.0.clone()),
            })
            .collect(),
        shared_sources: request.manifest.shared_sources.as_ref().map(|sources| {
            sources
                .iter()
                .map(|source| crate::queue::AcceptedSharedSource {
                    registry_id: source.registry_id.0.clone(),
                    provenance: provenance_literal(source.provenance).to_owned(),
                    files: source
                        .files
                        .iter()
                        .map(|file| crate::queue::AcceptedFile {
                            file_id: file.file_id.0.clone(),
                            path: file.path.0.clone(),
                            media_type: file.media_type,
                            content_sha256: file.content_sha256.0.clone(),
                        })
                        .collect(),
                })
                .collect()
        }),
        versions: crate::queue::AcceptedVersionManifest::from_core(prepared.versions()),
        input_snapshot_sha256,
        analysis_context: crate::queue::AcceptedAnalysisContext {
            version: provenance.version,
            sha256: provenance.sha256,
        },
    })
}

fn dto_mode(mode: homework_core::ComparisonMode) -> Mode {
    match mode {
        homework_core::ComparisonMode::Exhaustive => Mode::Exhaustive,
        homework_core::ComparisonMode::Candidate => Mode::Candidate,
    }
}

fn manifest_summary(manifest: &RunManifest, deployment: &Deployment) -> ManifestSummary {
    ManifestSummary {
        schema_version: Id(deployment.schema_version.clone()),
        policy_version: Id(deployment.policy_version.clone()),
        run_id: manifest.run_id.clone(),
        mode: manifest.mode,
        candidate_policy: manifest.candidate_policy.clone(),
        languages: manifest.languages.clone(),
        shared_sources: manifest.shared_sources.as_ref().map(|sources| {
            sources
                .iter()
                .map(|source| SharedSourceSummary {
                    registry_id: source.registry_id.clone(),
                    provenance: source.provenance,
                    file_count: source.files.len() as u64,
                })
                .collect()
        }),
    }
}

fn load_result_snapshot(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
) -> rusqlite::Result<Option<ResultSnapshot>> {
    tx.query_row(
        "SELECT coverage, versions, exclusions FROM run_results WHERE run_id = ?1",
        [run_id],
        |row| {
            Ok(ResultSnapshot {
                coverage: row.get(0)?,
                versions: row.get(1)?,
                exclusions: row.get(2)?,
            })
        },
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{
        MediaType, NonEmptyString, SafePath, Sha256, SharedSource, SubmissionInput,
    };

    const CONTENT_SHA: &str = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";

    fn deployment() -> Deployment {
        Deployment {
            schema_version: "schema-1".to_owned(),
            policy_version: "policy-1".to_owned(),
            versions: homework_core::VersionManifest {
                input_snapshot_sha256: String::new(),
                pipeline_version: "pipeline-1".to_owned(),
                normalization_versions: vec!["normalization-1".to_owned()],
                chunking_version: "chunking-1".to_owned(),
                candidate_index_version: None,
                candidate_index_parameters: Vec::new(),
                encoder_artifact_id: "encoder-1".to_owned(),
                encoder_artifact_sha256: "a".repeat(64),
                tokenizer_revision: "tokenizer-1".to_owned(),
                calibration_version: None,
                threshold_policy_version: "threshold-1".to_owned(),
                configuration_version: "configuration-1".to_owned(),
                random_seed: 7,
                runtime_version: "runtime-1".to_owned(),
                handoff_version: "handoff-1".to_owned(),
            },
        }
    }

    fn file(file_id: &str) -> SubmissionFile {
        SubmissionFile {
            file_id: Id(file_id.to_owned()),
            path: SafePath(format!("{file_id}.txt")),
            media_type: MediaType::Text,
            content_base64: "YQ==".to_owned(),
            content_sha256: Sha256(CONTENT_SHA.to_owned()),
        }
    }

    fn submission(submission_id: &str) -> SubmissionInput {
        SubmissionInput {
            submission_id: Id(submission_id.to_owned()),
            author_key: None,
            files: vec![file("f1")],
        }
    }

    fn request(run_id: &str) -> RunCreateRequest {
        RunCreateRequest {
            manifest: RunManifest {
                run_id: Id(run_id.to_owned()),
                mode: Mode::Exhaustive,
                candidate_policy: None,
                languages: None,
                shared_sources: None,
            },
            submissions: vec![submission("a"), submission("b")],
        }
    }

    #[test]
    fn timestamp_formats_unix_milliseconds_as_rfc3339_utc() {
        assert_eq!(timestamp(0).unwrap(), "1970-01-01T00:00:00.000Z");
        assert_eq!(timestamp(1_000).unwrap(), "1970-01-01T00:00:01.000Z");
        assert_eq!(timestamp(1_001).unwrap(), "1970-01-01T00:00:01.001Z");
        assert_eq!(
            timestamp(951_782_400_000).unwrap(),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(
            timestamp(1_700_000_001_123).unwrap(),
            "2023-11-14T22:13:21.123Z"
        );
        assert_eq!(timestamp(-1_000).unwrap(), "1969-12-31T23:59:59.000Z");
        assert!(timestamp(i64::MAX).is_err());
    }

    #[test]
    fn prepare_seals_single_batch_core_input_and_manifest() {
        let request = request("run-1");
        let deployment = deployment();
        let (prepared, manifest) = prepare_with_manifest(&request, &deployment).unwrap();

        assert_eq!(manifest.schema_version, "schema-1");
        assert_eq!(manifest.policy_version, "policy-1");
        assert_eq!(manifest.run_id, "run-1");
        assert_eq!(manifest.cohort_id, "run-1");
        assert_eq!(manifest.assignment_id, "run-1");
        assert_eq!(manifest.comparison_scope.cohort_ids, vec!["run-1".to_owned()]);
        assert!(!manifest.comparison_scope.cross_cohort_authorized);
        assert!(manifest.collaboration_groups.is_empty());
        assert!(manifest.shared_sources.is_empty());
        assert_eq!(manifest.versions.input_snapshot_sha256.len(), 64);
        assert_eq!(
            manifest.versions.input_snapshot_sha256,
            prepared.versions().input_snapshot_sha256
        );

        let scope = prepared.scope();
        assert_eq!(scope.cohort_id, "run-1");
        assert_eq!(scope.assignment_id, "run-1");
        assert_eq!(scope.included_cohort_ids, vec!["run-1".to_owned()]);
        assert_eq!(scope.cross_cohort_authorization_id, None);
        assert_eq!(*prepared.mode(), homework_core::ComparisonMode::Exhaustive);
        assert_eq!(prepared.submissions().len(), 2);
        assert_eq!(prepared.submissions()[0].submission_id(), "a");
        assert_eq!(prepared.submissions()[0].cohort_id(), "run-1");
        assert_eq!(prepared.submissions()[1].submission_id(), "b");
        assert_eq!(prepared.submissions()[1].cohort_id(), "run-1");
        assert!(prepared.exclusions().is_empty());
        assert_eq!(
            prepared.verify_input_snapshot_sha256().unwrap(),
            manifest.versions.input_snapshot_sha256
        );
    }

    #[test]
    fn prepare_validates_limits_and_batch_declarations() {
        assert_eq!(
            prepare(&request(""), &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut duplicate_submission = request("run-1");
        duplicate_submission.submissions.push(submission("a"));
        assert_eq!(
            prepare(&duplicate_submission, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut duplicate_sources = request("run-1");
        duplicate_sources.manifest.shared_sources = Some(vec![
            SharedSource {
                registry_id: Id("src-1".to_owned()),
                provenance: SharedSourceProvenance::StarterFile,
                files: vec![file("s1")],
            },
            SharedSource {
                registry_id: Id("src-1".to_owned()),
                provenance: SharedSourceProvenance::Template,
                files: vec![file("s2")],
            },
        ]);
        assert_eq!(
            prepare(&duplicate_sources, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut exhaustive_with_policy = request("run-1");
        exhaustive_with_policy.manifest.candidate_policy = Some(CandidatePolicy {
            signals: vec![
                CandidateSignal::ExactHash,
                CandidateSignal::LexicalFingerprint,
            ],
            budget_pair_ceiling: None,
            blocking_policy_version: Id("candidate-nomination-v1".to_owned()),
            approximate_index: None,
        });
        assert_eq!(
            prepare(&exhaustive_with_policy, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut candidate_without_policy = request("run-1");
        candidate_without_policy.manifest.mode = Mode::Candidate;
        assert_eq!(
            prepare(&candidate_without_policy, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut candidate_duplicate_signals = request("run-1");
        candidate_duplicate_signals.manifest.mode = Mode::Candidate;
        candidate_duplicate_signals.manifest.candidate_policy = Some(CandidatePolicy {
            signals: vec![
                CandidateSignal::ExactHash,
                CandidateSignal::ExactHash,
            ],
            budget_pair_ceiling: None,
            blocking_policy_version: Id("candidate-nomination-v1".to_owned()),
            approximate_index: None,
        });
        assert_eq!(
            prepare(&candidate_duplicate_signals, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let too_many = RunCreateRequest {
            manifest: RunManifest {
                run_id: Id("x".repeat(MAX_DETECTION_ID_BYTES + 1)),
                mode: Mode::Exhaustive,
                candidate_policy: None,
                languages: None,
                shared_sources: None,
            },
            submissions: (0..501)
                .map(|index| submission(&format!("s-{index}")))
                .collect(),
        };
        assert_eq!(
            prepare(&too_many, &deployment()).unwrap_err(),
            Error::Denied(Rejection::RunLimitsExceeded)
        );

        let mut empty_language = request("run-1");
        empty_language.manifest.languages = Some(vec![NonEmptyString(String::new())]);
        assert_eq!(
            prepare(&empty_language, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut invalid_deployment = deployment();
        invalid_deployment.schema_version.clear();
        assert_eq!(
            prepare(&request("run-1"), &invalid_deployment).unwrap_err(),
            Error::InternalError
        );
    }

    #[test]
    fn detection_identifiers_are_bounded_at_128_utf8_bytes() {
        assert!(ensure_detection_id(&"a".repeat(128)).is_ok());
        assert_eq!(
            ensure_detection_id(&"a".repeat(129)),
            Err(Error::Denied(Rejection::ValidationFailed))
        );
        // Multi-byte scalar: 43 * 3 = 129 UTF-8 bytes.
        assert_eq!(
            ensure_detection_id(&"理".repeat(43)),
            Err(Error::Denied(Rejection::ValidationFailed))
        );

        let mut oversized_run = request("run-1");
        oversized_run.manifest.run_id = Id("r".repeat(129));
        assert_eq!(
            prepare(&oversized_run, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut oversized_submission = request("run-1");
        oversized_submission.submissions[0].submission_id = Id("s".repeat(129));
        assert_eq!(
            prepare(&oversized_submission, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut oversized_author = request("run-1");
        oversized_author.submissions[0].author_key = Some(Id("k".repeat(129)));
        assert_eq!(
            prepare(&oversized_author, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut oversized_file = request("run-1");
        oversized_file.submissions[0].files[0].file_id = Id("f".repeat(129));
        assert_eq!(
            prepare(&oversized_file, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut oversized_registry = request("run-1");
        oversized_registry.manifest.shared_sources = Some(vec![SharedSource {
            registry_id: Id("g".repeat(129)),
            provenance: SharedSourceProvenance::Template,
            files: vec![file("s1")],
        }]);
        assert_eq!(
            prepare(&oversized_registry, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut oversized_source_file = request("run-1");
        oversized_source_file.manifest.shared_sources = Some(vec![SharedSource {
            registry_id: Id("g".to_owned()),
            provenance: SharedSourceProvenance::Template,
            files: vec![file(&"s".repeat(129))],
        }]);
        assert_eq!(
            prepare(&oversized_source_file, &deployment()).unwrap_err(),
            Error::Denied(Rejection::ValidationFailed)
        );

        let mut max_run = request(&"r".repeat(128));
        max_run.submissions[0].author_key = Some(Id("k".repeat(128)));
        assert!(prepare(&max_run, &deployment()).is_ok());
    }

    #[test]
    fn accepted_context_binds_core_effective_context_and_declarations() {
        let mut request = request("run-ctx-1");
        request.manifest.languages = Some(vec![
            NonEmptyString("en".to_owned()),
            NonEmptyString("zh".to_owned()),
        ]);
        request.manifest.shared_sources = Some(vec![SharedSource {
            registry_id: Id("src-1".to_owned()),
            provenance: SharedSourceProvenance::Template,
            files: vec![file("s1")],
        }]);
        request.submissions[0].author_key = Some(Id("author-a".to_owned()));
        request.submissions[1].author_key = Some(Id("author-b".to_owned()));

        let deployment = deployment();
        let (prepared, manifest) = prepare_with_manifest(&request, &deployment).unwrap();
        let accepted = build_accepted_context(&request, &prepared, &manifest).unwrap();

        assert_eq!(accepted.schema_version, "schema-1");
        assert_eq!(accepted.policy_version, "policy-1");
        assert_eq!(accepted.run_id, "run-ctx-1");
        assert_eq!(accepted.cohort_id, "run-ctx-1");
        assert_eq!(accepted.assignment_id, "run-ctx-1");
        assert_eq!(accepted.included_cohort_ids, vec!["run-ctx-1".to_owned()]);
        assert_eq!(accepted.cross_cohort_authorization_id, None);
        assert_eq!(accepted.mode, Mode::Exhaustive);
        assert_eq!(accepted.candidate_policy, None);
        assert_eq!(
            accepted.languages,
            Some(vec!["en".to_owned(), "zh".to_owned()])
        );
        assert_eq!(
            accepted.submissions,
            vec![
                crate::queue::AcceptedSubmission {
                    submission_id: "a".to_owned(),
                    author_key: Some("author-a".to_owned()),
                },
                crate::queue::AcceptedSubmission {
                    submission_id: "b".to_owned(),
                    author_key: Some("author-b".to_owned()),
                },
            ]
        );
        let sources = accepted.shared_sources.as_ref().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].registry_id, "src-1");
        assert_eq!(sources[0].provenance, "template");
        assert_eq!(sources[0].files.len(), 1);
        assert_eq!(sources[0].files[0].file_id, "s1");
        assert_eq!(sources[0].files[0].path, "s1.txt");
        assert_eq!(sources[0].files[0].content_sha256, CONTENT_SHA);
        assert!(accepted.versions.matches_core(prepared.versions()));
        assert_eq!(
            accepted.versions.input_snapshot_sha256,
            prepared.versions().input_snapshot_sha256
        );
        assert_eq!(
            accepted.input_snapshot_sha256,
            prepared.verify_input_snapshot_sha256().unwrap()
        );
        assert_eq!(
            accepted.analysis_context.sha256,
            homework_core::replay::EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
                .unwrap()
                .provenance()
                .sha256
        );
        assert_eq!(accepted.analysis_context.sha256.len(), 64);
        assert_eq!(
            accepted.analysis_context.version,
            homework_core::replay::EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
                .unwrap()
                .provenance()
                .version
        );
    }

    #[test]
    fn prepare_isolates_mismatched_file_hash_into_exclusions() {
        let mut request = request("run-1");
        request.submissions[0].files[0].content_sha256 = Sha256("0".repeat(64));
        let (prepared, _manifest) = prepare_with_manifest(&request, &deployment()).unwrap();
        assert_eq!(prepared.exclusions().len(), 1);
        assert_eq!(prepared.submissions()[0].files().len(), 0);
        assert_eq!(prepared.submissions()[1].files().len(), 1);

        let ledger = crate::mapping::exclusions(&request, &prepared).unwrap();
        assert_eq!(ledger.total, 1);
        assert_eq!(ledger.items[0].owner_kind, crate::dto::ExclusionOwnerKind::Submission);
        assert_eq!(ledger.items[0].owner_id.0, "a");
        assert_eq!(ledger.items[0].file_id.as_ref().map(|id| id.0.as_str()), Some("f1"));
        assert_eq!(
            ledger.items[0].path.as_ref().map(|path| path.0.as_str()),
            Some("f1.txt")
        );
        assert_eq!(ledger.items[0].reason, crate::dto::ExclusionReason::InvalidContent);
        assert_eq!(ledger.items[0].code.0, "hash_mismatch");
    }
}
