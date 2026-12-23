//! End-to-end service tests for the internal detection business pipeline.
//!
//! Every completed run in this file executes the real native Core preparation
//! and lexical-only pipeline over real Store persistence and real accounts.
//! There are no mocks, fabricated scores, or detection routes involved.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use homework_core::pipeline::{PipelineHandoff, PipelineOptions, run_pipeline};
use homework_core::{
    ComparisonMode, PairRecord as CorePairRecord, PairStatus as CorePairStatus, PreparedRun,
    RunManifest as CoreRunManifest, VersionManifest as CoreVersionManifest,
};
use homework_server::dto;
use homework_server::foundation::{self, Store};
use homework_server::identity::Actor;
use homework_server::policy::Rejection;
use homework_server::{queue, results, reviews, runs};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const T0: i64 = 1_700_000_000_000;

const SHARED_PASSAGE: &str =
    "copernicus galileo kepler newton faraday maxwell curie bohr dirac planck";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        write!(&mut hex, "{byte:02x}").expect("write hex byte");
    }
    hex
}

fn filler(alphabet: &str, length: usize) -> String {
    alphabet.chars().cycle().take(length).collect()
}

fn passage_body(alphabet: &str) -> String {
    format!(
        "{}{SHARED_PASSAGE}{}",
        filler(alphabet, 140),
        filler(alphabet, 140)
    )
}

fn full_bodies() -> (String, String, String) {
    (
        passage_body("0123456789"),
        passage_body("!@#$%^&*()-_=+[]{};:,<>?"),
        filler("~", 160),
    )
}

fn valid_file_json(file_id: &str, path: &str, content: &[u8]) -> Value {
    json!({
        "file_id": file_id,
        "path": path,
        "media_type": "text",
        "content_base64": STANDARD.encode(content),
        "content_sha256": sha256_hex(content),
    })
}

fn mismatched_file_json(file_id: &str, path: &str, content: &[u8]) -> Value {
    let mut file = valid_file_json(file_id, path, content);
    file["content_sha256"] = json!("0".repeat(64));
    file
}

fn request_json(run_id: &str, submissions: Value) -> Value {
    json!({
        "manifest": {
            "run_id": run_id,
            "mode": "exhaustive",
            "candidate_policy": null,
        },
        "submissions": submissions,
    })
}

/// Four valid submissions (one with an excluded file) plus one submission
/// whose only file is excluded: 6 evaluated/partial pairs and 4 not_evaluated.
fn full_request_json(run_id: &str) -> Value {
    let (a, b, c) = full_bodies();
    request_json(
        run_id,
        json!([
            {
                "submission_id": "a",
                "files": [
                    valid_file_json("f1", "essay.txt", a.as_bytes()),
                    mismatched_file_json("bad", "bad.txt", b"corrupt digest"),
                ],
            },
            {
                "submission_id": "b",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
            {
                "submission_id": "c",
                "files": [valid_file_json("f1", "essay.txt", c.as_bytes())],
            },
            {
                "submission_id": "d",
                "files": [valid_file_json("f1", "essay.txt", c.as_bytes())],
            },
            {
                "submission_id": "e",
                "files": [mismatched_file_json(
                    "bad",
                    "bad.txt",
                    b"broken submission content",
                )],
            },
        ]),
    )
}

/// Two valid submissions sharing one passage: one evaluated pair with chunk
/// evidence and no repeated-across-cohort explanation.
fn small_request_json(run_id: &str) -> Value {
    let (a, b, _) = full_bodies();
    request_json(
        run_id,
        json!([
            {
                "submission_id": "a",
                "files": [valid_file_json("f1", "essay.txt", a.as_bytes())],
            },
            {
                "submission_id": "b",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
        ]),
    )
}

/// Three valid submissions: `b` and `c` are byte-identical, while `a` shares a
/// passage with `b`. Both the exact-file pair and the chunk pair carry
/// evidence.
fn reviewable_request_json(run_id: &str) -> Value {
    let (a, b, _) = full_bodies();
    request_json(
        run_id,
        json!([
            {
                "submission_id": "a",
                "files": [valid_file_json("f1", "essay.txt", a.as_bytes())],
            },
            {
                "submission_id": "b",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
            {
                "submission_id": "c",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
        ]),
    )
}

fn no_evidence_request_json(run_id: &str) -> Value {
    let mut submissions = Vec::new();
    for (index, digit) in ["1", "2", "3"].into_iter().enumerate() {
        let submission_id = ["a", "b", "c"][index];
        let body = filler(digit, 40);
        submissions.push(json!({
            "submission_id": submission_id,
            "files": [valid_file_json("f1", "essay.txt", body.as_bytes())],
        }));
    }
    request_json(run_id, json!(submissions))
}

fn authored_request_json(run_id: &str, author_key: Option<&str>) -> Value {
    let (a, b, _) = full_bodies();
    let mut first = json!({
        "submission_id": "a",
        "files": [valid_file_json("f1", "essay.txt", a.as_bytes())],
    });
    if let Some(key) = author_key {
        first["author_key"] = json!(key);
    }
    request_json(
        run_id,
        json!([
            first,
            {
                "submission_id": "b",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
        ]),
    )
}

fn candidate_request_json(run_id: &str, budget_pair_ceiling: Option<u64>) -> Value {
    let (a, b, _) = full_bodies();
    json!({
        "manifest": {
            "run_id": run_id,
            "mode": "candidate",
            "candidate_policy": {
                "signals": ["exact_hash", "lexical_fingerprint"],
                "budget_pair_ceiling": budget_pair_ceiling,
                "blocking_policy_version": "candidate-nomination-v1",
                "approximate_index": null,
            },
        },
        "submissions": [
            {
                "submission_id": "a",
                "files": [valid_file_json("f1", "essay.txt", a.as_bytes())],
            },
            {
                "submission_id": "b",
                "files": [valid_file_json("f1", "essay.txt", b.as_bytes())],
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn boundary_request_json(
    run_id: &str,
    submission_a: &str,
    author_key: Option<&str>,
    file_id_a: &str,
    content_a: &[u8],
    submission_b: &str,
    file_id_b: &str,
    content_b: &[u8],
    registry_id: Option<&str>,
) -> Value {
    let mut first = json!({
        "submission_id": submission_a,
        "files": [valid_file_json(file_id_a, "essay.txt", content_a)],
    });
    if let Some(key) = author_key {
        first["author_key"] = json!(key);
    }
    let second = json!({
        "submission_id": submission_b,
        "files": [valid_file_json(file_id_b, "essay.txt", content_b)],
    });
    let mut request = request_json(run_id, json!([first, second]));
    if let Some(registry_id) = registry_id {
        request["manifest"]["shared_sources"] = json!([{
            "registry_id": registry_id,
            "provenance": "starter_file",
            "files": [valid_file_json("source-file", "template.txt", b"template body")],
        }]);
    }
    request
}

fn deployment() -> runs::Deployment {
    deployment_variant("schema-1", "policy-1", "pipeline-1")
}

fn deployment_variant(
    schema_version: &str,
    policy_version: &str,
    pipeline_version: &str,
) -> runs::Deployment {
    runs::Deployment {
        schema_version: schema_version.to_owned(),
        policy_version: policy_version.to_owned(),
        versions: CoreVersionManifest {
            input_snapshot_sha256: sha256_hex(b"snapshot-seed"),
            pipeline_version: pipeline_version.to_owned(),
            normalization_versions: vec!["normalization-1".to_owned()],
            chunking_version: "chunking-1".to_owned(),
            candidate_index_version: None,
            candidate_index_parameters: Vec::new(),
            encoder_artifact_id: "encoder-1".to_owned(),
            encoder_artifact_sha256: sha256_hex(b"encoder"),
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

fn candidate_deployment() -> runs::Deployment {
    let mut deployment = deployment();
    deployment.versions.candidate_index_version = Some("candidate-index-1".to_owned());
    deployment
}

fn parse_request(value: &Value) -> dto::RunCreateRequest {
    serde_json::from_value(value.clone()).expect("valid run create request DTO")
}

fn parse_review(value: Value) -> dto::PairReviewRequest {
    serde_json::from_value(value).expect("valid pair review request DTO")
}

fn review_request(
    disposition: &str,
    rationale: &str,
    evidence_ids: &[&str],
    definition_version: &str,
) -> dto::PairReviewRequest {
    parse_review(json!({
        "disposition": disposition,
        "rationale": rationale,
        "supporting_evidence_ids": evidence_ids,
        "definition_version": definition_version,
    }))
}

fn create_user(
    store: &mut Store,
    actor: Actor<'_>,
    username: &str,
    password: &str,
    role: &str,
) -> dto::User {
    let request: dto::UserCreateRequest = serde_json::from_value(json!({
        "username": username,
        "password": password,
        "role": role,
    }))
    .expect("valid user create request DTO");
    store
        .create_user(actor, request, "test-create-user")
        .expect("create account")
}

fn login(store: &mut Store, username: &str, password: &str) -> String {
    let request: dto::LoginRequest = serde_json::from_value(json!({
        "username": username,
        "password": password,
    }))
    .expect("valid login request DTO");
    store.login(request).expect("login account").access_token
}

fn assert_denied<T: std::fmt::Debug>(result: Result<T, foundation::Error>, expected: Rejection) {
    match result {
        Err(foundation::Error::Denied(actual)) => {
            assert_eq!(actual, expected, "unexpected denial code");
        }
        other => panic!("expected denial {expected:?}, got {other:?}"),
    }
}

fn expect_detection<T: std::fmt::Debug>(
    result: Result<T, foundation::Error>,
) -> dto::ErrorDetail {
    match result {
        Err(foundation::Error::Detection(detail)) => detail,
        other => panic!("expected Detection error, got {other:?}"),
    }
}

fn assert_detection_fields(
    detail: &dto::ErrorDetail,
    code: &str,
    stage: dto::DiagnosticStage,
    cause: dto::DiagnosticCause,
    invariant: Option<dto::DiagnosticInvariant>,
    retryable: bool,
    run_id: Option<&str>,
    pair_id: Option<&str>,
) {
    assert_eq!(detail.code.0, code);
    assert!(!detail.request_id.0.is_empty());
    assert!(detail.field_errors.is_none());
    let diagnostic = detail.diagnostic.as_ref().expect("diagnostic present");
    assert_eq!(diagnostic.stage, stage);
    assert_eq!(diagnostic.cause, cause);
    assert_eq!(diagnostic.invariant, invariant);
    assert_eq!(diagnostic.retryable, retryable);
    assert_eq!(diagnostic.run_id.as_deref(), run_id);
    assert_eq!(diagnostic.pair_id.as_deref(), pair_id);
}

fn assert_unexpected_detection<T: std::fmt::Debug>(
    result: Result<T, foundation::Error>,
    run_id: &str,
) -> dto::ErrorDetail {
    let detail = expect_detection(result);
    assert_detection_fields(
        &detail,
        "internal_error",
        dto::DiagnosticStage::Server,
        dto::DiagnosticCause::UnexpectedFailure,
        None,
        false,
        Some(run_id),
        None,
    );
    detail
}

fn assert_core_output_detection<T: std::fmt::Debug>(
    result: Result<T, foundation::Error>,
    run_id: &str,
    invariant: dto::DiagnosticInvariant,
    pair_id: Option<&str>,
) -> dto::ErrorDetail {
    let detail = expect_detection(result);
    assert_detection_fields(
        &detail,
        "core_output_invalid",
        dto::DiagnosticStage::CoreOutputValidation,
        dto::DiagnosticCause::CoreOutputInvariantFailed,
        Some(invariant),
        false,
        Some(run_id),
        pair_id,
    );
    detail
}

fn assert_evidence_verification_detection<T: std::fmt::Debug>(
    result: Result<T, foundation::Error>,
    run_id: &str,
    pair_id: &str,
) -> dto::ErrorDetail {
    let detail = expect_detection(result);
    assert_detection_fields(
        &detail,
        "internal_error",
        dto::DiagnosticStage::ResponseProjection,
        dto::DiagnosticCause::EvidenceVerificationFailed,
        None,
        false,
        Some(run_id),
        Some(pair_id),
    );
    detail
}

fn assert_corrupt_accepted_failure(
    store: &mut Store,
    token: &str,
    run_id: &str,
    failed_at: i64,
    at: i64,
) -> String {
    let detail = runs::get_run(store, token, run_id, "req-corrupt-get", at)
        .expect("corrupt accepted run detail readable");
    assert_eq!(detail.state, dto::RunState::Failed);
    assert!(detail.coverage.is_none());
    assert_eq!(
        detail.updated_at.0,
        runs::timestamp(failed_at).expect("failed timestamp")
    );
    let failure = detail.failure.as_ref().expect("persisted corrupt failure");
    assert_detection_fields(
        &failure.error,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::StorageCorrupt,
        None,
        false,
        Some(run_id),
        None,
    );
    assert_denied(
        results::get_run_coverage(store, token, run_id, "req-corrupt-cov", at),
        Rejection::RunNotReady,
    );
    failure.error.request_id.0.clone()
}

fn assert_corrupt_accepted_queue_row(
    database: &Path,
    run_id: &str,
    failed_at: i64,
    failure_request_id: &str,
) {
    let connection = rusqlite::Connection::open(database).expect("audit connection");
    let row: (Option<i64>, Option<i64>, String, String, String, String) = connection
        .query_row(
            "SELECT started_at, finished_at, failure_code, failure_stage, failure_cause, \
                    failure_request_id FROM queue_runs WHERE run_id = ?1",
            rusqlite::params![run_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .expect("corrupt accepted queue row");
    assert_eq!(row.0, None, "corrupt accepted job never started");
    assert_eq!(row.1, Some(failed_at));
    assert_eq!(row.2, "internal_error");
    assert_eq!(row.3, "persistence");
    assert_eq!(row.4, "storage_corrupt");
    assert_eq!(row.5, failure_request_id);
    let audited: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM audit \
             WHERE event = 'run_failed' \
               AND run_id = ?1 \
               AND request_id = ?2 \
               AND error_code = 'internal_error' \
               AND stage = 'persistence' \
               AND cause = 'storage_corrupt'",
            rusqlite::params![run_id, failure_request_id],
            |row| row.get(0),
        )
        .expect("count corrupt accepted failure audit rows");
    assert_eq!(audited, 1);
}

fn assert_failed_core_output_run(
    store: &mut Store,
    token: &str,
    run_id: &str,
    invariant: dto::DiagnosticInvariant,
    pair_id: Option<&str>,
    synchronous: &dto::ErrorDetail,
    at: i64,
) {
    let detail = runs::get_run(store, token, run_id, "req-failed-get", at)
        .expect("failed run detail readable");
    assert_eq!(detail.state, dto::RunState::Failed);
    assert!(detail.coverage.is_none());
    let failure = detail.failure.as_ref().expect("persisted failure");
    assert_eq!(failure.error.code.0, "core_output_invalid");
    assert_eq!(failure.error.message, "core output invalid");
    assert_detection_fields(
        &failure.error,
        "core_output_invalid",
        dto::DiagnosticStage::CoreOutputValidation,
        dto::DiagnosticCause::CoreOutputInvariantFailed,
        Some(invariant),
        false,
        Some(run_id),
        pair_id,
    );
    assert_eq!(failure.error.request_id, synchronous.request_id);
    assert_eq!(failure.error.diagnostic, synchronous.diagnostic);
    assert_denied(
        results::get_run_coverage(store, token, run_id, "req-failed-cov", at),
        Rejection::RunNotReady,
    );
}

struct RunFixture {
    prepared: PreparedRun,
    manifest: CoreRunManifest,
    handoff: PipelineHandoff,
}

impl RunFixture {
    fn prepare(request: &Value) -> Self {
        let deployment = deployment();
        Self::prepare_with(request, &deployment)
    }

    fn prepare_with(request: &Value, deployment: &runs::Deployment) -> Self {
        let dto_request = parse_request(request);
        let (prepared, manifest) =
            runs::prepare_with_manifest(&dto_request, deployment).expect("prepare run");
        let output = run_pipeline(&prepared, PipelineOptions::lexical_only(&manifest))
            .expect("real lexical-only pipeline");
        Self {
            prepared,
            manifest,
            handoff: output.handoff,
        }
    }
}

fn accept_run_with(
    store: &mut Store,
    token: &str,
    request: &Value,
    run_id: &str,
    deployment: runs::Deployment,
    at: i64,
) -> dto::RunAccepted {
    let accepted = runs::create_run(
        store,
        token,
        parse_request(request),
        deployment,
        "test-create-run",
        at,
    )
    .expect("create run");
    assert_eq!(accepted.run_id.0, run_id);
    assert_eq!(accepted.status, dto::RunAcceptedStatus::Accepted);
    accepted
}

fn accept_run(
    store: &mut Store,
    token: &str,
    request: &Value,
    run_id: &str,
    at: i64,
) -> dto::RunAccepted {
    accept_run_with(store, token, request, run_id, deployment(), at)
}

fn claim_expected(store: &mut Store, run_id: &str, at: i64) {
    let job = queue::claim_next(store, at)
        .expect("claim next run")
        .expect("queued job available");
    assert_eq!(job.run_id.as_str(), run_id);
}

fn complete_run(
    store: &mut Store,
    token: &str,
    request: &Value,
    run_id: &str,
    at_create: i64,
    at_claim: i64,
    at_commit: i64,
) -> RunFixture {
    let fixture = RunFixture::prepare(request);
    assert_eq!(
        fixture.manifest.versions.input_snapshot_sha256,
        fixture.handoff.input_snapshot_sha256
    );
    accept_run(store, token, request, run_id, at_create);
    claim_expected(store, run_id, at_claim);
    results::commit_results(
        store,
        run_id,
        &fixture.prepared,
        &fixture.handoff,
        at_commit,
    )
    .expect("commit results");
    fixture
}

fn core_pair<'a>(handoff: &'a PipelineHandoff, left: &str, right: &str) -> &'a CorePairRecord {
    handoff
        .pairs
        .iter()
        .find(|pair| pair.left_submission_id == left && pair.right_submission_id == right)
        .unwrap_or_else(|| panic!("core pair {left}-{right} exists"))
}

fn pair_id_for(handoff: &PipelineHandoff, left: &str, right: &str) -> String {
    core_pair(handoff, left, right).pair_id.clone()
}

fn evidence_ids(handoff: &PipelineHandoff, left: &str, right: &str) -> Vec<String> {
    core_pair(handoff, left, right)
        .evidence
        .iter()
        .map(|evidence| evidence.evidence_id.clone())
        .collect()
}

fn assert_verified_span(
    span: &dto::VerifiedEvidenceSpan,
    content: &[u8],
    provenance: dto::EvidenceProvenance,
    side: dto::EvidenceSide,
) {
    assert_eq!(span.side, side);
    assert_eq!(span.provenance, provenance);
    assert_eq!(span.file_id.0, "f1");
    assert_eq!(span.content_sha256.0, sha256_hex(content));
    assert!(span.start_byte < span.end_byte);
    let start = usize::try_from(span.start_byte).expect("start offset fits usize");
    let end = usize::try_from(span.end_byte).expect("end offset fits usize");
    assert!(end <= content.len(), "span must stay within immutable bytes");
    assert_eq!(span.byte_length, span.end_byte - span.start_byte);
    assert_eq!(span.excerpt_length, span.byte_length);

    let decoded = STANDARD
        .decode(span.excerpt_base64.as_bytes())
        .expect("excerpt must be canonical base64");
    assert_eq!(decoded.as_slice(), &content[start..end]);
    assert_eq!(span.excerpt_sha256.0, sha256_hex(&decoded));
    assert_eq!(span.location_status, dto::LocationStatus::Available);
    assert!(span.line_start.is_some());
    assert!(span.column_start.is_some());
    assert!(span.line_end.is_some());
    assert!(span.column_end.is_some());
    assert_eq!(span.view_id.0, "nfkc-casefold-whitespace");
    match provenance {
        dto::EvidenceProvenance::Chunk => {
            assert!(span.chunk_id.as_ref().is_some_and(|id| !id.0.is_empty()));
        }
        dto::EvidenceProvenance::ExactFile => {
            assert!(span.chunk_id.is_none());
        }
    }
}

fn list_query(
    view: dto::View,
    status: Option<dto::PairStatus>,
    submission_id: Option<&str>,
    page: u64,
    limit: u64,
) -> results::ListPairsQuery {
    results::ListPairsQuery {
        view,
        status,
        submission_id: submission_id.map(str::to_owned),
        page,
        limit,
    }
}

#[test]
fn ownership_is_concealed_and_orphaned_runs_stay_admin_only_after_username_reuse() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _admin = create_user(&mut store, Actor::Local, "admin", "admin-pass-1", "admin");
    let admin_token = login(&mut store, "admin", "admin-pass-1");
    let owner = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "owner",
        "owner-pass-1",
        "member",
    );
    let owner_id = owner.user_id.clone();
    let owner_token = login(&mut store, "owner", "owner-pass-1");
    let _other = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "other",
        "other-pass-1",
        "member",
    );
    let other_token = login(&mut store, "other", "other-pass-1");

    let request = small_request_json("run-owner-1");
    let fixture = complete_run(
        &mut store,
        &owner_token,
        &request,
        "run-owner-1",
        T0,
        T0 + 1_000,
        T0 + 2_000,
    );
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let evidence_ids = evidence_ids(&fixture.handoff, "a", "b");
    assert!(!evidence_ids.is_empty());

    // Owner reads run, coverage, pair list, and verified pair detail.
    assert_eq!(
        runs::get_run(&mut store, &owner_token, "run-owner-1", "req-get", T0 + 3_000)
            .expect("owner reads run")
            .state,
        dto::RunState::Completed
    );
    results::get_run_coverage(&mut store, &owner_token, "run-owner-1", "req-cov", T0 + 3_000)
        .expect("owner reads coverage");
    let page = results::list_run_pairs(
        &mut store,
        &owner_token,
        "run-owner-1",
        &results::ListPairsQuery::default(),
        "req-list",
        T0 + 3_000,
    )
    .expect("owner lists pairs");
    assert_eq!(page.total, 1);
    let detail = results::get_run_pair(
        &mut store,
        &owner_token,
        "run-owner-1",
        &pair_id,
        "req-pair",
        T0 + 3_000,
    )
    .expect("owner reads pair");
    assert_eq!(detail.evidence.len(), evidence_ids.len());

    // Another member gets the identical concealed not_found for every read and
    // review path, just like an absent run.
    assert_denied(
        runs::get_run(&mut store, &other_token, "run-owner-1", "req-other", T0 + 3_000),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_coverage(
            &mut store,
            &other_token,
            "run-owner-1",
            "req-other",
            T0 + 3_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &other_token,
            "run-owner-1",
            &results::ListPairsQuery::default(),
            "req-other",
            T0 + 3_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_pair(
            &mut store,
            &other_token,
            "run-owner-1",
            &pair_id,
            "req-other",
            T0 + 3_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &other_token,
            "run-owner-1",
            &pair_id,
            review_request(
                "uncertain",
                "unauthorized review",
                &[evidence_ids[0].as_str()],
                "homework-ontology/1",
            ),
            "req-other",
            T0 + 3_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        runs::get_run(&mut store, &owner_token, "missing-run", "req-get", T0 + 3_000),
        Rejection::NotFound,
    );

    // Administrator can read everything.
    assert_eq!(
        runs::get_run(&mut store, &admin_token, "run-owner-1", "req-admin", T0 + 3_000)
            .expect("admin reads run")
            .state,
        dto::RunState::Completed
    );
    results::get_run_coverage(&mut store, &admin_token, "run-owner-1", "req-admin", T0 + 3_000)
        .expect("admin reads coverage");
    assert_eq!(
        results::list_run_pairs(
            &mut store,
            &admin_token,
            "run-owner-1",
            &results::ListPairsQuery::default(),
            "req-admin",
            T0 + 3_000,
        )
        .expect("admin lists pairs")
        .total,
        1
    );
    results::get_run_pair(
        &mut store,
        &admin_token,
        "run-owner-1",
        &pair_id,
        "req-admin",
        T0 + 3_000,
    )
    .expect("admin reads pair");

    // Owner records one review before being physically deleted.
    let owner_review = reviews::create_pair_review(
        &mut store,
        &owner_token,
        "run-owner-1",
        &pair_id,
        review_request(
            "copying_positive",
            "owner review before deletion",
            &[evidence_ids[0].as_str()],
            "homework-ontology/1",
        ),
        "req-review",
        T0 + 3_000,
    )
    .expect("owner review");
    assert_eq!(owner_review.reviewer_id.0, owner_id);

    // Physical deletion removes the owner and invalidates its sessions, but the
    // run, pair, and review stay readable by administrators.
    store
        .delete_user(Actor::Bearer(&admin_token), &owner_id, "req-delete")
        .expect("delete owner");
    assert_denied(
        runs::get_run(&mut store, &owner_token, "run-owner-1", "req-old", T0 + 4_000),
        Rejection::Unauthenticated,
    );
    assert_denied(
        runs::get_run(&mut store, &other_token, "run-owner-1", "req-other", T0 + 4_000),
        Rejection::NotFound,
    );
    let orphan_detail = results::get_run_pair(
        &mut store,
        &admin_token,
        "run-owner-1",
        &pair_id,
        "req-admin",
        T0 + 4_000,
    )
    .expect("admin reads orphaned pair");
    assert_eq!(orphan_detail.reviews.len(), 1);
    assert_eq!(orphan_detail.reviews[0].review_id, owner_review.review_id);
    assert_eq!(orphan_detail.reviews[0].reviewer_id.0, owner_id);
    assert_eq!(orphan_detail.review_status, dto::ReviewStatus::Reviewed);
    assert_eq!(
        runs::get_run(&mut store, &admin_token, "run-owner-1", "req-admin", T0 + 4_000)
            .expect("admin reads orphaned run")
            .state,
        dto::RunState::Completed
    );
    results::get_run_coverage(&mut store, &admin_token, "run-owner-1", "req-admin", T0 + 4_000)
        .expect("admin reads orphaned coverage");
    assert_eq!(
        results::list_run_pairs(
            &mut store,
            &admin_token,
            "run-owner-1",
            &results::ListPairsQuery::default(),
            "req-admin",
            T0 + 4_000,
        )
        .expect("admin lists orphaned pairs")
        .total,
        1
    );

    // Reusing the deleted username creates a new account with no historic
    // ownership and no administrator access.
    let reused = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "owner",
        "reused-pass-1",
        "member",
    );
    assert_eq!(reused.username, "owner");
    assert_ne!(reused.user_id, owner_id);
    let reused_token = login(&mut store, "owner", "reused-pass-1");

    assert_denied(
        runs::get_run(
            &mut store,
            &reused_token,
            "run-owner-1",
            "req-reused",
            T0 + 5_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_coverage(
            &mut store,
            &reused_token,
            "run-owner-1",
            "req-reused",
            T0 + 5_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &reused_token,
            "run-owner-1",
            &results::ListPairsQuery::default(),
            "req-reused",
            T0 + 5_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_pair(
            &mut store,
            &reused_token,
            "run-owner-1",
            &pair_id,
            "req-reused",
            T0 + 5_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &reused_token,
            "run-owner-1",
            &pair_id,
            review_request(
                "uncertain",
                "reused member review",
                &[evidence_ids[0].as_str()],
                "homework-ontology/1",
            ),
            "req-reused",
            T0 + 5_000,
        ),
        Rejection::NotFound,
    );
    assert_eq!(
        runs::get_run(
            &mut store,
            &admin_token,
            "run-owner-1",
            "req-admin",
            T0 + 5_000
        )
        .expect("admin still reads orphaned run")
        .state,
        dto::RunState::Completed
    );
}

#[test]
fn create_run_reports_validation_duplicate_capacity_and_readiness_conflicts() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _admin = create_user(&mut store, Actor::Local, "admin", "admin-pass-1", "admin");
    let admin_token = login(&mut store, "admin", "admin-pass-1");
    let _owner = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "owner",
        "owner-pass-1",
        "member",
    );
    let token = login(&mut store, "owner", "owner-pass-1");

    // Request-level validation failures do not reserve the run identifier.
    let duplicate_submissions = request_json(
        "bad-run",
        json!([
            {
                "submission_id": "dup",
                "files": [valid_file_json("f1", "a.txt", b"first submission body")],
            },
            {
                "submission_id": "dup",
                "files": [valid_file_json("f1", "b.txt", b"second submission body")],
            },
        ]),
    );
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&duplicate_submissions),
            deployment(),
            "req-bad-1",
            T0,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        runs::get_run(&mut store, &token, "bad-run", "req-get", T0),
        Rejection::NotFound,
    );

    let mut duplicate_sources = small_request_json("bad-run");
    duplicate_sources["manifest"]["shared_sources"] = json!([
        {
            "registry_id": "src-1",
            "provenance": "starter_file",
            "files": [valid_file_json("s1", "tpl.txt", b"template one body")],
        },
        {
            "registry_id": "src-1",
            "provenance": "template",
            "files": [valid_file_json("s2", "tpl.txt", b"template two body")],
        },
    ]);
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&duplicate_sources),
            deployment(),
            "req-bad-2",
            T0,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        runs::get_run(&mut store, &token, "bad-run", "req-get", T0),
        Rejection::NotFound,
    );

    // The same identifier is accepted once the request is valid.
    let first_request = small_request_json("run-conflict-1");
    accept_run(&mut store, &token, &first_request, "run-conflict-1", T0);
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&first_request),
            deployment(),
            "req-duplicate",
            T0,
        ),
        Rejection::DuplicateRunId,
    );

    let pending = runs::get_run(&mut store, &token, "run-conflict-1", "req-get", T0 + 10)
        .expect("pending run detail");
    assert_eq!(pending.state, dto::RunState::Accepted);
    assert!(pending.coverage.is_none());
    assert!(pending.versions.replay_provenance.is_none());
    assert!(pending.failure.is_none());
    assert_eq!(pending.exclusions.total, 0);
    assert_eq!(pending.created_at.0, runs::timestamp(T0).unwrap());
    assert_eq!(
        pending.manifest.schema_version.0,
        deployment().schema_version
    );
    assert_eq!(
        pending.manifest.policy_version.0,
        deployment().policy_version
    );

    // Pending runs refuse every result operation with run_not_ready.
    assert_denied(
        results::get_run_coverage(&mut store, &token, "run-conflict-1", "req-cov", T0 + 10),
        Rejection::RunNotReady,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-conflict-1",
            &results::ListPairsQuery::default(),
            "req-list",
            T0 + 10,
        ),
        Rejection::RunNotReady,
    );
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            "run-conflict-1",
            "pair-pending",
            "req-pair",
            T0 + 10,
        ),
        Rejection::RunNotReady,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &token,
            "run-conflict-1",
            "pair-pending",
            review_request("uncertain", "pending run review", &[], "homework-ontology/1"),
            "req-review",
            T0 + 10,
        ),
        Rejection::RunNotReady,
    );

    // Fill the eight waiting-job queue.
    for index in 2..=8_i64 {
        let run_id = format!("run-conflict-{index}");
        let request = small_request_json(&run_id);
        accept_run(&mut store, &token, &request, &run_id, T0 + index);
    }
    let ninth_request = small_request_json("run-conflict-9");
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&ninth_request),
            deployment(),
            "req-full",
            T0 + 100,
        ),
        Rejection::QueueSaturated,
    );
    // Duplicate run_id wins over a full queue.
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&first_request),
            deployment(),
            "req-duplicate-full",
            T0 + 100,
        ),
        Rejection::DuplicateRunId,
    );

    // Claiming one run still leaves result operations unready until commit.
    let first_fixture = RunFixture::prepare(&first_request);
    claim_expected(&mut store, "run-conflict-1", T0 + 1_000);
    let running = runs::get_run(&mut store, &token, "run-conflict-1", "req-get", T0 + 1_010)
        .expect("running run detail");
    assert_eq!(running.state, dto::RunState::Running);
    assert!(running.coverage.is_none());
    assert_denied(
        results::get_run_coverage(&mut store, &token, "run-conflict-1", "req-cov", T0 + 1_010),
        Rejection::RunNotReady,
    );

    results::commit_results(
        &mut store,
        "run-conflict-1",
        &first_fixture.prepared,
        &first_fixture.handoff,
        T0 + 2_000,
    )
    .expect("commit results");
    let completed = runs::get_run(&mut store, &token, "run-conflict-1", "req-get", T0 + 2_010)
        .expect("completed run detail");
    assert_eq!(completed.state, dto::RunState::Completed);
    assert!(completed.coverage.is_some());
    assert_eq!(
        completed.created_at.0,
        runs::timestamp(T0).unwrap()
    );
    assert_eq!(
        completed.updated_at.0,
        runs::timestamp(T0 + 2_000).unwrap()
    );
    results::get_run_coverage(&mut store, &token, "run-conflict-1", "req-cov", T0 + 2_010)
        .expect("completed coverage");
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&first_request),
            deployment(),
            "req-duplicate-done",
            T0 + 2_010,
        ),
        Rejection::DuplicateRunId,
    );

    // A capacity rejection does not reserve the identifier; a completed run
    // frees one waiting slot.
    accept_run(&mut store, &token, &ninth_request, "run-conflict-9", T0 + 3_000);
    let tenth_request = small_request_json("run-conflict-10");
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            parse_request(&tenth_request),
            deployment(),
            "req-full-2",
            T0 + 3_000,
        ),
        Rejection::QueueSaturated,
    );

    // Committing an accepted-but-unclaimed run fails without changing state or
    // writing results.
    let second_request = small_request_json("run-conflict-2");
    let second_fixture = RunFixture::prepare(&second_request);
    assert_unexpected_detection(
        results::commit_results(
            &mut store,
            "run-conflict-2",
            &second_fixture.prepared,
            &second_fixture.handoff,
            T0 + 4_000,
        ),
        "run-conflict-2",
    );
    let still_pending = runs::get_run(&mut store, &token, "run-conflict-2", "req-get", T0 + 4_010)
        .expect("still accepted run detail");
    assert_eq!(still_pending.state, dto::RunState::Accepted);
    assert!(still_pending.coverage.is_none());
    assert_denied(
        results::get_run_coverage(&mut store, &token, "run-conflict-2", "req-cov", T0 + 4_010),
        Rejection::RunNotReady,
    );
}

fn sorted_pair_ids(
    handoff: &PipelineHandoff,
    predicate: impl Fn(&CorePairRecord) -> bool,
) -> Vec<String> {
    let mut ids: Vec<String> = handoff
        .pairs
        .iter()
        .filter(|pair| predicate(pair))
        .map(|pair| pair.pair_id.clone())
        .collect();
    ids.sort();
    ids
}

fn item_ids(page: &dto::PairPage) -> Vec<String> {
    page.items.iter().map(|item| item.pair_id.0.clone()).collect()
}

#[test]
fn lexical_results_expose_verified_evidence_coverage_filters_and_pagination() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let request = full_request_json("run-full-1");
    let fixture = complete_run(
        &mut store,
        &token,
        &request,
        "run-full-1",
        T0,
        T0 + 1_000,
        T0 + 2_000,
    );
    let handoff = &fixture.handoff;
    let (a, b, c) = full_bodies();

    // The real lexical pipeline produced the expected mix of pair outcomes.
    assert_eq!(handoff.coverage.mode, ComparisonMode::Exhaustive);
    assert_eq!(handoff.coverage.eligible_pairs, 10);
    assert_eq!(handoff.coverage.candidate_pairs, 10);
    assert_eq!(handoff.coverage.evaluated_pairs, 6);
    assert_eq!(handoff.coverage.partial_pairs, 3);
    assert_eq!(handoff.coverage.not_evaluated_pairs, 4);
    assert!(!handoff.coverage.complete);
    assert_eq!(core_pair(handoff, "a", "b").status, CorePairStatus::Partial);
    assert_eq!(core_pair(handoff, "a", "c").status, CorePairStatus::Partial);
    assert_eq!(core_pair(handoff, "a", "d").status, CorePairStatus::Partial);
    assert_eq!(core_pair(handoff, "b", "c").status, CorePairStatus::Evaluated);
    assert_eq!(core_pair(handoff, "b", "d").status, CorePairStatus::Evaluated);
    assert_eq!(core_pair(handoff, "c", "d").status, CorePairStatus::Evaluated);
    assert_eq!(
        core_pair(handoff, "a", "e").status,
        CorePairStatus::NotEvaluated
    );

    let run_detail = runs::get_run(&mut store, &token, "run-full-1", "req-get", T0 + 3_000)
        .expect("run detail");
    assert_eq!(run_detail.run_id.0, "run-full-1");
    assert_eq!(run_detail.state, dto::RunState::Completed);
    assert_eq!(run_detail.created_at.0, runs::timestamp(T0).unwrap());
    assert_eq!(run_detail.updated_at.0, runs::timestamp(T0 + 2_000).unwrap());
    assert!(run_detail.failure.is_none());
    assert_eq!(run_detail.manifest.schema_version.0, "schema-1");
    assert_eq!(run_detail.manifest.policy_version.0, "policy-1");
    assert_eq!(run_detail.manifest.run_id.0, "run-full-1");
    assert_eq!(run_detail.manifest.mode, dto::Mode::Exhaustive);
    assert!(run_detail.manifest.candidate_policy.is_none());
    assert!(run_detail.manifest.languages.is_none());
    assert!(run_detail.manifest.shared_sources.is_none());

    assert_eq!(run_detail.exclusions.total, 2);
    assert_eq!(run_detail.exclusions.items.len(), 2);
    for (entry, (owner_id, file_id)) in run_detail
        .exclusions
        .items
        .iter()
        .zip([("a", "bad"), ("e", "bad")])
    {
        assert_eq!(entry.owner_kind, dto::ExclusionOwnerKind::Submission);
        assert_eq!(entry.owner_id.0, owner_id);
        assert_eq!(entry.file_id.as_ref().map(|id| id.0.as_str()), Some(file_id));
        assert_eq!(
            entry.path.as_ref().map(|path| path.0.as_str()),
            Some("bad.txt")
        );
        assert_eq!(entry.reason, dto::ExclusionReason::InvalidContent);
        assert_eq!(entry.code.0, "hash_mismatch");
    }

    let coverage = run_detail
        .coverage
        .clone()
        .expect("completed run carries coverage");
    assert_eq!(coverage.mode, dto::Mode::Exhaustive);
    assert!(!coverage.coverage_complete);
    assert!(coverage.incomplete_coverage);
    assert_eq!(coverage.eligible_pairs, 10);
    assert_eq!(coverage.candidate_pairs, 10);
    assert_eq!(coverage.evaluated_pairs, 6);
    assert_eq!(coverage.partial_pairs, 3);
    assert_eq!(coverage.not_evaluated_pairs, 4);
    assert_eq!(coverage.not_evaluated_by_reason.blocking, 0);
    assert_eq!(coverage.not_evaluated_by_reason.budget, 0);
    assert_eq!(coverage.not_evaluated_by_reason.invalid_content, 4);
    assert_eq!(coverage.not_evaluated_by_reason.excluded_scope, 0);
    assert_eq!(coverage.not_evaluated_by_reason.unsupported_media, 0);
    assert_eq!(coverage.not_evaluated_by_reason.other, 0);
    assert_eq!(coverage.inclusion.rule_version.0, "policy-1");
    assert_eq!(
        coverage.inclusion.rules,
        vec![handoff.coverage.inclusion_rules.clone()]
    );
    let inclusion = serde_json::to_value(&coverage.inclusion).expect("inclusion JSON");
    assert_eq!(
        inclusion["enumeration"]["endpoint"],
        "/api/v1/runs/{run_id}/pairs"
    );
    assert_eq!(inclusion["enumeration"]["query"]["status"], "not_evaluated");
    assert_eq!(
        coverage.candidate_recall.status,
        dto::CandidateRecallStatus::Estimated
    );
    assert!(coverage.candidate_recall.method_version.is_none());
    assert!(coverage.candidate_recall.blind_spots.is_none());
    let estimate = coverage
        .candidate_recall
        .estimate
        .as_ref()
        .expect("recall estimate");
    assert!((estimate.0 - 1.0).abs() < 1e-12);
    let interval = coverage
        .candidate_recall
        .uncertainty
        .as_ref()
        .expect("recall uncertainty");
    assert!((interval.lower.0 - 1.0).abs() < 1e-12);
    assert!((interval.upper.0 - 1.0).abs() < 1e-12);
    assert!((interval.level - 1.0).abs() < 1e-12);
    assert!(coverage.approximate_index.is_none());
    assert_eq!(
        results::get_run_coverage(&mut store, &token, "run-full-1", "req-cov", T0 + 3_000)
            .expect("coverage service"),
        coverage
    );

    assert_eq!(
        run_detail.versions.input_snapshot_sha256.0,
        handoff.input_snapshot_sha256
    );
    assert_eq!(run_detail.versions.pipeline_version.0, "pipeline-1");
    assert_eq!(run_detail.versions.handoff_version.0, "handoff-1");
    let replay = run_detail
        .versions
        .replay_provenance
        .as_ref()
        .expect("completed versions carry replay provenance");
    assert_eq!(replay.replay_provenance_sha256.0.len(), 64);
    assert_eq!(replay.context.sha256.0.len(), 64);
    assert!(replay.artifacts.is_empty());

    // Partial chunk evidence preserves Core order and verifies against the
    // immutable submitted bytes.
    let ab_core = core_pair(handoff, "a", "b");
    assert!(!ab_core.evidence.is_empty());
    let ab_id = ab_core.pair_id.clone();
    let ab = results::get_run_pair(&mut store, &token, "run-full-1", &ab_id, "req-pair", T0 + 3_000)
        .expect("partial pair detail");
    assert_eq!(ab.pair_id.0, ab_id);
    assert_eq!(ab.left_submission_id.0, "a");
    assert_eq!(ab.right_submission_id.0, "b");
    assert_eq!(ab.mode, dto::Mode::Exhaustive);
    assert_eq!(ab.status, dto::PairStatus::Partial);
    assert_eq!(ab.reason_codes, vec![dto::ReasonCode::InvalidContent]);
    let ab_similarity = ab.raw_similarity.as_ref().expect("partial raw similarity");
    assert!(ab_similarity.localized_strength.0 > 0.0);
    assert!(ab.cohort_relative.is_some());
    assert!(ab.calibrated_risk.is_none());
    assert!(ab.alternative_explanations.is_empty());
    assert!(!ab.fully_explained);
    assert_eq!(ab.evidence_count as usize, ab_core.evidence.len());
    assert_eq!(ab.evidence_count as usize, ab.evidence.len());
    assert!(ab.reviews.is_empty());
    assert_eq!(ab.review_status, dto::ReviewStatus::Unreviewed);
    assert_eq!(
        ab.versions.input_snapshot_sha256.0,
        handoff.input_snapshot_sha256
    );
    let expected_ab_evidence: Vec<&str> = ab_core
        .evidence
        .iter()
        .map(|evidence| evidence.evidence_id.as_str())
        .collect();
    let actual_ab_evidence: Vec<&str> = ab
        .evidence
        .iter()
        .map(|evidence| evidence.evidence_id.0.as_str())
        .collect();
    assert_eq!(actual_ab_evidence, expected_ab_evidence);
    let mut saw_shared_passage = false;
    for evidence in &ab.evidence {
        assert_verified_span(
            &evidence.left,
            a.as_bytes(),
            dto::EvidenceProvenance::Chunk,
            dto::EvidenceSide::Left,
        );
        assert_verified_span(
            &evidence.right,
            b.as_bytes(),
            dto::EvidenceProvenance::Chunk,
            dto::EvidenceSide::Right,
        );
        assert!(evidence.annotations.is_empty());
        let left = STANDARD
            .decode(evidence.left.excerpt_base64.as_bytes())
            .expect("left excerpt base64");
        let right = STANDARD
            .decode(evidence.right.excerpt_base64.as_bytes())
            .expect("right excerpt base64");
        assert_eq!(left, right);
        saw_shared_passage |= left == SHARED_PASSAGE.as_bytes();
    }
    assert!(
        saw_shared_passage,
        "chunk evidence must include the shared passage"
    );

    // Exact-file evidence covers the complete immutable file bytes.
    let cd_core = core_pair(handoff, "c", "d");
    assert_eq!(cd_core.status, CorePairStatus::Evaluated);
    let cd_id = cd_core.pair_id.clone();
    let cd = results::get_run_pair(&mut store, &token, "run-full-1", &cd_id, "req-pair", T0 + 3_000)
        .expect("exact pair detail");
    assert_eq!(cd.status, dto::PairStatus::Evaluated);
    assert!(cd.reason_codes.is_empty());
    let cd_similarity = cd.raw_similarity.as_ref().expect("exact raw similarity");
    assert!((cd_similarity.localized_strength.0 - 1.0).abs() < 1e-12);
    assert_eq!(
        cd_similarity.matched_coverage_left.as_ref().map(|unit| unit.0),
        Some(1.0)
    );
    assert_eq!(
        cd_similarity.matched_coverage_right.as_ref().map(|unit| unit.0),
        Some(1.0)
    );
    assert!(cd.calibrated_risk.is_none());
    assert!(cd.alternative_explanations.is_empty());
    assert!(!cd.fully_explained);
    assert_eq!(cd.evidence_count as usize, cd_core.evidence.len());
    assert!(!cd.evidence.is_empty());
    for evidence in &cd.evidence {
        assert_verified_span(
            &evidence.left,
            c.as_bytes(),
            dto::EvidenceProvenance::ExactFile,
            dto::EvidenceSide::Left,
        );
        assert_verified_span(
            &evidence.right,
            c.as_bytes(),
            dto::EvidenceProvenance::ExactFile,
            dto::EvidenceSide::Right,
        );
        assert_eq!(evidence.left.start_byte, 0);
        assert_eq!(evidence.left.end_byte, c.len() as u64);
        assert_eq!(evidence.right.start_byte, 0);
        assert_eq!(evidence.right.end_byte, c.len() as u64);
        assert_eq!(evidence.left.line_start, Some(1));
        assert_eq!(evidence.left.column_start, Some(1));
        assert!(evidence.annotations.is_empty());
    }

    // Not-evaluated pairs carry no fabricated similarity, risk, or evidence.
    let ae_id = pair_id_for(handoff, "a", "e");
    let ae = results::get_run_pair(&mut store, &token, "run-full-1", &ae_id, "req-pair", T0 + 3_000)
        .expect("not-evaluated pair detail");
    assert_eq!(ae.status, dto::PairStatus::NotEvaluated);
    assert_eq!(ae.reason_codes, vec![dto::ReasonCode::InvalidContent]);
    assert!(ae.raw_similarity.is_none());
    assert!(ae.cohort_relative.is_none());
    assert!(ae.calibrated_risk.is_none());
    assert!(ae.alternative_explanations.is_empty());
    assert!(!ae.fully_explained);
    assert_eq!(ae.evidence_count, 0);
    assert!(ae.evidence.is_empty());
    assert!(ae.reviews.is_empty());
    assert_eq!(ae.review_status, dto::ReviewStatus::Unreviewed);
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            "run-full-1",
            "missing-pair",
            "req-pair",
            T0 + 3_000,
        ),
        Rejection::NotFound,
    );

    // Stable pair_id ordering, filters, and pagination over all ten pairs.
    let all_ids = sorted_pair_ids(handoff, |_| true);
    assert_eq!(all_ids.len(), 10);
    let first_page = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &results::ListPairsQuery::default(),
        "req-list",
        T0 + 3_000,
    )
    .expect("default pair page");
    assert_eq!(first_page.page, 1);
    assert_eq!(first_page.limit, 50);
    assert_eq!(first_page.total, 10);
    assert_eq!(first_page.view, dto::View::All);
    assert_eq!(first_page.ordering.by, dto::PairOrderingBy::PairId);
    assert_eq!(
        first_page.ordering.tie_breaker,
        dto::PairOrderingTieBreaker::PairId
    );
    assert_eq!(item_ids(&first_page), all_ids);
    assert!(
        first_page
            .coverage_caveats
            .contains(&"coverage_incomplete".to_owned())
    );
    assert!(
        first_page
            .coverage_caveats
            .contains(&"partial_pairs_present".to_owned())
    );
    assert!(
        first_page
            .coverage_caveats
            .contains(&"not_evaluated_pairs_present".to_owned())
    );
    for item in &first_page.items {
        let core = handoff
            .pairs
            .iter()
            .find(|pair| pair.pair_id == item.pair_id.0)
            .expect("listed pair exists in Core handoff");
        assert_eq!(item.evidence_count as usize, core.evidence.len());
        assert_eq!(item.review_status, dto::ReviewStatus::Unreviewed);
        assert_eq!(
            item.versions.input_snapshot_sha256.0,
            handoff.input_snapshot_sha256
        );
    }

    let p1 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::All, None, None, 1, 4),
        "req-list",
        T0 + 3_000,
    )
    .expect("page 1");
    assert_eq!(p1.page, 1);
    assert_eq!(p1.limit, 4);
    assert_eq!(p1.total, 10);
    assert_eq!(item_ids(&p1), all_ids[0..4].to_vec());
    let p2 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::All, None, None, 2, 4),
        "req-list",
        T0 + 3_000,
    )
    .expect("page 2");
    assert_eq!(item_ids(&p2), all_ids[4..8].to_vec());
    let p3 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::All, None, None, 3, 4),
        "req-list",
        T0 + 3_000,
    )
    .expect("page 3");
    assert_eq!(p3.total, 10);
    assert_eq!(item_ids(&p3), all_ids[8..10].to_vec());
    let p4 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::All, None, None, 4, 4),
        "req-list",
        T0 + 3_000,
    )
    .expect("page beyond last");
    assert_eq!(p4.page, 4);
    assert_eq!(p4.limit, 4);
    assert_eq!(p4.total, 10);
    assert!(p4.items.is_empty());

    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-full-1",
            &list_query(dto::View::All, None, None, 0, 50),
            "req-list",
            T0 + 3_000,
        ),
        Rejection::MalformedRequest,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-full-1",
            &list_query(dto::View::All, None, None, 1, 0),
            "req-list",
            T0 + 3_000,
        ),
        Rejection::MalformedRequest,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-full-1",
            &list_query(dto::View::All, None, None, 1, 201),
            "req-list",
            T0 + 3_000,
        ),
        Rejection::MalformedRequest,
    );

    for (status, core_status) in [
        (dto::PairStatus::Evaluated, CorePairStatus::Evaluated),
        (dto::PairStatus::Partial, CorePairStatus::Partial),
        (dto::PairStatus::NotEvaluated, CorePairStatus::NotEvaluated),
    ] {
        let expected = sorted_pair_ids(handoff, |pair| pair.status == core_status);
        let page = results::list_run_pairs(
            &mut store,
            &token,
            "run-full-1",
            &list_query(dto::View::All, Some(status), None, 1, 50),
            "req-list",
            T0 + 3_000,
        )
        .expect("status-filtered page");
        assert_eq!(page.total, expected.len() as u64);
        assert_eq!(item_ids(&page), expected);
        for item in &page.items {
            assert_eq!(item.status, status);
            if status == dto::PairStatus::NotEvaluated {
                assert!(item.raw_similarity.is_none());
                assert!(item.cohort_relative.is_none());
                assert!(item.calibrated_risk.is_none());
                assert_eq!(item.evidence_count, 0);
                assert!(!item.fully_explained);
            }
        }
    }

    for submission in ["a", "b", "c", "d", "e"] {
        let expected = sorted_pair_ids(handoff, |pair| {
            pair.left_submission_id == submission || pair.right_submission_id == submission
        });
        assert_eq!(expected.len(), 4);
        let page = results::list_run_pairs(
            &mut store,
            &token,
            "run-full-1",
            &list_query(dto::View::All, None, Some(submission), 1, 50),
            "req-list",
            T0 + 3_000,
        )
        .expect("submission-filtered page");
        assert_eq!(page.total, expected.len() as u64);
        assert_eq!(item_ids(&page), expected);
        for item in &page.items {
            assert!(
                item.left_submission_id.0 == submission
                    || item.right_submission_id.0 == submission
            );
        }
    }
    let unknown_submission = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::All, None, Some("missing"), 1, 50),
        "req-list",
        T0 + 3_000,
    )
    .expect("unknown submission filter");
    assert_eq!(unknown_submission.total, 0);
    assert!(unknown_submission.items.is_empty());

    let combined = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(
            dto::View::All,
            Some(dto::PairStatus::NotEvaluated),
            Some("a"),
            1,
            50,
        ),
        "req-list",
        T0 + 3_000,
    )
    .expect("combined filter");
    let expected_combined = sorted_pair_ids(handoff, |pair| {
        pair.status == CorePairStatus::NotEvaluated
            && (pair.left_submission_id == "a" || pair.right_submission_id == "a")
    });
    assert_eq!(expected_combined.len(), 1);
    assert_eq!(combined.total, 1);
    assert_eq!(item_ids(&combined), expected_combined);

    // The review queue excludes not_evaluated and fully_explained pairs and
    // follows Core's frozen rank order with pair_id tie-break.
    let mut queue_pairs: Vec<&CorePairRecord> = handoff
        .pairs
        .iter()
        .filter(|pair| {
            matches!(pair.status, CorePairStatus::Evaluated | CorePairStatus::Partial)
                && pair.explanation_status != homework_core::ExplanationStatus::FullyExplained
        })
        .collect();
    queue_pairs.sort_by(|left, right| {
        left.rank
            .cmp(&right.rank)
            .then_with(|| left.pair_id.cmp(&right.pair_id))
    });
    let queue_ids: Vec<String> = queue_pairs.iter().map(|pair| pair.pair_id.clone()).collect();
    assert_eq!(queue_ids.len(), 6);
    let queue_page = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::ReviewQueue, None, None, 1, 50),
        "req-list",
        T0 + 3_000,
    )
    .expect("review queue page");
    assert_eq!(queue_page.view, dto::View::ReviewQueue);
    assert_eq!(
        queue_page.ordering.by,
        dto::PairOrderingBy::ReviewPriority
    );
    assert_eq!(
        queue_page.ordering.tie_breaker,
        dto::PairOrderingTieBreaker::PairId
    );
    assert_eq!(queue_page.total, 6);
    assert_eq!(item_ids(&queue_page), queue_ids);
    for item in &queue_page.items {
        assert!(matches!(
            item.status,
            dto::PairStatus::Evaluated | dto::PairStatus::Partial
        ));
        assert!(!item.fully_explained);
    }
    assert!(
        queue_page
            .coverage_caveats
            .contains(&"coverage_incomplete".to_owned())
    );
    let queue_p1 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::ReviewQueue, None, None, 1, 2),
        "req-list",
        T0 + 3_000,
    )
    .expect("queue page 1");
    assert_eq!(item_ids(&queue_p1), queue_ids[0..2].to_vec());
    let queue_p2 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::ReviewQueue, None, None, 2, 2),
        "req-list",
        T0 + 3_000,
    )
    .expect("queue page 2");
    assert_eq!(item_ids(&queue_p2), queue_ids[2..4].to_vec());
    let queue_p3 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::ReviewQueue, None, None, 3, 2),
        "req-list",
        T0 + 3_000,
    )
    .expect("queue page 3");
    assert_eq!(queue_p3.total, 6);
    assert_eq!(item_ids(&queue_p3), queue_ids[4..6].to_vec());
    let queue_p4 = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(dto::View::ReviewQueue, None, None, 4, 2),
        "req-list",
        T0 + 3_000,
    )
    .expect("queue beyond last");
    assert_eq!(queue_p4.total, 6);
    assert!(queue_p4.items.is_empty());
    let queue_not_evaluated = results::list_run_pairs(
        &mut store,
        &token,
        "run-full-1",
        &list_query(
            dto::View::ReviewQueue,
            Some(dto::PairStatus::NotEvaluated),
            None,
            1,
            50,
        ),
        "req-list",
        T0 + 3_000,
    )
    .expect("queue with not_evaluated filter");
    assert_eq!(queue_not_evaluated.total, 0);
    assert!(queue_not_evaluated.items.is_empty());
}

#[test]
fn invalid_handoff_marks_run_failed_without_partial_results() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let request = small_request_json("run-invalid-1");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-invalid-1", T0);
    assert_unexpected_detection(
        results::commit_results(
            &mut store,
            "run-invalid-1",
            &fixture.prepared,
            &fixture.handoff,
            T0 + 500,
        ),
        "run-invalid-1",
    );
    let accepted = runs::get_run(&mut store, &token, "run-invalid-1", "req-get", T0 + 510)
        .expect("accepted run remains readable");
    assert_eq!(accepted.state, dto::RunState::Accepted);
    assert!(accepted.coverage.is_none());
    assert!(accepted.failure.is_none());

    claim_expected(&mut store, "run-invalid-1", T0 + 1_000);

    // Tampered Core pair identity fails validation and persists a redacted
    // failed run with no result rows. The tampered identifier is not a known
    // canonical pair and must not leak into the diagnostic.
    let mut tampered_pairs = fixture.handoff.clone();
    tampered_pairs.pairs[0].pair_id = "tampered-pair-id".to_owned();
    let pair_failure = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-invalid-1",
            &fixture.prepared,
            &tampered_pairs,
            T0 + 2_000,
        ),
        "run-invalid-1",
        dto::DiagnosticInvariant::PairIdentity,
        None,
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-invalid-1",
        dto::DiagnosticInvariant::PairIdentity,
        None,
        &pair_failure,
        T0 + 2_100,
    );
    let failed = runs::get_run(&mut store, &token, "run-invalid-1", "req-get", T0 + 2_150)
        .expect("failed run detail");
    assert_eq!(failed.state, dto::RunState::Failed);
    assert!(failed.coverage.is_none());
    let failure = failed.failure.as_ref().expect("persisted failure");
    assert_eq!(failure.error.code.0, "core_output_invalid");
    assert_eq!(failure.error.message, "core output invalid");
    assert!(!failure.error.request_id.0.is_empty());
    assert!(failure.error.field_errors.is_none());
    assert_ne!(
        failure
            .error
            .diagnostic
            .as_ref()
            .and_then(|diagnostic| diagnostic.pair_id.as_deref()),
        Some("tampered-pair-id")
    );

    assert_denied(
        results::get_run_coverage(&mut store, &token, "run-invalid-1", "req-cov", T0 + 2_100),
        Rejection::RunNotReady,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-invalid-1",
            &results::ListPairsQuery::default(),
            "req-list",
            T0 + 2_100,
        ),
        Rejection::RunNotReady,
    );
    let original_pair_id = fixture.handoff.pairs[0].pair_id.clone();
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            "run-invalid-1",
            &original_pair_id,
            "req-pair",
            T0 + 2_100,
        ),
        Rejection::RunNotReady,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &token,
            "run-invalid-1",
            &original_pair_id,
            review_request(
                "uncertain",
                "failed run review",
                &[],
                "homework-ontology/1",
            ),
            "req-review",
            T0 + 2_100,
        ),
        Rejection::RunNotReady,
    );

    // A later valid commit cannot revive the failed run.
    assert_unexpected_detection(
        results::commit_results(
            &mut store,
            "run-invalid-1",
            &fixture.prepared,
            &fixture.handoff,
            T0 + 2_200,
        ),
        "run-invalid-1",
    );
    assert_eq!(
        runs::get_run(&mut store, &token, "run-invalid-1", "req-get", T0 + 2_300)
            .expect("failed run still readable")
            .state,
        dto::RunState::Failed
    );
    assert_denied(
        results::get_run_coverage(&mut store, &token, "run-invalid-1", "req-cov", T0 + 2_300),
        Rejection::RunNotReady,
    );

    // Tampered evidence excerpt hash fails the same atomic path.
    let request2 = small_request_json("run-invalid-2");
    let fixture2 = RunFixture::prepare(&request2);
    accept_run(&mut store, &token, &request2, "run-invalid-2", T0 + 3_000);
    claim_expected(&mut store, "run-invalid-2", T0 + 3_100);
    let mut tampered_evidence = fixture2.handoff.clone();
    let pair_index = tampered_evidence
        .pairs
        .iter()
        .position(|pair| !pair.evidence.is_empty())
        .expect("lexical pair carries evidence");
    tampered_evidence.pairs[pair_index].evidence[0]
        .left
        .excerpt_sha256 = "0".repeat(64);
    let evidence_pair_id = pair_id_for(&fixture2.handoff, "a", "b");
    let evidence_failure = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-invalid-2",
            &fixture2.prepared,
            &tampered_evidence,
            T0 + 4_000,
        ),
        "run-invalid-2",
        dto::DiagnosticInvariant::EvidenceHashMismatch,
        Some(evidence_pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-invalid-2",
        dto::DiagnosticInvariant::EvidenceHashMismatch,
        Some(evidence_pair_id.as_str()),
        &evidence_failure,
        T0 + 4_100,
    );
    let failed2 = runs::get_run(&mut store, &token, "run-invalid-2", "req-get", T0 + 4_200)
        .expect("failed evidence run detail");
    assert_eq!(failed2.state, dto::RunState::Failed);
    assert!(failed2.coverage.is_none());

    // A handoff for a different stored input identity fails validation.
    let request3 = small_request_json("run-invalid-3");
    accept_run(&mut store, &token, &request3, "run-invalid-3", T0 + 5_000);
    claim_expected(&mut store, "run-invalid-3", T0 + 5_100);
    let other_fixture = RunFixture::prepare(&small_request_json("run-other-1"));
    let identity_failure = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-invalid-3",
            &other_fixture.prepared,
            &other_fixture.handoff,
            T0 + 6_000,
        ),
        "run-invalid-3",
        dto::DiagnosticInvariant::PayloadInvariantInvalid,
        None,
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-invalid-3",
        dto::DiagnosticInvariant::PayloadInvariantInvalid,
        None,
        &identity_failure,
        T0 + 6_100,
    );
    let failed3 = runs::get_run(&mut store, &token, "run-invalid-3", "req-get", T0 + 6_200)
        .expect("failed identity run detail");
    assert_eq!(failed3.state, dto::RunState::Failed);

    // The same store still accepts and completes a fresh valid run.
    let request4 = small_request_json("run-invalid-4");
    let _fixture4 = complete_run(
        &mut store,
        &token,
        &request4,
        "run-invalid-4",
        T0 + 7_000,
        T0 + 7_100,
        T0 + 7_200,
    );
    let ok = runs::get_run(&mut store, &token, "run-invalid-4", "req-get", T0 + 7_300)
        .expect("fresh valid run detail");
    assert_eq!(ok.state, dto::RunState::Completed);
    assert!(ok.coverage.is_some());
    results::get_run_coverage(&mut store, &token, "run-invalid-4", "req-cov", T0 + 7_300)
        .expect("fresh valid run coverage");
}

#[test]
fn review_history_is_chronological_validated_and_visible_in_detail_and_lists() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let admin = create_user(&mut store, Actor::Local, "admin", "admin-pass-1", "admin");
    let admin_token = login(&mut store, "admin", "admin-pass-1");
    let owner = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "owner",
        "owner-pass-1",
        "member",
    );
    let owner_id = owner.user_id.clone();
    let owner_token = login(&mut store, "owner", "owner-pass-1");
    let _other = create_user(
        &mut store,
        Actor::Bearer(&admin_token),
        "other",
        "other-pass-1",
        "member",
    );
    let other_token = login(&mut store, "other", "other-pass-1");

    let request = reviewable_request_json("run-review-1");
    let fixture = complete_run(
        &mut store,
        &owner_token,
        &request,
        "run-review-1",
        T0,
        T0 + 1_000,
        T0 + 2_000,
    );
    let handoff = &fixture.handoff;
    assert!(handoff.coverage.complete);
    let bc_id = pair_id_for(handoff, "b", "c");
    let ab_id = pair_id_for(handoff, "a", "b");
    assert_ne!(ab_id, bc_id);
    let bc_evidence = evidence_ids(handoff, "b", "c");
    assert!(!bc_evidence.is_empty());
    let ab_evidence = evidence_ids(handoff, "a", "b");
    assert!(!ab_evidence.is_empty());

    // The review queue reflects Core's fully-explained classification and rank
    // order even before any review is recorded.
    let mut expected_queue: Vec<&CorePairRecord> = handoff
        .pairs
        .iter()
        .filter(|pair| {
            matches!(pair.status, CorePairStatus::Evaluated | CorePairStatus::Partial)
                && pair.explanation_status != homework_core::ExplanationStatus::FullyExplained
        })
        .collect();
    expected_queue.sort_by(|left, right| {
        left.rank
            .cmp(&right.rank)
            .then_with(|| left.pair_id.cmp(&right.pair_id))
    });
    let expected_queue_ids: Vec<String> = expected_queue
        .iter()
        .map(|pair| pair.pair_id.clone())
        .collect();
    let queue_page = results::list_run_pairs(
        &mut store,
        &owner_token,
        "run-review-1",
        &list_query(dto::View::ReviewQueue, None, None, 1, 50),
        "req-list",
        T0 + 2_500,
    )
    .expect("reviewable queue page");
    assert_eq!(queue_page.total, expected_queue_ids.len() as u64);
    assert_eq!(item_ids(&queue_page), expected_queue_ids);
    assert!(
        queue_page
            .items
            .iter()
            .all(|item| !item.fully_explained && item.review_status == dto::ReviewStatus::Unreviewed)
    );

    let review1 = reviews::create_pair_review(
        &mut store,
        &owner_token,
        "run-review-1",
        &bc_id,
        review_request(
            "copying_positive",
            "identical submitted files",
            &[bc_evidence[0].as_str()],
            "homework-ontology/1",
        ),
        "req-review-1",
        T0 + 3_000,
    )
    .expect("owner review");
    assert!(!review1.review_id.0.is_empty());
    assert_eq!(review1.run_id.0, "run-review-1");
    assert_eq!(review1.pair_id.0, bc_id);
    assert_eq!(review1.disposition, dto::Disposition::CopyingPositive);
    assert_eq!(review1.rationale, "identical submitted files");
    assert_eq!(review1.supporting_evidence_ids.len(), 1);
    assert_eq!(review1.supporting_evidence_ids[0].0, bc_evidence[0]);
    assert_eq!(review1.definition_version.0, "homework-ontology/1");
    assert_eq!(review1.reviewer_id.0, owner_id);
    assert_eq!(review1.reviewed_at.0, runs::timestamp(T0 + 3_000).unwrap());
    assert!(review1.advisory_only);

    let review2 = reviews::create_pair_review(
        &mut store,
        &admin_token,
        "run-review-1",
        &bc_id,
        review_request(
            "shared_source_negative",
            "administrator follow-up",
            &[bc_evidence[0].as_str()],
            "homework-ontology/1",
        ),
        "req-review-2",
        T0 + 4_000,
    )
    .expect("admin review");
    assert_eq!(review2.reviewer_id.0, admin.user_id);
    assert_eq!(
        review2.disposition,
        dto::Disposition::SharedSourceNegative
    );
    assert_eq!(review2.reviewed_at.0, runs::timestamp(T0 + 4_000).unwrap());

    let review3 = reviews::create_pair_review(
        &mut store,
        &owner_token,
        "run-review-1",
        &bc_id,
        review_request("uncertain", "earlier note", &[], "homework-ontology/1"),
        "req-review-3",
        T0 + 2_500,
    )
    .expect("earlier review");
    assert_eq!(review3.reviewed_at.0, runs::timestamp(T0 + 2_500).unwrap());
    assert_ne!(review1.review_id, review2.review_id);
    assert_ne!(review1.review_id, review3.review_id);
    assert_ne!(review2.review_id, review3.review_id);

    let detail =
        results::get_run_pair(&mut store, &owner_token, "run-review-1", &bc_id, "req-pair", T0 + 5_000)
            .expect("reviewed pair detail");
    assert_eq!(detail.review_status, dto::ReviewStatus::Reviewed);
    let ordered_ids: Vec<&str> = detail
        .reviews
        .iter()
        .map(|review| review.review_id.0.as_str())
        .collect();
    assert_eq!(
        ordered_ids,
        vec![
            review3.review_id.0.as_str(),
            review1.review_id.0.as_str(),
            review2.review_id.0.as_str(),
        ]
    );
    assert_eq!(detail.reviews[0].disposition, dto::Disposition::Uncertain);
    assert_eq!(detail.reviews[1].reviewer_id.0, owner_id);
    assert_eq!(detail.reviews[2].reviewer_id.0, admin.user_id);
    assert!(detail.reviews.iter().all(|review| review.advisory_only));
    assert_eq!(detail.evidence.len(), bc_evidence.len());

    let ab_detail =
        results::get_run_pair(&mut store, &owner_token, "run-review-1", &ab_id, "req-pair", T0 + 5_000)
            .expect("unreviewed pair detail");
    assert_eq!(ab_detail.review_status, dto::ReviewStatus::Unreviewed);
    assert!(ab_detail.reviews.is_empty());

    let page = results::list_run_pairs(
        &mut store,
        &owner_token,
        "run-review-1",
        &results::ListPairsQuery::default(),
        "req-list",
        T0 + 5_000,
    )
    .expect("pair list as owner");
    let bc_item = page
        .items
        .iter()
        .find(|item| item.pair_id.0 == bc_id)
        .expect("reviewed pair listed");
    assert_eq!(bc_item.review_status, dto::ReviewStatus::Reviewed);
    let ab_item = page
        .items
        .iter()
        .find(|item| item.pair_id.0 == ab_id)
        .expect("unreviewed pair listed");
    assert_eq!(ab_item.review_status, dto::ReviewStatus::Unreviewed);

    // Invalid review requests fail with the exact denial and append nothing.
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request(
                "copying_positive",
                "wrong definition version",
                &[bc_evidence[0].as_str()],
                "homework-ontology/2",
            ),
            "req-bad-version",
            T0 + 6_000,
        ),
        Rejection::DefinitionVersionMismatch,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request(
                "copying_positive",
                "unknown evidence",
                &["missing-evidence"],
                "homework-ontology/1",
            ),
            "req-bad-evidence",
            T0 + 6_000,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request(
                "copying_positive",
                "evidence from another pair",
                &[ab_evidence[0].as_str()],
                "homework-ontology/1",
            ),
            "req-cross-pair-evidence",
            T0 + 6_000,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request(
                "copying_positive",
                "duplicate evidence",
                &[bc_evidence[0].as_str(), bc_evidence[0].as_str()],
                "homework-ontology/1",
            ),
            "req-duplicate-evidence",
            T0 + 6_000,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request("copying_positive", "", &[], "homework-ontology/1"),
            "req-empty-rationale",
            T0 + 6_000,
        ),
        Rejection::ValidationFailed,
    );
    let too_long = "x".repeat(4_001);
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            &bc_id,
            review_request(
                "copying_positive",
                too_long.as_str(),
                &[],
                "homework-ontology/1",
            ),
            "req-long-rationale",
            T0 + 6_000,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &owner_token,
            "run-review-1",
            "missing-pair",
            review_request("uncertain", "no such pair", &[], "homework-ontology/1"),
            "req-missing-pair",
            T0 + 6_000,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &other_token,
            "run-review-1",
            &bc_id,
            review_request("uncertain", "not the owner", &[], "homework-ontology/1"),
            "req-not-owner",
            T0 + 6_000,
        ),
        Rejection::NotFound,
    );

    let after =
        results::get_run_pair(&mut store, &admin_token, "run-review-1", &bc_id, "req-pair", T0 + 7_000)
            .expect("review history after invalid attempts");
    assert_eq!(after.reviews.len(), 3);
    assert_eq!(
        after
            .reviews
            .iter()
            .map(|review| review.review_id.0.clone())
            .collect::<Vec<_>>(),
        vec![
            review3.review_id.0.clone(),
            review1.review_id.0.clone(),
            review2.review_id.0.clone(),
        ]
    );
    assert_eq!(after.review_status, dto::ReviewStatus::Reviewed);
}

struct TempDatabase {
    path: std::path::PathBuf,
}

impl TempDatabase {
    fn new(label: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "homework-server-business-{}-{label}-{sequence}.sqlite3",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.bootstrap", path.display()));
        Self { path }
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(format!("{}.bootstrap", self.path.display()));
        let _ = std::fs::remove_file(format!("{}-wal", self.path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", self.path.display()));
    }
}

#[test]
fn tampered_immutable_evidence_bytes_fail_closed_without_excerpt() {
    let database = TempDatabase::new("evidence");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let request = small_request_json("run-tamper-1");
    let fixture = complete_run(
        &mut store,
        &token,
        &request,
        "run-tamper-1",
        T0,
        T0 + 1_000,
        T0 + 2_000,
    );
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let before = results::get_run_pair(
        &mut store,
        &token,
        "run-tamper-1",
        &pair_id,
        "req-pair",
        T0 + 3_000,
    )
    .expect("verified evidence before tampering");
    assert!(!before.evidence.is_empty());

    // Tamper the persisted immutable bytes behind the service's back.
    let connection = rusqlite::Connection::open(&database.path).expect("separate connection");
    let tampered_bytes: &[u8] = b"tampered immutable bytes";
    let changed = connection
        .execute(
            "UPDATE run_snapshot_files SET content = ?1 \
             WHERE run_id = ?2 AND submission_id = 'a'",
            rusqlite::params![tampered_bytes, "run-tamper-1"],
        )
        .expect("tamper stored snapshot bytes");
    assert_eq!(changed, 1);
    drop(connection);

    let tampered_failure = assert_evidence_verification_detection(
        results::get_run_pair(
            &mut store,
            &token,
            "run-tamper-1",
            &pair_id,
            "req-pair",
            T0 + 4_000,
        ),
        "run-tamper-1",
        &pair_id,
    );
    assert_eq!(tampered_failure.code.0, "internal_error");
    assert_eq!(tampered_failure.message, "internal error");

    // Metadata-only list remains available and carries no excerpt bytes.
    let page = results::list_run_pairs(
        &mut store,
        &token,
        "run-tamper-1",
        &results::ListPairsQuery::default(),
        "req-list",
        T0 + 4_000,
    )
    .expect("metadata pair list");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].evidence_count as usize, before.evidence.len());
    assert_eq!(
        runs::get_run(&mut store, &token, "run-tamper-1", "req-get", T0 + 4_000)
            .expect("run detail")
            .state,
        dto::RunState::Completed
    );

    // The failed projection is audited once with matching correlation.
    let connection = rusqlite::Connection::open(&database.path).expect("audit connection");
    let audited: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM audit \
             WHERE event = 'evidence_verification_failed' \
               AND run_id = 'run-tamper-1' \
               AND request_id = ?1 \
               AND pair_id = ?2 \
               AND error_code = 'internal_error' \
               AND stage = 'response_projection' \
               AND cause = 'evidence_verification_failed' \
               AND invariant IS NULL",
            rusqlite::params![tampered_failure.request_id.0, pair_id],
            |row| row.get(0),
        )
        .expect("count evidence verification audit rows");
    assert_eq!(audited, 1);
}

#[test]
fn incomplete_or_swapped_pair_handoffs_are_rejected_atomically() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    // Incomplete pair handoff: drop one pair and its pair handoff while the
    // coverage ledger still claims the full prepared eligible set.
    let request = no_evidence_request_json("run-pairs-1");
    let fixture = RunFixture::prepare(&request);
    assert_eq!(fixture.handoff.pairs.len(), 3);
    assert!(fixture.handoff.pairs.iter().all(|pair| pair.evidence.is_empty()));
    assert_eq!(fixture.handoff.coverage.eligible_pairs, 3);
    let mut incomplete = fixture.handoff.clone();
    let removed = incomplete.pairs.pop().expect("one pair removed");
    incomplete
        .pair_handoffs
        .retain(|handoff| handoff.pair_id != removed.pair_id);
    assert_eq!(incomplete.pairs.len(), 2);
    accept_run(&mut store, &token, &request, "run-pairs-1", T0);
    claim_expected(&mut store, "run-pairs-1", T0 + 100);
    let missing_pair = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-pairs-1",
            &fixture.prepared,
            &incomplete,
            T0 + 200,
        ),
        "run-pairs-1",
        dto::DiagnosticInvariant::PairIdentity,
        Some(removed.pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-pairs-1",
        dto::DiagnosticInvariant::PairIdentity,
        Some(removed.pair_id.as_str()),
        &missing_pair,
        T0 + 300,
    );

    // Swapped pair identifiers: every identifier is unique and every pair has
    // canonical endpoints, but each identifier is bound to the wrong pair.
    let request2 = no_evidence_request_json("run-pairs-2");
    let fixture2 = RunFixture::prepare(&request2);
    assert_eq!(fixture2.handoff.pairs.len(), 3);
    assert!(fixture2
        .handoff
        .pairs
        .iter()
        .all(|pair| pair.evidence.is_empty()));
    let mut swapped = fixture2.handoff.clone();
    let first_id = swapped.pairs[0].pair_id.clone();
    let second_id = swapped.pairs[1].pair_id.clone();
    swapped.pairs[0].pair_id = second_id;
    swapped.pairs[1].pair_id = first_id;
    accept_run(&mut store, &token, &request2, "run-pairs-2", T0 + 1_000);
    claim_expected(&mut store, "run-pairs-2", T0 + 1_100);
    let swapped_pair_id = swapped.pairs[0].pair_id.clone();
    let swapped_failure = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-pairs-2",
            &fixture2.prepared,
            &swapped,
            T0 + 1_200,
        ),
        "run-pairs-2",
        dto::DiagnosticInvariant::PairIdentity,
        Some(swapped_pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-pairs-2",
        dto::DiagnosticInvariant::PairIdentity,
        Some(swapped_pair_id.as_str()),
        &swapped_failure,
        T0 + 1_300,
    );

    // Swapped left/right endpoints on one pair.
    let request3 = no_evidence_request_json("run-pairs-3");
    let fixture3 = RunFixture::prepare(&request3);
    let mut reversed = fixture3.handoff.clone();
    let left = reversed.pairs[0].left_submission_id.clone();
    let right = reversed.pairs[0].right_submission_id.clone();
    reversed.pairs[0].left_submission_id = right;
    reversed.pairs[0].right_submission_id = left;
    accept_run(&mut store, &token, &request3, "run-pairs-3", T0 + 2_000);
    claim_expected(&mut store, "run-pairs-3", T0 + 2_100);
    let reversed_pair_id = reversed.pairs[0].pair_id.clone();
    let reversed_failure = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-pairs-3",
            &fixture3.prepared,
            &reversed,
            T0 + 2_200,
        ),
        "run-pairs-3",
        dto::DiagnosticInvariant::PairOrientation,
        Some(reversed_pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-pairs-3",
        dto::DiagnosticInvariant::PairOrientation,
        Some(reversed_pair_id.as_str()),
        &reversed_failure,
        T0 + 2_300,
    );
}

#[allow(clippy::too_many_arguments)]
fn assert_context_drift_rejected(
    store: &mut Store,
    token: &str,
    run_id: &str,
    accepted_request: &Value,
    accepted_deployment: runs::Deployment,
    base_snapshot: &str,
    drifted_request: &Value,
    drifted_deployment: &runs::Deployment,
    expected_invariant: dto::DiagnosticInvariant,
    at: i64,
) {
    accept_run_with(
        store,
        token,
        accepted_request,
        run_id,
        accepted_deployment,
        at,
    );
    claim_expected(store, run_id, at + 100);
    let drift = RunFixture::prepare_with(drifted_request, drifted_deployment);
    assert_eq!(
        drift.prepared.versions().input_snapshot_sha256.as_str(),
        base_snapshot,
        "context drift must reproduce the accepted input snapshot hash"
    );
    let drift_failure = assert_core_output_detection(
        results::commit_results(
            store,
            run_id,
            &drift.prepared,
            &drift.handoff,
            at + 200,
        ),
        run_id,
        expected_invariant,
        None,
    );
    assert_failed_core_output_run(
        store,
        token,
        run_id,
        expected_invariant,
        None,
        &drift_failure,
        at + 300,
    );
}

#[test]
fn accepted_context_drift_is_rejected_even_with_the_same_snapshot() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    // Author grouping drift: the snapshot digest excludes author_key.
    let accepted_author = authored_request_json("run-drift-author", Some("author-a"));
    let drifted_author = authored_request_json("run-drift-author", Some("author-b"));
    let base_fixture = RunFixture::prepare(&accepted_author);
    let base_snapshot = base_fixture
        .prepared
        .versions()
        .input_snapshot_sha256
        .clone();
    assert_context_drift_rejected(
        &mut store,
        &token,
        "run-drift-author",
        &accepted_author,
        deployment(),
        &base_snapshot,
        &drifted_author,
        &deployment(),
        dto::DiagnosticInvariant::PayloadInvariantInvalid,
        T0,
    );

    // Trusted deployment schema version drift.
    let schema_request = authored_request_json("run-drift-schema", None);
    let base_fixture = RunFixture::prepare(&schema_request);
    let base_snapshot = base_fixture
        .prepared
        .versions()
        .input_snapshot_sha256
        .clone();
    assert_context_drift_rejected(
        &mut store,
        &token,
        "run-drift-schema",
        &schema_request,
        deployment(),
        &base_snapshot,
        &schema_request,
        &deployment_variant("schema-2", "policy-1", "pipeline-1"),
        dto::DiagnosticInvariant::ManifestSummaryInvalid,
        T0 + 1_000,
    );

    // Trusted deployment policy version drift.
    let policy_request = authored_request_json("run-drift-policy", None);
    let base_fixture = RunFixture::prepare(&policy_request);
    let base_snapshot = base_fixture
        .prepared
        .versions()
        .input_snapshot_sha256
        .clone();
    assert_context_drift_rejected(
        &mut store,
        &token,
        "run-drift-policy",
        &policy_request,
        deployment(),
        &base_snapshot,
        &policy_request,
        &deployment_variant("schema-1", "policy-2", "pipeline-1"),
        dto::DiagnosticInvariant::ManifestSummaryInvalid,
        T0 + 2_000,
    );

    // Trusted deployment version drift.
    let version_request = authored_request_json("run-drift-version", None);
    let base_fixture = RunFixture::prepare(&version_request);
    let base_snapshot = base_fixture
        .prepared
        .versions()
        .input_snapshot_sha256
        .clone();
    assert_context_drift_rejected(
        &mut store,
        &token,
        "run-drift-version",
        &version_request,
        deployment(),
        &base_snapshot,
        &version_request,
        &deployment_variant("schema-1", "policy-1", "pipeline-2"),
        dto::DiagnosticInvariant::VersionIncomplete,
        T0 + 3_000,
    );

    // Accepted candidate policy drift: same signals/mode and snapshot, but a
    // different pair budget ceiling.
    let accepted_candidate = candidate_request_json("run-drift-candidate", None);
    let drifted_candidate = candidate_request_json("run-drift-candidate", Some(4));
    let candidate_dep = candidate_deployment();
    let base_fixture = RunFixture::prepare_with(&accepted_candidate, &candidate_dep);
    let base_snapshot = base_fixture
        .prepared
        .versions()
        .input_snapshot_sha256
        .clone();
    assert_context_drift_rejected(
        &mut store,
        &token,
        "run-drift-candidate",
        &accepted_candidate,
        candidate_deployment(),
        &base_snapshot,
        &drifted_candidate,
        &candidate_deployment(),
        dto::DiagnosticInvariant::ManifestSummaryInvalid,
        T0 + 4_000,
    );
}

#[test]
fn corrupt_persisted_payload_fails_run_and_queue_continues() {
    let database = TempDatabase::new("payload");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let request_one = small_request_json("run-corrupt-1");
    let request_two = small_request_json("run-corrupt-2");
    let fixture_two = RunFixture::prepare(&request_two);
    accept_run(&mut store, &token, &request_one, "run-corrupt-1", T0);
    accept_run(&mut store, &token, &request_two, "run-corrupt-2", T0 + 100);

    let connection = rusqlite::Connection::open(&database.path).expect("separate connection");
    connection
        .execute_batch("DROP TRIGGER IF EXISTS queue_runs_preserve_immutable")
        .expect("drop immutable-field trigger for corruption setup");
    let corrupted: &[u8] = b"{not valid json";
    let changed = connection
        .execute(
            "UPDATE queue_runs SET payload = ?1 WHERE run_id = 'run-corrupt-1'",
            rusqlite::params![corrupted],
        )
        .expect("corrupt stored payload");
    assert_eq!(changed, 1);
    drop(connection);

    // claim_next fails the corrupt accepted job terminally and returns the
    // next valid accepted job in the same call, without commit_results.
    let claimed = queue::claim_next(&mut store, T0 + 200)
        .expect("claim next")
        .expect("valid second accepted job returned after corrupt first job");
    assert_eq!(claimed.run_id.as_str(), "run-corrupt-2");
    assert_eq!(claimed.started_at, T0 + 200);

    let failure_request_id =
        assert_corrupt_accepted_failure(&mut store, &token, "run-corrupt-1", T0 + 200, T0 + 300);
    assert_corrupt_accepted_queue_row(
        &database.path,
        "run-corrupt-1",
        T0 + 200,
        failure_request_id.as_str(),
    );

    results::commit_results(
        &mut store,
        "run-corrupt-2",
        &fixture_two.prepared,
        &fixture_two.handoff,
        T0 + 600,
    )
    .expect("commit returned second run");
    assert_eq!(
        runs::get_run(
            &mut store,
            &token,
            "run-corrupt-2",
            "req-next-get",
            T0 + 700
        )
        .expect("second run detail")
        .state,
        dto::RunState::Completed
    );
    results::get_run_coverage(&mut store, &token, "run-corrupt-2", "req-cov", T0 + 700)
        .expect("second run coverage");
    assert!(
        queue::claim_next(&mut store, T0 + 800)
            .expect("drain queue")
            .is_none(),
        "no job remains stuck running"
    );

    // A malformed immutable accepted context is failed terminally by
    // claim_next and the next valid accepted job is still returned.
    let request_three = small_request_json("run-corrupt-3");
    let request_four = small_request_json("run-corrupt-4");
    let fixture_four = RunFixture::prepare(&request_four);
    accept_run(&mut store, &token, &request_three, "run-corrupt-3", T0 + 1_000);
    accept_run(&mut store, &token, &request_four, "run-corrupt-4", T0 + 1_100);
    let connection = rusqlite::Connection::open(&database.path).expect("context connection");
    let changed = connection
        .execute(
            "UPDATE queue_runs SET accepted_context = ?1 WHERE run_id = 'run-corrupt-3'",
            rusqlite::params![corrupted],
        )
        .expect("corrupt accepted context");
    assert_eq!(changed, 1);
    drop(connection);

    let claimed_context = queue::claim_next(&mut store, T0 + 1_200)
        .expect("claim next after context corruption")
        .expect("valid fourth accepted job returned after corrupt third job");
    assert_eq!(claimed_context.run_id.as_str(), "run-corrupt-4");
    assert_eq!(claimed_context.started_at, T0 + 1_200);
    let context_failure_request_id = assert_corrupt_accepted_failure(
        &mut store,
        &token,
        "run-corrupt-3",
        T0 + 1_200,
        T0 + 1_300,
    );
    assert_corrupt_accepted_queue_row(
        &database.path,
        "run-corrupt-3",
        T0 + 1_200,
        context_failure_request_id.as_str(),
    );
    results::commit_results(
        &mut store,
        "run-corrupt-4",
        &fixture_four.prepared,
        &fixture_four.handoff,
        T0 + 1_600,
    )
    .expect("commit fourth run");
    assert_eq!(
        runs::get_run(
            &mut store,
            &token,
            "run-corrupt-4",
            "req-next-get",
            T0 + 1_700
        )
        .expect("fourth run detail")
        .state,
        dto::RunState::Completed
    );
    results::get_run_coverage(&mut store, &token, "run-corrupt-4", "req-cov", T0 + 1_700)
        .expect("fourth run coverage");
    assert!(
        queue::claim_next(&mut store, T0 + 1_800)
            .expect("drain queue")
            .is_none()
    );
}

#[test]
fn identifier_length_boundary_and_unicode_are_enforced_without_rewriting() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let (a, b, _) = full_bodies();

    let long_ascii = "r".repeat(129);
    let long_unicode = "学".repeat(43); // 129 UTF-8 bytes
    assert_eq!(long_unicode.len(), 129);
    let overlong_requests = [
        boundary_request_json(
            &long_ascii,
            "a",
            None,
            "f1",
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            None,
        ),
        boundary_request_json(
            &long_unicode,
            "a",
            None,
            "f1",
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            None,
        ),
        boundary_request_json(
            "bad-submission-len",
            &long_unicode,
            None,
            "f1",
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            None,
        ),
        boundary_request_json(
            "bad-author-len",
            "a",
            Some(&long_unicode),
            "f1",
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            None,
        ),
        boundary_request_json(
            "bad-file-len",
            "a",
            None,
            &long_unicode,
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            None,
        ),
        boundary_request_json(
            "bad-registry-len",
            "a",
            None,
            "f1",
            a.as_bytes(),
            "b",
            "f2",
            b.as_bytes(),
            Some(&long_unicode),
        ),
    ];
    for request in &overlong_requests {
        assert_denied(
            runs::create_run(
                &mut store,
                &token,
                parse_request(request),
                deployment(),
                "req-overlong-create",
                T0,
            ),
            Rejection::ValidationFailed,
        );
    }

    // Exactly 128 UTF-8 bytes, including multibyte scalars, is accepted and
    // returned without truncation or rewriting.
    let boundary = format!("{}{}", "学".repeat(42), "ab");
    assert_eq!(boundary.len(), 128);
    let request = boundary_request_json(
        &boundary,
        &boundary,
        Some(&boundary),
        &boundary,
        a.as_bytes(),
        "z-secondary",
        "f-secondary",
        b.as_bytes(),
        None,
    );
    let fixture = complete_run(
        &mut store,
        &token,
        &request,
        &boundary,
        T0 + 1_000,
        T0 + 1_100,
        T0 + 1_200,
    );
    let core = core_pair(&fixture.handoff, "z-secondary", &boundary);
    assert_eq!(core.left_submission_id, "z-secondary");
    assert_eq!(core.right_submission_id, boundary);
    let pair_id = core.pair_id.clone();
    assert!(!core.evidence.is_empty());

    let run_detail =
        runs::get_run(&mut store, &token, &boundary, "req-get", T0 + 1_300)
            .expect("boundary run detail");
    assert_eq!(run_detail.run_id.0, boundary);
    assert_eq!(run_detail.manifest.run_id.0, boundary);
    assert_eq!(run_detail.state, dto::RunState::Completed);

    let pair = results::get_run_pair(
        &mut store,
        &token,
        &boundary,
        &pair_id,
        "req-pair",
        T0 + 1_300,
    )
    .expect("boundary pair detail");
    assert_eq!(pair.pair_id.0, pair_id);
    assert_eq!(pair.left_submission_id.0, "z-secondary");
    assert_eq!(pair.right_submission_id.0, boundary);
    assert!(!pair.evidence.is_empty());
    for evidence in &pair.evidence {
        assert_eq!(evidence.left.file_id.0, "f-secondary");
        assert_eq!(evidence.right.file_id.0, boundary);
        let left_start = evidence.left.start_byte as usize;
        let left_end = evidence.left.end_byte as usize;
        let left_excerpt = STANDARD
            .decode(evidence.left.excerpt_base64.as_bytes())
            .expect("left excerpt base64");
        assert_eq!(left_excerpt.as_slice(), &b.as_bytes()[left_start..left_end]);
        assert_eq!(evidence.left.content_sha256.0, sha256_hex(b.as_bytes()));
        assert_eq!(evidence.left.excerpt_sha256.0, sha256_hex(&left_excerpt));
        let right_start = evidence.right.start_byte as usize;
        let right_end = evidence.right.end_byte as usize;
        let right_excerpt = STANDARD
            .decode(evidence.right.excerpt_base64.as_bytes())
            .expect("right excerpt base64");
        assert_eq!(right_excerpt.as_slice(), &a.as_bytes()[right_start..right_end]);
        assert_eq!(evidence.right.content_sha256.0, sha256_hex(a.as_bytes()));
        assert_eq!(
            evidence.right.excerpt_sha256.0,
            sha256_hex(&right_excerpt)
        );
    }

    let filtered = results::list_run_pairs(
        &mut store,
        &token,
        &boundary,
        &list_query(dto::View::All, None, Some(boundary.as_str()), 1, 50),
        "req-list",
        T0 + 1_300,
    )
    .expect("boundary submission filter");
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.items[0].pair_id.0, pair_id);

    let unknown_submission = "y".repeat(128);
    let empty = results::list_run_pairs(
        &mut store,
        &token,
        &boundary,
        &list_query(
            dto::View::All,
            None,
            Some(unknown_submission.as_str()),
            1,
            50,
        ),
        "req-list",
        T0 + 1_300,
    )
    .expect("128-byte unknown submission filter");
    assert_eq!(empty.total, 0);

    let long_submission = "y".repeat(129);
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            &boundary,
            &list_query(
                dto::View::All,
                None,
                Some(long_submission.as_str()),
                1,
                50,
            ),
            "req-list",
            T0 + 1_300,
        ),
        Rejection::ValidationFailed,
    );

    let long_run = "y".repeat(129);
    assert_denied(
        runs::get_run(&mut store, &token, &long_run, "req-long-get", T0 + 1_300),
        Rejection::ValidationFailed,
    );

    let pair_128 = "p".repeat(128);
    let pair_129 = "p".repeat(129);
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            &boundary,
            &pair_128,
            "req-pair",
            T0 + 1_300,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            &boundary,
            &pair_129,
            "req-pair",
            T0 + 1_300,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &token,
            &boundary,
            &pair_129,
            review_request("uncertain", "overlong pair id", &[], "homework-ontology/1"),
            "req-review",
            T0 + 1_300,
        ),
        Rejection::ValidationFailed,
    );
}

#[allow(clippy::too_many_arguments)]
fn audit_row_count(
    database: &Path,
    event: &str,
    request_id: &str,
    run_id: Option<&str>,
    pair_id: Option<&str>,
    error_code: &str,
    stage: &str,
    cause: &str,
    invariant: Option<&str>,
) -> i64 {
    let connection = rusqlite::Connection::open(database).expect("audit connection");
    connection
        .query_row(
            "SELECT COUNT(*) FROM audit \
             WHERE event = ?1 \
               AND request_id = ?2 \
               AND run_id IS ?3 \
               AND pair_id IS ?4 \
               AND error_code = ?5 \
               AND stage = ?6 \
               AND cause = ?7 \
               AND invariant IS ?8",
            rusqlite::params![
                event,
                request_id,
                run_id,
                pair_id,
                error_code,
                stage,
                cause,
                invariant
            ],
            |row| row.get(0),
        )
        .expect("count correlated audit rows")
}

fn audit_principal_count(
    database: &Path,
    event: &str,
    request_id: &str,
    principal: Option<&str>,
) -> i64 {
    let connection = rusqlite::Connection::open(database).expect("audit connection");
    connection
        .query_row(
            "SELECT COUNT(*) FROM audit \
             WHERE event = ?1 AND request_id = ?2 AND principal_id IS ?3",
            rusqlite::params![event, request_id, principal],
            |row| row.get(0),
        )
        .expect("count correlated audit principal rows")
}

type FailedRunSnapshot = (
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
);

fn failed_run_snapshot(database: &Path, run_id: &str) -> FailedRunSnapshot {
    let connection = rusqlite::Connection::open(database).expect("snapshot connection");
    connection
        .query_row(
            "SELECT state, finished_at, failure_code, failure_stage, failure_cause, \
                    failure_invariant, failure_pair_id, failure_retryable, \
                    failure_request_id, failure_at \
             FROM queue_runs WHERE run_id = ?1",
            rusqlite::params![run_id],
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
                ))
            },
        )
        .expect("failed run snapshot")
}

fn assert_no_diagnostic_key(value: &Value) {
    match value {
        Value::Object(map) => {
            assert!(
                !map.contains_key("diagnostic"),
                "unexpected diagnostic member in {value}"
            );
            for entry in map.values() {
                assert_no_diagnostic_key(entry);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_diagnostic_key(item);
            }
        }
        _ => {}
    }
}

#[test]
fn synchronous_detection_failures_classify_configuration_queue_and_serialization() {
    let database = TempDatabase::new("diag-sync");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let config_request = small_request_json("run-config-1");
    let config_detail = expect_detection(runs::create_run(
        &mut store,
        &token,
        parse_request(&config_request),
        deployment_variant("", "policy-1", "pipeline-1"),
        "req-config",
        T0,
    ));
    assert_detection_fields(
        &config_detail,
        "internal_error",
        dto::DiagnosticStage::Configuration,
        dto::DiagnosticCause::InvalidConfiguration,
        None,
        false,
        None,
        None,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-config",
            None,
            None,
            "internal_error",
            "configuration",
            "invalid_configuration",
            None,
        ),
        1
    );
    assert_eq!(
        audit_principal_count(
            &database.path,
            "detection_failed",
            "req-config",
            Some(owner.user_id.as_str()),
        ),
        1
    );
    let connection = rusqlite::Connection::open(&database.path).expect("run connection");
    let config_runs: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM queue_runs WHERE run_id = 'run-config-1'",
            [],
            |row| row.get(0),
        )
        .expect("count config runs");
    assert_eq!(config_runs, 0);

    let queue_request = small_request_json("run-queue-io");
    connection
        .execute_batch("DROP TABLE queue_runs")
        .expect("drop queue table to force enqueue failure");
    drop(connection);
    let queue_detail = expect_detection(runs::create_run(
        &mut store,
        &token,
        parse_request(&queue_request),
        deployment(),
        "req-queue-io",
        T0 + 100,
    ));
    assert_detection_fields(
        &queue_detail,
        "internal_error",
        dto::DiagnosticStage::Queue,
        dto::DiagnosticCause::QueueIoFailed,
        None,
        true,
        Some("run-queue-io"),
        None,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-queue-io",
            Some("run-queue-io"),
            None,
            "internal_error",
            "queue",
            "queue_io_failed",
            None,
        ),
        1
    );

    let serialization_database = TempDatabase::new("diag-serialize");
    let mut store = Store::create(&serialization_database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let request = small_request_json("run-serialize-1");
    accept_run(&mut store, &token, &request, "run-serialize-1", T0);
    let connection =
        rusqlite::Connection::open(&serialization_database.path).expect("tamper connection");
    connection
        .execute_batch("DROP TRIGGER IF EXISTS queue_runs_preserve_immutable")
        .expect("drop immutable trigger");
    connection
        .execute(
            "UPDATE queue_runs SET accepted_at = ?1 WHERE run_id = 'run-serialize-1'",
            rusqlite::params![i64::MAX],
        )
        .expect("tamper accepted timestamp");
    drop(connection);
    let serialization_detail = expect_detection(runs::get_run(
        &mut store,
        &token,
        "run-serialize-1",
        "req-serialize",
        T0 + 100,
    ));
    assert_detection_fields(
        &serialization_detail,
        "internal_error",
        dto::DiagnosticStage::ResponseProjection,
        dto::DiagnosticCause::SerializationFailed,
        None,
        false,
        Some("run-serialize-1"),
        None,
    );
    assert_eq!(
        audit_row_count(
            &serialization_database.path,
            "detection_failed",
            "req-serialize",
            Some("run-serialize-1"),
            None,
            "internal_error",
            "response_projection",
            "serialization_failed",
            None,
        ),
        1
    );
}

#[test]
fn persisted_read_failures_distinguish_corrupt_from_unavailable() {
    let database = TempDatabase::new("diag-read");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let request = small_request_json("run-read-1");
    let fixture = complete_run(
        &mut store,
        &token,
        &request,
        "run-read-1",
        T0,
        T0 + 100,
        T0 + 200,
    );
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");

    let connection = rusqlite::Connection::open(&database.path).expect("tamper connection");
    connection
        .execute(
            "UPDATE run_results SET coverage = '{not json' WHERE run_id = 'run-read-1'",
            [],
        )
        .expect("corrupt stored coverage");
    drop(connection);
    let coverage_detail = expect_detection(results::get_run_coverage(
        &mut store,
        &token,
        "run-read-1",
        "req-corrupt-cov",
        T0 + 300,
    ));
    assert_detection_fields(
        &coverage_detail,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::StorageCorrupt,
        None,
        false,
        Some("run-read-1"),
        None,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-corrupt-cov",
            Some("run-read-1"),
            None,
            "internal_error",
            "persistence",
            "storage_corrupt",
            None,
        ),
        1
    );
    assert_eq!(
        audit_principal_count(
            &database.path,
            "detection_failed",
            "req-corrupt-cov",
            Some(owner.user_id.as_str()),
        ),
        1
    );

    let connection = rusqlite::Connection::open(&database.path).expect("pair tamper connection");
    connection
        .execute(
            "UPDATE run_pairs SET pair_record = '{not json' \
             WHERE run_id = 'run-read-1' AND pair_id = ?1",
            rusqlite::params![pair_id],
        )
        .expect("corrupt stored pair record");
    drop(connection);
    let pair_detail = expect_detection(results::get_run_pair(
        &mut store,
        &token,
        "run-read-1",
        &pair_id,
        "req-corrupt-pair",
        T0 + 400,
    ));
    assert_detection_fields(
        &pair_detail,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::StorageCorrupt,
        None,
        false,
        Some("run-read-1"),
        Some(pair_id.as_str()),
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-corrupt-pair",
            Some("run-read-1"),
            Some(pair_id.as_str()),
            "internal_error",
            "persistence",
            "storage_corrupt",
            None,
        ),
        1
    );
    assert_eq!(
        audit_principal_count(
            &database.path,
            "detection_failed",
            "req-corrupt-pair",
            Some(owner.user_id.as_str()),
        ),
        1
    );

    let connection = rusqlite::Connection::open(&database.path).expect("drop connection");
    connection
        .execute_batch("DROP TABLE run_results")
        .expect("drop results table");
    drop(connection);
    let unavailable_detail = expect_detection(results::get_run_coverage(
        &mut store,
        &token,
        "run-read-1",
        "req-unavail-cov",
        T0 + 500,
    ));
    assert_detection_fields(
        &unavailable_detail,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::StorageUnavailable,
        None,
        true,
        Some("run-read-1"),
        None,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-unavail-cov",
            Some("run-read-1"),
            None,
            "internal_error",
            "persistence",
            "storage_unavailable",
            None,
        ),
        1
    );
}

#[test]
fn transaction_failure_rolls_back_and_leaves_run_retryable_in_place() {
    let database = TempDatabase::new("diag-tx");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let request = small_request_json("run-tx-1");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-tx-1", T0);
    claim_expected(&mut store, "run-tx-1", T0 + 100);
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let connection = rusqlite::Connection::open(&database.path).expect("trigger connection");
    connection
        .execute_batch(
            "CREATE TRIGGER force_pair_insert_failure BEFORE INSERT ON run_pairs \
             BEGIN SELECT RAISE(ABORT, 'forced pair insert failure'); END;",
        )
        .expect("create failure trigger");
    drop(connection);

    let failure_detail = expect_detection(results::commit_results(
        &mut store,
        "run-tx-1",
        &fixture.prepared,
        &fixture.handoff,
        T0 + 200,
    ));
    assert_detection_fields(
        &failure_detail,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::TransactionFailed,
        None,
        true,
        Some("run-tx-1"),
        Some(pair_id.as_str()),
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            &failure_detail.request_id.0,
            Some("run-tx-1"),
            Some(pair_id.as_str()),
            "internal_error",
            "persistence",
            "transaction_failed",
            None,
        ),
        1
    );

    let connection = rusqlite::Connection::open(&database.path).expect("state connection");
    let state: String = connection
        .query_row(
            "SELECT state FROM queue_runs WHERE run_id = 'run-tx-1'",
            [],
            |row| row.get(0),
        )
        .expect("run state");
    assert_eq!(state, "running");
    let results_rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM run_results WHERE run_id = 'run-tx-1'",
            [],
            |row| row.get(0),
        )
        .expect("result rows");
    let snapshot_rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM run_snapshot_files WHERE run_id = 'run-tx-1'",
            [],
            |row| row.get(0),
        )
        .expect("snapshot rows");
    assert_eq!(results_rows, 0);
    assert_eq!(snapshot_rows, 0);
    connection
        .execute_batch("DROP TRIGGER force_pair_insert_failure")
        .expect("drop failure trigger");
    drop(connection);

    results::commit_results(
        &mut store,
        "run-tx-1",
        &fixture.prepared,
        &fixture.handoff,
        T0 + 300,
    )
    .expect("retry commit succeeds");
    assert_eq!(
        runs::get_run(&mut store, &token, "run-tx-1", "req-get", T0 + 400)
            .expect("completed run detail")
            .state,
        dto::RunState::Completed
    );
}

#[test]
fn terminal_core_validation_failure_round_trip_and_audit_correlation() {
    let database = TempDatabase::new("diag-terminal");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let _observer = create_user(&mut store, Actor::Local, "observer", "observer-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let observer_token = login(&mut store, "observer", "observer-pass-1");
    let request = small_request_json("run-term-1");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-term-1", T0);
    claim_expected(&mut store, "run-term-1", T0 + 100);
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let mut reversed = fixture.handoff.clone();
    let left = reversed.pairs[0].left_submission_id.clone();
    let right = reversed.pairs[0].right_submission_id.clone();
    reversed.pairs[0].left_submission_id = right;
    reversed.pairs[0].right_submission_id = left;

    let synchronous = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-term-1",
            &fixture.prepared,
            &reversed,
            T0 + 200,
        ),
        "run-term-1",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-term-1",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
        &synchronous,
        T0 + 300,
    );

    let connection = rusqlite::Connection::open(&database.path).expect("row connection");
    let row: (String, String, String, Option<String>, Option<String>, i64, String) = connection
        .query_row(
            "SELECT failure_code, failure_stage, failure_cause, failure_invariant, \
                    failure_pair_id, failure_retryable, failure_request_id \
             FROM queue_runs WHERE run_id = 'run-term-1'",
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
                ))
            },
        )
        .expect("stored failed run row");
    assert_eq!(row.0, "core_output_invalid");
    assert_eq!(row.1, "core_output_validation");
    assert_eq!(row.2, "core_output_invariant_failed");
    assert_eq!(row.3.as_deref(), Some("pair_orientation"));
    assert_eq!(row.4.as_deref(), Some(pair_id.as_str()));
    assert_eq!(row.5, 0);
    assert_eq!(row.6, synchronous.request_id.0);
    let partial_pairs: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM run_pairs WHERE run_id = 'run-term-1'",
            [],
            |row| row.get(0),
        )
        .expect("pair rows");
    let partial_results: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM run_results WHERE run_id = 'run-term-1'",
            [],
            |row| row.get(0),
        )
        .expect("result rows");
    assert_eq!(partial_pairs, 0);
    assert_eq!(partial_results, 0);
    assert_eq!(
        audit_row_count(
            &database.path,
            "run_failed",
            &synchronous.request_id.0,
            Some("run-term-1"),
            Some(pair_id.as_str()),
            "core_output_invalid",
            "core_output_validation",
            "core_output_invariant_failed",
            Some("pair_orientation"),
        ),
        1
    );
    drop(connection);

    // The stored ErrorResponse round-trips unchanged on every read and the
    // top-level success RunDetail omits diagnostic.
    let first = runs::get_run(&mut store, &token, "run-term-1", "req-get-1", T0 + 400)
        .expect("first read");
    let second = runs::get_run(&mut store, &token, "run-term-1", "req-get-2", T0 + 500)
        .expect("second read");
    let first_failure = first.failure.as_ref().expect("persisted failure");
    assert_eq!(first_failure.error.request_id, synchronous.request_id);
    assert_eq!(first_failure.error.diagnostic, synchronous.diagnostic);
    assert_eq!(
        serde_json::to_value(first_failure).expect("failure json"),
        serde_json::to_value(&second.failure.expect("second failure")).expect("failure json")
    );
    let detail_json = serde_json::to_value(&first).expect("run detail json");
    assert!(detail_json.get("diagnostic").is_none());

    assert_denied(
        runs::get_run(
            &mut store,
            &observer_token,
            "run-term-1",
            "req-other",
            T0 + 600,
        ),
        Rejection::NotFound,
    );
    assert_denied(
        results::get_run_pair(
            &mut store,
            &token,
            "run-term-1",
            &pair_id,
            "req-pair",
            T0 + 600,
        ),
        Rejection::RunNotReady,
    );
}

#[test]
fn detection_success_responses_and_denials_omit_diagnostic() {
    let mut store = Store::create(Path::new(":memory:")).expect("in-memory store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let request = small_request_json("run-omit-1");
    let fixture = complete_run(
        &mut store,
        &token,
        &request,
        "run-omit-1",
        T0,
        T0 + 100,
        T0 + 200,
    );
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");

    for value in [
        serde_json::to_value(
            runs::get_run(&mut store, &token, "run-omit-1", "req-get", T0 + 300)
                .expect("run detail"),
        )
        .expect("run detail json"),
        serde_json::to_value(
            results::get_run_coverage(&mut store, &token, "run-omit-1", "req-cov", T0 + 300)
                .expect("coverage"),
        )
        .expect("coverage json"),
        serde_json::to_value(
            results::list_run_pairs(
                &mut store,
                &token,
                "run-omit-1",
                &results::ListPairsQuery::default(),
                "req-list",
                T0 + 300,
            )
            .expect("pair page"),
        )
        .expect("pair page json"),
        serde_json::to_value(
            results::get_run_pair(
                &mut store,
                &token,
                "run-omit-1",
                &pair_id,
                "req-pair",
                T0 + 300,
            )
            .expect("pair detail"),
        )
        .expect("pair detail json"),
    ] {
        assert_no_diagnostic_key(&value);
    }

    let invalid_request: dto::RunCreateRequest = parse_request(&json!({
        "manifest": {
            "run_id": "run-omit-invalid",
            "mode": "exhaustive",
            "candidate_policy": null,
        },
        "submissions": [],
    }));
    assert_denied(
        runs::create_run(
            &mut store,
            &token,
            invalid_request,
            deployment(),
            "req-invalid",
            T0 + 400,
        ),
        Rejection::ValidationFailed,
    );
    assert_denied(
        runs::get_run(&mut store, &token, "missing-run", "req-missing", T0 + 400),
        Rejection::NotFound,
    );
    assert_denied(
        results::list_run_pairs(
            &mut store,
            &token,
            "run-omit-1",
            &list_query(dto::View::All, None, None, 0, 50),
            "req-bad-page",
            T0 + 400,
        ),
        Rejection::MalformedRequest,
    );
    assert_denied(
        reviews::create_pair_review(
            &mut store,
            &token,
            "run-omit-1",
            &pair_id,
            review_request(
                "uncertain",
                "wrong definition version",
                &[],
                "homework-ontology/2",
            ),
            "req-bad-review",
            T0 + 400,
        ),
        Rejection::DefinitionVersionMismatch,
    );
}

#[test]
fn duplicate_pair_handoffs_preserve_confirmed_pair_and_omit_unconfirmed_ids() {
    let database = TempDatabase::new("diag-duplicate-handoff");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");

    let request = small_request_json("run-dup-confirmed");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-dup-confirmed", T0);
    claim_expected(&mut store, "run-dup-confirmed", T0 + 100);
    let confirmed_pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let mut confirmed = fixture.handoff.clone();
    let confirmed_entry = confirmed
        .pair_handoffs
        .iter()
        .find(|entry| entry.pair_id.as_str() == confirmed_pair_id.as_str())
        .expect("canonical pair handoff")
        .clone();
    assert!(confirmed
        .pairs
        .iter()
        .any(|pair| pair.pair_id.as_str() == confirmed_pair_id.as_str()));
    confirmed.pair_handoffs.push(confirmed_entry);
    let synchronous = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-dup-confirmed",
            &fixture.prepared,
            &confirmed,
            T0 + 200,
        ),
        "run-dup-confirmed",
        dto::DiagnosticInvariant::PairIdentity,
        Some(confirmed_pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-dup-confirmed",
        dto::DiagnosticInvariant::PairIdentity,
        Some(confirmed_pair_id.as_str()),
        &synchronous,
        T0 + 300,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "run_failed",
            &synchronous.request_id.0,
            Some("run-dup-confirmed"),
            Some(confirmed_pair_id.as_str()),
            "core_output_invalid",
            "core_output_validation",
            "core_output_invariant_failed",
            Some(dto::DiagnosticInvariant::PairIdentity.as_str()),
        ),
        1
    );

    let forged_request = small_request_json("run-dup-forged");
    let forged_fixture = RunFixture::prepare(&forged_request);
    accept_run(&mut store, &token, &forged_request, "run-dup-forged", T0 + 1_000);
    claim_expected(&mut store, "run-dup-forged", T0 + 1_100);
    let forged_pair_id = "pair-unconfirmed-000000";
    assert!(forged_fixture
        .handoff
        .pairs
        .iter()
        .all(|pair| pair.pair_id.as_str() != forged_pair_id));
    let mut forged = forged_fixture.handoff.clone();
    let mut forged_entry = forged.pair_handoffs[0].clone();
    forged_entry.pair_id = forged_pair_id.to_owned();
    forged.pair_handoffs.push(forged_entry.clone());
    forged.pair_handoffs.push(forged_entry);
    let forged_sync = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-dup-forged",
            &forged_fixture.prepared,
            &forged,
            T0 + 1_200,
        ),
        "run-dup-forged",
        dto::DiagnosticInvariant::PairIdentity,
        None,
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-dup-forged",
        dto::DiagnosticInvariant::PairIdentity,
        None,
        &forged_sync,
        T0 + 1_300,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "run_failed",
            &forged_sync.request_id.0,
            Some("run-dup-forged"),
            None,
            "core_output_invalid",
            "core_output_validation",
            "core_output_invariant_failed",
            Some(dto::DiagnosticInvariant::PairIdentity.as_str()),
        ),
        1
    );
    let connection = rusqlite::Connection::open(&database.path).expect("forged row connection");
    let stored_pair: Option<String> = connection
        .query_row(
            "SELECT failure_pair_id FROM queue_runs WHERE run_id = 'run-dup-forged'",
            [],
            |row| row.get(0),
        )
        .expect("forged failure pair");
    assert_eq!(stored_pair, None);
}

#[test]
fn terminal_commit_failure_preserves_confirmed_pair_correlation_and_rolls_back() {
    let database = TempDatabase::new("diag-terminal-commit");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let _owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let request = small_request_json("run-term-commit");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-term-commit", T0);
    claim_expected(&mut store, "run-term-commit", T0 + 100);
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let mut reversed = fixture.handoff.clone();
    let left = reversed.pairs[0].left_submission_id.clone();
    let right = reversed.pairs[0].right_submission_id.clone();
    reversed.pairs[0].left_submission_id = right;
    reversed.pairs[0].right_submission_id = left;

    let reader = rusqlite::Connection::open(&database.path).expect("reader connection");
    reader.execute_batch("BEGIN;").expect("begin reader snapshot");
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM queue_runs", [], |row| row.get(0))
        .expect("hold read lock");
    let synchronous = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-term-commit",
            &fixture.prepared,
            &reversed,
            T0 + 200,
        ),
        "run-term-commit",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
    );
    assert_eq!(synchronous.message, "core output invalid");
    reader.execute_batch("ROLLBACK;").expect("release reader");
    drop(reader);

    let connection = rusqlite::Connection::open(&database.path).expect("row connection");
    let row: (String, Option<String>, Option<String>, Option<String>) = connection
        .query_row(
            "SELECT state, failure_code, failure_pair_id, failure_request_id \
             FROM queue_runs WHERE run_id = 'run-term-commit'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("rolled back failure row");
    assert_eq!(row.0, "running");
    assert_eq!(row.1, None);
    assert_eq!(row.2, None);
    assert_eq!(row.3, None);
    assert_eq!(
        audit_row_count(
            &database.path,
            "run_failed",
            &synchronous.request_id.0,
            Some("run-term-commit"),
            Some(pair_id.as_str()),
            "core_output_invalid",
            "core_output_validation",
            "core_output_invariant_failed",
            Some(dto::DiagnosticInvariant::PairOrientation.as_str()),
        ),
        0
    );
    drop(connection);

    let retried = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-term-commit",
            &fixture.prepared,
            &reversed,
            T0 + 300,
        ),
        "run-term-commit",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
    );
    assert_failed_core_output_run(
        &mut store,
        &token,
        "run-term-commit",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
        &retried,
        T0 + 400,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "run_failed",
            &retried.request_id.0,
            Some("run-term-commit"),
            Some(pair_id.as_str()),
            "core_output_invalid",
            "core_output_validation",
            "core_output_invariant_failed",
            Some(dto::DiagnosticInvariant::PairOrientation.as_str()),
        ),
        1
    );
}

#[test]
fn get_run_corruption_keeps_failure_redacts_authorized_and_conceals_observer() {
    let database = TempDatabase::new("diag-get-run-corrupt");
    let mut store = Store::create(&database.path).expect("file-backed store");
    let owner = create_user(&mut store, Actor::Local, "owner", "owner-pass-1", "member");
    let _observer = create_user(&mut store, Actor::Local, "observer", "observer-pass-1", "member");
    let token = login(&mut store, "owner", "owner-pass-1");
    let observer_token = login(&mut store, "observer", "observer-pass-1");
    let request = small_request_json("run-get-corrupt");
    let fixture = RunFixture::prepare(&request);
    accept_run(&mut store, &token, &request, "run-get-corrupt", T0);
    claim_expected(&mut store, "run-get-corrupt", T0 + 100);
    let pair_id = pair_id_for(&fixture.handoff, "a", "b");
    let mut reversed = fixture.handoff.clone();
    let left = reversed.pairs[0].left_submission_id.clone();
    let right = reversed.pairs[0].right_submission_id.clone();
    reversed.pairs[0].left_submission_id = right;
    reversed.pairs[0].right_submission_id = left;
    let synchronous = assert_core_output_detection(
        results::commit_results(
            &mut store,
            "run-get-corrupt",
            &fixture.prepared,
            &reversed,
            T0 + 200,
        ),
        "run-get-corrupt",
        dto::DiagnosticInvariant::PairOrientation,
        Some(pair_id.as_str()),
    );
    let before = failed_run_snapshot(&database.path, "run-get-corrupt");

    let connection = rusqlite::Connection::open(&database.path).expect("corruption connection");
    connection
        .execute_batch("DROP TRIGGER IF EXISTS queue_runs_preserve_immutable")
        .expect("drop immutable trigger");
    connection
        .execute(
            "UPDATE queue_runs SET payload = ?1 WHERE run_id = 'run-get-corrupt'",
            rusqlite::params![b"{bad payload".as_slice()],
        )
        .expect("corrupt payload only");
    drop(connection);

    let payload_detail = runs::get_run(
        &mut store,
        &token,
        "run-get-corrupt",
        "req-get-payload",
        T0 + 300,
    )
    .expect("payload-only corruption keeps RunDetail readable");
    assert_eq!(payload_detail.state, dto::RunState::Failed);
    let payload_failure = payload_detail.failure.as_ref().expect("stored failure");
    assert_eq!(payload_failure.error.request_id, synchronous.request_id);
    assert_eq!(payload_failure.error.diagnostic, synchronous.diagnostic);
    assert_eq!(
        failed_run_snapshot(&database.path, "run-get-corrupt"),
        before
    );

    let connection = rusqlite::Connection::open(&database.path).expect("metadata connection");
    connection
        .execute(
            "UPDATE queue_runs SET manifest = ?1 WHERE run_id = 'run-get-corrupt'",
            rusqlite::params![b"{bad manifest".as_slice()],
        )
        .expect("corrupt required manifest metadata");
    drop(connection);

    let metadata_detail = expect_detection(runs::get_run(
        &mut store,
        &token,
        "run-get-corrupt",
        "req-get-meta",
        T0 + 400,
    ));
    assert_detection_fields(
        &metadata_detail,
        "internal_error",
        dto::DiagnosticStage::Persistence,
        dto::DiagnosticCause::StorageCorrupt,
        None,
        false,
        Some("run-get-corrupt"),
        None,
    );
    assert_eq!(metadata_detail.message, "internal error");
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-get-meta",
            Some("run-get-corrupt"),
            None,
            "internal_error",
            "persistence",
            "storage_corrupt",
            None,
        ),
        1
    );
    assert_eq!(
        audit_principal_count(
            &database.path,
            "detection_failed",
            "req-get-meta",
            Some(owner.user_id.as_str()),
        ),
        1
    );
    assert_eq!(
        failed_run_snapshot(&database.path, "run-get-corrupt"),
        before
    );

    assert_denied(
        runs::get_run(
            &mut store,
            &observer_token,
            "run-get-corrupt",
            "req-get-observer",
            T0 + 500,
        ),
        Rejection::NotFound,
    );
    assert_eq!(
        audit_row_count(
            &database.path,
            "detection_failed",
            "req-get-observer",
            Some("run-get-corrupt"),
            None,
            "internal_error",
            "persistence",
            "storage_corrupt",
            None,
        ),
        0
    );
    assert_eq!(
        audit_principal_count(
            &database.path,
            "detection_failed",
            "req-get-observer",
            Some(owner.user_id.as_str()),
        ),
        0
    );
    assert_eq!(
        failed_run_snapshot(&database.path, "run-get-corrupt"),
        before
    );
}
