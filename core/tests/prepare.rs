mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{
    DEFAULT_FILE_ID, MAX_FILE_BYTES, MAX_SUBMISSIONS, RUN_ASSIGNMENT, RUN_COHORT, encode,
    input_with, manifest_for, memberships, param, prepared, raw_file, seal, sha256_hex, submission,
    text_file,
};
use homework_core::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, ComparisonMode, CrossCohortAuthorization,
    DetectionError, Exclusion, ExclusionOwner, ExclusionReason, MediaType, PreparedRun, RawFile,
    RunInput, SharedSource, SnapshotFile, Submission,
};

fn submission_owner(id: &str) -> ExclusionOwner {
    ExclusionOwner::Submission(id.into())
}

fn source_owner(id: &str) -> ExclusionOwner {
    ExclusionOwner::SharedSource(id.into())
}

fn owner_key(owner: &ExclusionOwner) -> (u8, &str) {
    match owner {
        ExclusionOwner::Submission(id) => (0, &**id),
        ExclusionOwner::SharedSource(id) => (1, &**id),
    }
}

fn media_type_label(media_type: MediaType) -> &'static str {
    match media_type {
        MediaType::Text => "text",
        MediaType::Code => "code",
        MediaType::Mixed => "mixed",
    }
}

fn reason_label(reason: ExclusionReason) -> &'static str {
    match reason {
        ExclusionReason::Unreadable => "unreadable",
        ExclusionReason::UnsafePath => "unsafe_path",
        ExclusionReason::UnsupportedMedia => "unsupported_media",
        ExclusionReason::Undecodable => "undecodable",
        ExclusionReason::HashMismatch => "hash_mismatch",
        ExclusionReason::Oversized => "oversized",
        ExclusionReason::DuplicateSubmissionId => "duplicate_submission_id",
        ExclusionReason::DuplicateFileId => "duplicate_file_id",
        ExclusionReason::MissingScope => "missing_scope",
        ExclusionReason::UnauthorizedCrossCohort => "unauthorized_cross_cohort",
        ExclusionReason::Other => "other",
    }
}

fn produced_digest(run: &RunInput) -> String {
    match run.produce_input_snapshot_sha256() {
        Ok(digest) => digest,
        Err(error) => panic!("expected snapshot digest production to succeed: {error:?}"),
    }
}

fn prepare_ok(run: RunInput) -> PreparedRun {
    match seal(run).prepare() {
        Ok(prepared) => {
            let digest = match prepared.verify_input_snapshot_sha256() {
                Ok(digest) => digest,
                Err(error) => panic!("prepared run must verify its snapshot digest: {error:?}"),
            };
            assert_eq!(digest, prepared.versions().input_snapshot_sha256);
            prepared
        }
        Err(error) => panic!("expected prepare to succeed: {error:?}"),
    }
}

/// Assert that run-level validation rejects an input consistently through both
/// `produce_input_snapshot_sha256` and `prepare`, never merely because of a
/// stale declared digest.
fn prepare_err(mut run: RunInput) -> DetectionError {
    match run.produce_input_snapshot_sha256() {
        Err(error) => {
            let prepare_error = match run.prepare() {
                Err(prepare_error) => prepare_error,
                Ok(_) => panic!("expected prepare to fail"),
            };
            assert_eq!(prepare_error.code, error.code);
            assert!(!error.code.is_empty());
            assert!(!error.message.is_empty());
            assert!(!prepare_error.message.is_empty());
            error
        }
        Ok(digest) => {
            run.manifest.versions.input_snapshot_sha256 = digest;
            match run.prepare() {
                Err(error) => panic!("expected run rejection before preparation, got {error:?}"),
                Ok(_) => panic!("expected prepare to fail"),
            }
        }
    }
}

fn assert_redacted(error: &DetectionError, markers: &[&str]) {
    assert!(!error.code.is_empty());
    assert!(!error.message.is_empty());
    for marker in markers {
        assert!(
            !error.message.contains(marker),
            "diagnostic leaked marker `{marker}`"
        );
    }
}

fn snapshot_file<'a>(files: &'a [SnapshotFile], file_id: &str) -> Option<&'a SnapshotFile> {
    files.iter().find(|file| file.file_id() == file_id)
}

fn find_exclusion<'a>(
    run: &'a PreparedRun,
    owner: &ExclusionOwner,
    file_id: Option<&str>,
) -> Option<&'a Exclusion> {
    let expected = owner_key(owner);
    run.exclusions().iter().find(|exclusion| {
        owner_key(&exclusion.owner) == expected && exclusion.file_id.as_deref() == file_id
    })
}

fn assert_excluded(
    run: &PreparedRun,
    owner: &ExclusionOwner,
    file_id: &str,
    reason: ExclusionReason,
) {
    let excluded = find_exclusion(run, owner, Some(file_id))
        .unwrap_or_else(|| panic!("expected an exclusion for file {file_id}"));
    assert_eq!(
        excluded.reason, reason,
        "unexpected exclusion reason for {file_id}"
    );
}

fn count_exclusions(run: &PreparedRun, owner: &ExclusionOwner, file_id: Option<&str>) -> usize {
    let expected = owner_key(owner);
    run.exclusions()
        .iter()
        .filter(|exclusion| {
            owner_key(&exclusion.owner) == expected && exclusion.file_id.as_deref() == file_id
        })
        .count()
}

fn canonical_exclusions(run: &PreparedRun) -> Vec<(u8, String, u8, String, String)> {
    let mut rows: Vec<(u8, String, u8, String, String)> = run
        .exclusions()
        .iter()
        .map(|exclusion| {
            let (rank, owner_id) = owner_key(&exclusion.owner);
            let (present, file_id) = match &exclusion.file_id {
                Some(file_id) => (1u8, file_id.clone()),
                None => (0u8, String::new()),
            };
            (
                rank,
                owner_id.to_owned(),
                present,
                file_id,
                reason_label(exclusion.reason).to_owned(),
            )
        })
        .collect();
    rows.sort();
    rows
}

fn snapshot_summary(run: &PreparedRun) -> Vec<String> {
    let mut rows = Vec::new();
    for submission in run.submissions() {
        rows.push(format!(
            "submission|{}|{}|{}",
            submission.submission_id(),
            submission.author_key().unwrap_or(""),
            submission.language().unwrap_or("")
        ));
        for file in submission.files() {
            rows.push(format!(
                "file|submission|{}|{}|{}|{}|{}|{}",
                submission.submission_id(),
                file.file_id(),
                file.filename(),
                media_type_label(*file.media_type()),
                file.content_sha256(),
                file.text()
            ));
        }
    }
    for source in run.sources() {
        rows.push(format!(
            "source|{}|{}|{}|{}",
            source.registry_id(),
            source.provenance(),
            source.cohort_id(),
            source.assignment_id()
        ));
        for file in source.files() {
            rows.push(format!(
                "file|shared_source|{}|{}|{}|{}|{}|{}",
                source.registry_id(),
                file.file_id(),
                file.filename(),
                media_type_label(*file.media_type()),
                file.content_sha256(),
                file.text()
            ));
        }
    }
    rows.sort();
    rows
}

fn valid_input() -> RunInput {
    input_with(
        vec![submission("s1", vec![text_file("f1", b"alpha")])],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    )
}

fn candidate_policy() -> CandidatePolicy {
    CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
            CandidateSignal::EncoderRetrieval,
        ],
        budget_pair_ceiling: Some(100),
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: Some(CandidateIndexSpec {
            version: "index-1".to_owned(),
            parameters: vec![param("nlist", "16")],
        }),
    }
}

fn candidate_input() -> RunInput {
    let mut run = valid_input();
    run.manifest.mode = ComparisonMode::Candidate;
    run.manifest.candidate_policy = Some(candidate_policy());
    run.manifest.versions.candidate_index_version = Some("index-1".to_owned());
    run.manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    run
}

fn cross_cohort_input() -> RunInput {
    input_with(
        vec![submission("s1", Vec::new()), submission("s2", Vec::new())],
        memberships(&[("s1", "cohort-1"), ("s2", "cohort-2")]),
        manifest_for(&["cohort-1", "cohort-2"]),
    )
}

fn cross_cohort_authorization() -> CrossCohortAuthorization {
    CrossCohortAuthorization {
        authorization_id: "auth-1".to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        cohort_ids: vec!["cohort-1".to_owned(), "cohort-2".to_owned()],
        authorized_by: "admin-1".to_owned(),
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
    }
}

fn shared_source(registry_id: &str, cohort_id: &str, files: Vec<RawFile>) -> SharedSource {
    SharedSource {
        registry_id: registry_id.to_owned(),
        provenance: "provided starter".to_owned(),
        cohort_id: cohort_id.to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        files,
    }
}

fn pair_rows(run: &PreparedRun) -> Vec<(String, String, String)> {
    let pairs = match run.exhaustive_pairs() {
        Ok(pairs) => pairs,
        Err(_) => panic!("expected exhaustive pair enumeration to succeed"),
    };
    let mut rows: Vec<(String, String, String)> = pairs
        .map(|pair| {
            (
                pair.pair_id,
                pair.left.submission_id().to_owned(),
                pair.right.submission_id().to_owned(),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn prepares_minimal_run_with_scope_mode_and_versions() {
    let run = prepared(&[("s1", "alpha")]);

    assert_eq!(*run.mode(), ComparisonMode::Exhaustive);
    assert_eq!(run.scope().cohort_id, RUN_COHORT);
    assert_eq!(run.scope().assignment_id, RUN_ASSIGNMENT);
    assert_eq!(run.scope().included_cohort_ids, vec![RUN_COHORT.to_owned()]);
    assert!(run.scope().cross_cohort_authorization_id.is_none());

    assert_eq!(run.versions().tokenizer_revision, "tokenizer-1");
    assert_eq!(run.versions().handoff_version, "handoff-1");
    assert_eq!(run.versions().random_seed, 7);
    assert!(run.versions().calibration_version.is_none());

    assert_eq!(run.submissions().len(), 1);
    assert_eq!(run.submissions()[0].submission_id(), "s1");
    assert_eq!(run.submissions()[0].files().len(), 1);
    let file = &run.submissions()[0].files()[0];
    assert_eq!(file.file_id(), "f1");
    assert_eq!(file.filename(), "essay.txt");
    assert_eq!(*file.media_type(), MediaType::Text);
    assert_eq!(file.text(), "alpha");
    assert!(run.sources().is_empty());
    assert!(run.exclusions().is_empty());
}

#[test]
fn common_prepared_helper_builds_real_prepared_run() {
    let run = prepared(&[("s2", "second body"), ("s1", "first body")]);
    let ids: Vec<&str> = run
        .submissions()
        .iter()
        .map(|submission| submission.submission_id())
        .collect();
    assert_eq!(ids, vec!["s1", "s2"]);
    assert_eq!(run.submissions()[0].files()[0].text(), "first body");
    assert_eq!(run.submissions()[1].files()[0].text(), "second body");
    for submission in run.submissions() {
        let file = &submission.files()[0];
        assert_eq!(file.file_id(), DEFAULT_FILE_ID);
        assert_eq!(*file.media_type(), MediaType::Text);
        assert_eq!(file.content_sha256(), sha256_hex(file.text().as_bytes()));
    }
    assert_eq!(
        run.verify_input_snapshot_sha256(),
        Ok(run.versions().input_snapshot_sha256.clone())
    );
    assert!(run.exclusions().is_empty());
}

#[test]
fn rejects_missing_manifest_fields() {
    let cases: Vec<(&str, Box<dyn Fn(&mut RunInput)>)> = vec![
        (
            "schema version",
            Box::new(|run| run.manifest.schema_version.clear()),
        ),
        (
            "policy version",
            Box::new(|run| run.manifest.policy_version.clear()),
        ),
        ("run id", Box::new(|run| run.manifest.run_id.clear())),
        ("cohort id", Box::new(|run| run.manifest.cohort_id.clear())),
        (
            "assignment id",
            Box::new(|run| run.manifest.assignment_id.clear()),
        ),
        (
            "empty comparison scope",
            Box::new(|run| run.manifest.comparison_scope.cohort_ids.clear()),
        ),
        (
            "empty cohort identifier in scope",
            Box::new(|run| run.manifest.comparison_scope.cohort_ids = vec![String::new()]),
        ),
        (
            "cohort outside comparison scope",
            Box::new(|run| run.manifest.cohort_id = "cohort-other".to_owned()),
        ),
        (
            "duplicate cohort identifier in scope",
            Box::new(|run| {
                run.manifest.comparison_scope.cohort_ids =
                    vec![RUN_COHORT.to_owned(), RUN_COHORT.to_owned()];
            }),
        ),
        (
            "empty submission identifier",
            Box::new(|run| run.submissions[0].submission_id.clear()),
        ),
        (
            "duplicate submission identifier",
            Box::new(|run| run.submissions.push(submission("s1", Vec::new()))),
        ),
        (
            "missing submissions",
            Box::new(|run| run.submissions.clear()),
        ),
    ];

    for (label, mutate) in cases {
        let mut run = valid_input();
        mutate(&mut run);
        let _ = prepare_err(run);
        assert!(!label.is_empty());
    }
}

#[test]
fn rejects_incomplete_or_malformed_version_manifest() {
    let cases: Vec<(&str, Box<dyn Fn(&mut RunInput)>)> = vec![
        (
            "empty encoder artifact hash",
            Box::new(|run| run.manifest.versions.encoder_artifact_sha256.clear()),
        ),
        (
            "malformed encoder artifact hash",
            Box::new(|run| run.manifest.versions.encoder_artifact_sha256 = "Z".repeat(64)),
        ),
        (
            "missing pipeline version",
            Box::new(|run| run.manifest.versions.pipeline_version.clear()),
        ),
        (
            "missing normalization versions",
            Box::new(|run| run.manifest.versions.normalization_versions.clear()),
        ),
        (
            "empty normalization version",
            Box::new(|run| {
                run.manifest.versions.normalization_versions = vec![String::new()];
            }),
        ),
        (
            "missing chunking version",
            Box::new(|run| run.manifest.versions.chunking_version.clear()),
        ),
        (
            "missing encoder artifact id",
            Box::new(|run| run.manifest.versions.encoder_artifact_id.clear()),
        ),
        (
            "missing tokenizer revision",
            Box::new(|run| run.manifest.versions.tokenizer_revision.clear()),
        ),
        (
            "missing threshold policy version",
            Box::new(|run| run.manifest.versions.threshold_policy_version.clear()),
        ),
        (
            "missing configuration version",
            Box::new(|run| run.manifest.versions.configuration_version.clear()),
        ),
        (
            "missing runtime version",
            Box::new(|run| run.manifest.versions.runtime_version.clear()),
        ),
        (
            "missing handoff version",
            Box::new(|run| run.manifest.versions.handoff_version.clear()),
        ),
        (
            "blank declared calibration version",
            Box::new(|run| run.manifest.versions.calibration_version = Some(String::new())),
        ),
        (
            "candidate policy in exhaustive mode",
            Box::new(|run| run.manifest.candidate_policy = Some(candidate_policy())),
        ),
        (
            "candidate index version in exhaustive mode",
            Box::new(|run| {
                run.manifest.versions.candidate_index_version = Some("index-1".to_owned());
            }),
        ),
        (
            "candidate index parameters in exhaustive mode",
            Box::new(|run| {
                run.manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
            }),
        ),
    ];

    for (label, mutate) in cases {
        let mut run = valid_input();
        mutate(&mut run);
        let _ = prepare_err(run);
        assert!(!label.is_empty());
    }
}

#[test]
fn producer_ignores_malformed_declared_digest_while_prepare_rejects() {
    let marker = "alpha";
    let base64 = encode(marker.as_bytes());
    let baseline = produced_digest(&valid_input());
    let malformed = [
        String::new(),
        "abcd".to_owned(),
        baseline.to_uppercase(),
        "z".repeat(64),
        format!(" {baseline} "),
    ];
    for declared in malformed {
        let mut run = valid_input();
        run.manifest.versions.input_snapshot_sha256 = declared.clone();
        assert_eq!(
            produced_digest(&run),
            baseline,
            "producer must ignore declared digest `{declared}`"
        );
        let error = match run.prepare() {
            Err(error) => error,
            Ok(_) => panic!("expected prepare to reject declared digest `{declared}`"),
        };
        assert_eq!(error.code, "invalid_version_hash");
        assert_redacted(&error, &[marker, base64.as_str()]);
    }
}

#[test]
fn rejects_incomplete_candidate_mode_configuration() {
    let cases: Vec<(&str, Box<dyn Fn(&mut RunInput)>)> = vec![
        (
            "missing candidate policy",
            Box::new(|run| run.manifest.candidate_policy = None),
        ),
        (
            "single candidate signal",
            Box::new(|run| {
                run.manifest
                    .candidate_policy
                    .as_mut()
                    .unwrap()
                    .signals
                    .truncate(1);
            }),
        ),
        (
            "duplicate candidate signals",
            Box::new(|run| {
                run.manifest.candidate_policy.as_mut().unwrap().signals =
                    vec![CandidateSignal::ExactHash, CandidateSignal::ExactHash];
            }),
        ),
        (
            "missing candidate index version",
            Box::new(|run| run.manifest.versions.candidate_index_version = None),
        ),
        (
            "empty candidate index version",
            Box::new(|run| {
                run.manifest.versions.candidate_index_version = Some(String::new());
            }),
        ),
        (
            "empty approximate index version",
            Box::new(|run| {
                run.manifest
                    .candidate_policy
                    .as_mut()
                    .unwrap()
                    .approximate_index
                    .as_mut()
                    .unwrap()
                    .version
                    .clear();
            }),
        ),
    ];

    for (label, mutate) in cases {
        let mut run = candidate_input();
        mutate(&mut run);
        let _ = prepare_err(run);
        assert!(!label.is_empty());
    }
}

#[test]
fn candidate_policy_requires_pinned_blocking_policy_version() {
    let mut run = candidate_input();
    run.manifest
        .candidate_policy
        .as_mut()
        .unwrap()
        .blocking_policy_version
        .clear();
    let error = prepare_err(run);
    assert_eq!(error.code, "missing_version");

    let mut run = candidate_input();
    run.manifest
        .candidate_policy
        .as_mut()
        .unwrap()
        .blocking_policy_version = "blocking-1".to_owned();
    let error = prepare_err(run);
    assert_eq!(error.code, "incoherent_candidate_mode");
}

#[test]
fn candidate_budget_must_contain_mandatory_exact_duplicate_pairs() {
    let marker = "mandatory exact duplicate body";
    let base64 = encode(marker.as_bytes());
    let mut run = candidate_input();
    run.submissions = vec![
        submission("s1", vec![text_file("f1", marker.as_bytes())]),
        submission("s2", vec![text_file("f1", marker.as_bytes())]),
        submission("s3", vec![text_file("f1", marker.as_bytes())]),
    ];
    run.trusted_context.submission_cohorts =
        memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT), ("s3", RUN_COHORT)]);
    run.manifest
        .candidate_policy
        .as_mut()
        .unwrap()
        .budget_pair_ceiling = Some(2);
    let error = prepare_err(run.clone());
    assert_eq!(error.code, "candidate_budget_below_mandatory");
    assert_redacted(&error, &[marker, base64.as_str()]);

    run.manifest
        .candidate_policy
        .as_mut()
        .unwrap()
        .budget_pair_ceiling = Some(3);
    let prepared = prepare_ok(run);
    assert_eq!(prepared.submissions().len(), 3);
    assert_eq!(*prepared.mode(), ComparisonMode::Candidate);
}

#[test]
fn rejects_missing_or_out_of_scope_trusted_membership() {
    let mut run = valid_input();
    run.trusted_context.submission_cohorts.clear();
    let _ = prepare_err(run);

    let mut run = valid_input();
    run.trusted_context
        .submission_cohorts
        .insert("s1".to_owned(), "cohort-other".to_owned());
    let _ = prepare_err(run);

    let mut run = valid_input();
    run.trusted_context
        .submission_cohorts
        .insert("ghost".to_owned(), "cohort-other".to_owned());
    let _ = prepare_err(run);

    let mut run = valid_input();
    run.submissions.push(submission("s2", Vec::new()));
    let _ = prepare_err(run);
}

#[test]
fn rejects_forged_or_mismatched_cross_cohort_approval() {
    let mut run = cross_cohort_input();
    run.manifest.comparison_scope.cross_cohort_authorized = true;
    let _ = prepare_err(run);

    let run = cross_cohort_input();
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.assignment_id = "assignment-other".to_owned();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids = vec!["cohort-1".to_owned()];
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids.push("cohort-3".to_owned());
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids.push("cohort-1".to_owned());
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.authorized_by.clear();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.authorization_id.clear();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let _ = prepare_err(run);

    let mut run = cross_cohort_input();
    run.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
    run.trusted_context
        .submission_cohorts
        .insert("s2".to_owned(), "cohort-1".to_owned());
    let _ = prepare_err(run);
}

#[test]
fn accepts_exact_cross_cohort_approval_and_request_flag_is_not_authority() {
    let mut run = cross_cohort_input();
    run.manifest.comparison_scope.cross_cohort_authorized = false;
    run.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
    run.manifest.shared_sources = vec![shared_source(
        "starter-c2",
        "cohort-2",
        vec![text_file("sf", b"starter")],
    )];
    let prepared = prepare_ok(run);

    assert_eq!(
        prepared.scope().cross_cohort_authorization_id.as_deref(),
        Some("auth-1")
    );
    assert_eq!(
        prepared.scope().included_cohort_ids,
        vec!["cohort-1".to_owned(), "cohort-2".to_owned()]
    );
    assert_eq!(prepared.scope().cohort_id, "cohort-1");
    assert_eq!(prepared.scope().assignment_id, RUN_ASSIGNMENT);
    assert_eq!(prepared.sources().len(), 1);
    assert_eq!(prepared.sources()[0].registry_id(), "starter-c2");

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids.reverse();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    let prepared = prepare_ok(run);
    assert_eq!(prepared.sources().len(), 0);
}

#[test]
fn isolates_file_defects_and_keeps_valid_files() {
    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("good-text", b"hello"),
            raw_file("good-code", "main.rs", MediaType::Code, b"fn main() {}"),
            raw_file("bad-parent", "../escape.txt", MediaType::Text, b"escape"),
            raw_file("bad-absolute", "/etc/passwd", MediaType::Text, b"absolute"),
            raw_file("bad-control", "bad\u{0}.txt", MediaType::Text, b"control"),
            RawFile {
                file_id: "bad-base64".to_owned(),
                filename: "broken.txt".to_owned(),
                media_type: MediaType::Text,
                content_base64: "not-base64!!".to_owned(),
                content_sha256: sha256_hex(b"broken"),
            },
            RawFile {
                file_id: "bad-unpadded".to_owned(),
                filename: "unpadded.txt".to_owned(),
                media_type: MediaType::Text,
                content_base64: "aGVsbG8".to_owned(),
                content_sha256: sha256_hex(b"hello"),
            },
        ],
    )];

    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].file_id(), "good-text");
    assert_eq!(files[1].file_id(), "good-code");
    assert_eq!(files[1].text(), "fn main() {}");
    let owner = submission_owner("s1");
    assert_excluded(&prepared, &owner, "bad-parent", ExclusionReason::UnsafePath);
    assert_excluded(
        &prepared,
        &owner,
        "bad-absolute",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        &owner,
        "bad-control",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        &owner,
        "bad-base64",
        ExclusionReason::Undecodable,
    );
    assert_excluded(
        &prepared,
        &owner,
        "bad-unpadded",
        ExclusionReason::Undecodable,
    );
    assert_eq!(prepared.exclusions().len(), 5);
}

#[test]
fn verifies_lowercase_sha256_and_rejects_mismatches() {
    let content = "café\nnaïve".as_bytes();
    let good_hash = sha256_hex(content);
    let mut run = valid_input();
    run.submissions[0].files = vec![
        raw_file("good", "utf8.txt", MediaType::Text, content),
        RawFile {
            file_id: "mismatch".to_owned(),
            filename: "mismatch.txt".to_owned(),
            media_type: MediaType::Text,
            content_base64: encode(content),
            content_sha256: sha256_hex(b"different"),
        },
        RawFile {
            file_id: "uppercase".to_owned(),
            filename: "uppercase.txt".to_owned(),
            media_type: MediaType::Text,
            content_base64: encode(content),
            content_sha256: good_hash.to_uppercase(),
        },
        RawFile {
            file_id: "short".to_owned(),
            filename: "short.txt".to_owned(),
            media_type: MediaType::Text,
            content_base64: encode(content),
            content_sha256: good_hash[..63].to_owned(),
        },
    ];

    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.file_id(), "good");
    assert_eq!(file.filename(), "utf8.txt");
    assert_eq!(*file.media_type(), MediaType::Text);
    assert_eq!(file.text(), "café\nnaïve");
    assert_eq!(file.text().as_bytes(), content);
    assert_eq!(file.content_sha256(), good_hash);
    let owner = submission_owner("s1");
    assert_excluded(&prepared, &owner, "mismatch", ExclusionReason::HashMismatch);
    assert_excluded(
        &prepared,
        &owner,
        "uppercase",
        ExclusionReason::HashMismatch,
    );
    assert_excluded(&prepared, &owner, "short", ExclusionReason::HashMismatch);
    assert_eq!(prepared.exclusions().len(), 3);
}

#[test]
fn enforces_decoded_byte_limit_boundary_without_truncation() {
    let at_limit = vec![b'a'; MAX_FILE_BYTES];
    let over_limit = vec![b'b'; MAX_FILE_BYTES + 1];
    let utf8_at_limit = "é".repeat(MAX_FILE_BYTES / 2);
    let utf8_over_limit = "é".repeat(MAX_FILE_BYTES / 2 + 1);
    assert_eq!(utf8_at_limit.len(), MAX_FILE_BYTES);
    assert!(utf8_over_limit.len() > MAX_FILE_BYTES);

    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("empty", b""),
            text_file("at-limit", &at_limit),
            text_file("over-limit", &over_limit),
            raw_file(
                "utf8-at-limit",
                "utf8-at-limit.txt",
                MediaType::Text,
                utf8_at_limit.as_bytes(),
            ),
            raw_file(
                "utf8-over-limit",
                "utf8-over-limit.txt",
                MediaType::Text,
                utf8_over_limit.as_bytes(),
            ),
        ],
    )];

    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 3);
    let empty = snapshot_file(files, "empty").unwrap();
    assert_eq!(empty.text(), "");
    assert_eq!(empty.decoded_byte_length(), 0);
    let at_limit_file = snapshot_file(files, "at-limit").unwrap();
    assert_eq!(at_limit_file.text().as_bytes(), at_limit.as_slice());
    assert_eq!(at_limit_file.text().len(), MAX_FILE_BYTES);
    assert_eq!(at_limit_file.decoded_byte_length(), MAX_FILE_BYTES);
    let utf8_at = snapshot_file(files, "utf8-at-limit").unwrap();
    assert_eq!(utf8_at.text().as_bytes(), utf8_at_limit.as_bytes());
    assert_eq!(utf8_at.text().len(), MAX_FILE_BYTES);
    assert_eq!(utf8_at.decoded_byte_length(), MAX_FILE_BYTES);
    let owner = submission_owner("s1");
    assert_excluded(&prepared, &owner, "over-limit", ExclusionReason::Oversized);
    assert_excluded(
        &prepared,
        &owner,
        "utf8-over-limit",
        ExclusionReason::Oversized,
    );
    assert!(snapshot_file(files, "over-limit").is_none());
    assert!(snapshot_file(files, "utf8-over-limit").is_none());
    assert_eq!(prepared.exclusions().len(), 2);
}

#[test]
fn oversized_precedes_duplicate_and_unsafe_path_defects() {
    let oversized = vec![b'o'; MAX_FILE_BYTES + 1];
    let oversized_base64 = encode(&oversized);
    let oversized_hash = sha256_hex(&oversized);
    let big = |file_id: &str, filename: &str| RawFile {
        file_id: file_id.to_owned(),
        filename: filename.to_owned(),
        media_type: MediaType::Text,
        content_base64: oversized_base64.clone(),
        content_sha256: oversized_hash.clone(),
    };

    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("good", b"small"),
            big("dup-over", "essay.txt"),
            big("dup-over", "essay.txt"),
            big("unsafe-over", "../escape.txt"),
            text_file("dup-small", b"a"),
            text_file("dup-small", b"b"),
            raw_file("unsafe-small", "../escape.txt", MediaType::Text, b"c"),
        ],
    )];
    run.manifest.shared_sources = vec![shared_source(
        "starter",
        RUN_COHORT,
        vec![big("src-unsafe-over", "../starter.txt")],
    )];

    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_id(), "good");
    assert!(prepared.sources()[0].files().is_empty());

    let submission = submission_owner("s1");
    assert_excluded(
        &prepared,
        &submission,
        "dup-over",
        ExclusionReason::Oversized,
    );
    assert_eq!(
        count_exclusions(&prepared, &submission, Some("dup-over")),
        2
    );
    assert_excluded(
        &prepared,
        &submission,
        "unsafe-over",
        ExclusionReason::Oversized,
    );
    assert_excluded(
        &prepared,
        &submission,
        "dup-small",
        ExclusionReason::DuplicateFileId,
    );
    assert_eq!(
        count_exclusions(&prepared, &submission, Some("dup-small")),
        2
    );
    assert_excluded(
        &prepared,
        &submission,
        "unsafe-small",
        ExclusionReason::UnsafePath,
    );
    let source = source_owner("starter");
    assert_excluded(
        &prepared,
        &source,
        "src-unsafe-over",
        ExclusionReason::Oversized,
    );
    assert_eq!(prepared.exclusions().len(), 7);
}

#[test]
fn isolates_invalid_utf8_without_replacement() {
    let invalid = &[b'f', 0x80, b'f'];
    let mut run = valid_input();
    run.submissions[0].files = vec![
        raw_file("text-invalid", "text.txt", MediaType::Text, invalid),
        raw_file("code-invalid", "code.rs", MediaType::Code, invalid),
        raw_file(
            "valid-utf8",
            "valid.txt",
            MediaType::Text,
            "π≈3.14".as_bytes(),
        ),
    ];

    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_id(), "valid-utf8");
    assert_eq!(files[0].text(), "π≈3.14");
    assert!(!files[0].text().contains('\u{fffd}'));
    let owner = submission_owner("s1");
    assert_excluded(
        &prepared,
        &owner,
        "text-invalid",
        ExclusionReason::Undecodable,
    );
    assert_excluded(
        &prepared,
        &owner,
        "code-invalid",
        ExclusionReason::Undecodable,
    );
    assert_eq!(prepared.exclusions().len(), 2);
}

#[test]
fn snapshots_in_scope_shared_sources_and_isolates_source_files() {
    let good: &[u8] = b"pub fn start() {}";
    let oversized = vec![b'x'; MAX_FILE_BYTES + 1];
    let mut run = valid_input();
    run.manifest.shared_sources = vec![shared_source(
        "starter-1",
        RUN_COHORT,
        vec![
            raw_file("starter-main", "starter/main.rs", MediaType::Code, good),
            RawFile {
                file_id: "starter-bad-hash".to_owned(),
                filename: "starter/bad.txt".to_owned(),
                media_type: MediaType::Text,
                content_base64: encode(b"starter"),
                content_sha256: sha256_hex(b"wrong"),
            },
            raw_file(
                "starter-oversized",
                "starter/big.txt",
                MediaType::Text,
                &oversized,
            ),
        ],
    )];

    let prepared = prepare_ok(run);
    assert_eq!(prepared.sources().len(), 1);
    let source = &prepared.sources()[0];
    assert_eq!(source.registry_id(), "starter-1");
    assert_eq!(source.files().len(), 1);
    assert_eq!(source.files()[0].file_id(), "starter-main");
    assert_eq!(source.files()[0].text().as_bytes(), good);
    let owner = source_owner("starter-1");
    assert_excluded(
        &prepared,
        &owner,
        "starter-bad-hash",
        ExclusionReason::HashMismatch,
    );
    assert_excluded(
        &prepared,
        &owner,
        "starter-oversized",
        ExclusionReason::Oversized,
    );
    assert_eq!(prepared.exclusions().len(), 2);
}

#[test]
fn rejects_out_of_scope_or_invalid_shared_sources() {
    let mut run = valid_input();
    let mut source = shared_source("starter-1", RUN_COHORT, vec![text_file("sf", b"starter")]);
    source.assignment_id = "assignment-other".to_owned();
    run.manifest.shared_sources = vec![source];
    let _ = prepare_err(run);

    let mut run = valid_input();
    run.manifest.shared_sources = vec![shared_source(
        "starter-1",
        "cohort-other",
        vec![text_file("sf", b"starter")],
    )];
    let _ = prepare_err(run);

    let mut run = valid_input();
    run.manifest.shared_sources = vec![
        shared_source("starter-1", RUN_COHORT, Vec::new()),
        shared_source("starter-1", RUN_COHORT, Vec::new()),
    ];
    let _ = prepare_err(run);

    let mut run = valid_input();
    let mut source = shared_source("starter-1", RUN_COHORT, Vec::new());
    source.provenance.clear();
    run.manifest.shared_sources = vec![source];
    let _ = prepare_err(run);
}

#[test]
fn retains_duplicate_content_across_owners_and_isolates_duplicate_file_ids() {
    let content = b"identical bytes";
    let mut run = input_with(
        vec![
            submission(
                "s1",
                vec![
                    raw_file("a", "a.txt", MediaType::Text, content),
                    raw_file("b", "b.txt", MediaType::Text, content),
                    raw_file("dup", "dup1.txt", MediaType::Text, b"first"),
                    raw_file("dup", "dup2.txt", MediaType::Text, b"second"),
                    raw_file("shared", "shared.txt", MediaType::Text, b"unique"),
                ],
            ),
            submission(
                "s2",
                vec![
                    raw_file("a", "a.txt", MediaType::Text, content),
                    raw_file("shared", "shared.txt", MediaType::Text, b"other"),
                ],
            ),
        ],
        memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    run.manifest.shared_sources = vec![
        shared_source(
            "starter-1",
            RUN_COHORT,
            vec![raw_file(
                "shared",
                "shared.txt",
                MediaType::Text,
                b"starter",
            )],
        ),
        shared_source(
            "starter-2",
            RUN_COHORT,
            vec![
                raw_file("dup-src", "one.txt", MediaType::Text, b"one"),
                raw_file("dup-src", "two.txt", MediaType::Text, b"two"),
            ],
        ),
    ];

    let prepared = prepare_ok(run);
    let s1 = &prepared.submissions()[0];
    let s2 = &prepared.submissions()[1];
    assert_eq!(s1.submission_id(), "s1");
    assert_eq!(s2.submission_id(), "s2");
    assert_eq!(s1.files().len(), 3);
    assert_eq!(s2.files().len(), 2);

    for (owner, file_id) in [
        (&s1.files()[0], "a"),
        (&s1.files()[1], "b"),
        (&s2.files()[0], "a"),
    ] {
        assert_eq!(owner.file_id(), file_id);
        assert_eq!(owner.text(), "identical bytes");
        assert_eq!(owner.content_sha256(), sha256_hex(content));
    }
    assert_eq!(
        snapshot_file(s1.files(), "shared").unwrap().text(),
        "unique"
    );
    assert_eq!(snapshot_file(s2.files(), "shared").unwrap().text(), "other");
    assert_eq!(prepared.sources().len(), 2);
    assert_eq!(prepared.sources()[0].registry_id(), "starter-1");
    assert_eq!(
        snapshot_file(prepared.sources()[0].files(), "shared")
            .unwrap()
            .text(),
        "starter"
    );
    assert_eq!(prepared.sources()[1].registry_id(), "starter-2");
    assert!(prepared.sources()[1].files().is_empty());

    let s1_owner = submission_owner("s1");
    assert_excluded(
        &prepared,
        &s1_owner,
        "dup",
        ExclusionReason::DuplicateFileId,
    );
    assert_eq!(count_exclusions(&prepared, &s1_owner, Some("dup")), 2);
    let source_owner_id = source_owner("starter-2");
    assert_excluded(
        &prepared,
        &source_owner_id,
        "dup-src",
        ExclusionReason::DuplicateFileId,
    );
    assert_eq!(
        count_exclusions(&prepared, &source_owner_id, Some("dup-src")),
        2
    );
    assert_eq!(prepared.exclusions().len(), 4);
}

#[test]
fn enumerates_deterministic_unordered_pairs_including_empty_submissions() {
    let run = input_with(
        vec![
            submission("s3", Vec::new()),
            submission("s1", vec![text_file("f1", b"same")]),
            submission(
                "s4",
                vec![raw_file("bad", "bad.txt", MediaType::Text, &[0xffu8])],
            ),
            submission("s2", vec![text_file("f2", b"same")]),
        ],
        memberships(&[
            ("s1", RUN_COHORT),
            ("s2", RUN_COHORT),
            ("s3", RUN_COHORT),
            ("s4", RUN_COHORT),
        ]),
        manifest_for(&[RUN_COHORT]),
    );

    let prepared = prepare_ok(run);
    let ids: Vec<&str> = prepared
        .submissions()
        .iter()
        .map(|submission| submission.submission_id())
        .collect();
    assert_eq!(ids, vec!["s1", "s2", "s3", "s4"]);
    assert!(prepared.submissions()[2].files().is_empty());
    assert!(prepared.submissions()[3].files().is_empty());
    assert_excluded(
        &prepared,
        &submission_owner("s4"),
        "bad",
        ExclusionReason::Undecodable,
    );

    let rows = pair_rows(&prepared);
    assert_eq!(rows.len(), 6);
    let mut pair_ids = BTreeSet::new();
    let mut unordered_pairs = BTreeSet::new();
    for (pair_id, left, right) in &rows {
        assert_eq!(pair_id.len(), 64);
        assert!(
            pair_id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_ne!(left, right);
        assert!(left < right);
        assert!(pair_ids.insert(pair_id.clone()));
        assert!(unordered_pairs.insert((left.clone(), right.clone())));
    }
    assert_eq!(pair_ids.len(), 6);
    assert_eq!(unordered_pairs.len(), 6);
}

#[test]
fn same_content_distinct_submissions_keep_distinct_pairs() {
    let content = b"copied paragraph";
    let run = input_with(
        vec![
            submission("A", vec![text_file("f", content)]),
            submission("B", vec![text_file("f", content)]),
            submission("C", vec![text_file("f", content)]),
        ],
        memberships(&[("A", RUN_COHORT), ("B", RUN_COHORT), ("C", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );

    let prepared = prepare_ok(run);
    let file_count: usize = prepared
        .submissions()
        .iter()
        .map(|submission| submission.files().len())
        .sum();
    assert_eq!(file_count, 3);
    for submission in prepared.submissions() {
        assert_eq!(submission.files()[0].text(), "copied paragraph");
        assert_eq!(submission.files()[0].content_sha256(), sha256_hex(content));
    }

    let rows = pair_rows(&prepared);
    assert_eq!(rows.len(), 3);
    let pair_ids: BTreeSet<_> = rows.iter().map(|(pair_id, _, _)| pair_id.clone()).collect();
    assert_eq!(pair_ids.len(), 3);
    let endpoints: BTreeSet<_> = rows
        .iter()
        .map(|(_, left, right)| (left.clone(), right.clone()))
        .collect();
    assert_eq!(
        endpoints,
        BTreeSet::from([
            ("A".to_owned(), "B".to_owned()),
            ("A".to_owned(), "C".to_owned()),
            ("B".to_owned(), "C".to_owned()),
        ])
    );
}

#[test]
fn pair_identity_is_invariant_to_submission_and_scope_order() {
    let content = b"same";
    let submissions = vec![
        submission("s1", vec![text_file("f", content)]),
        submission("s2", vec![text_file("f", content)]),
        submission("s3", Vec::new()),
    ];
    let members = memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT), ("s3", RUN_COHORT)]);

    let forward = prepare_ok(input_with(
        submissions.clone(),
        members.clone(),
        manifest_for(&[RUN_COHORT]),
    ));
    let reversed_submissions: Vec<Submission> = submissions.iter().cloned().rev().collect();
    let reversed = prepare_ok(input_with(
        reversed_submissions,
        members,
        manifest_for(&[RUN_COHORT]),
    ));
    assert_eq!(pair_rows(&forward), pair_rows(&reversed));

    let authorization = cross_cohort_authorization();
    let ordered_scope = prepare_ok({
        let mut run = cross_cohort_input();
        run.trusted_context.cross_cohort_authorization = Some(authorization.clone());
        run
    });
    let reversed_scope = prepare_ok({
        let mut run = cross_cohort_input();
        run.manifest.comparison_scope.cohort_ids =
            vec!["cohort-2".to_owned(), "cohort-1".to_owned()];
        run.trusted_context.cross_cohort_authorization = Some(authorization);
        run
    });
    assert_eq!(
        reversed_scope.scope().included_cohort_ids,
        vec!["cohort-1".to_owned(), "cohort-2".to_owned()]
    );
    assert_eq!(pair_rows(&ordered_scope), pair_rows(&reversed_scope));
}

#[test]
fn candidate_mode_prepares_separately_and_rejects_exhaustive_enumeration() {
    let mut run = candidate_input();
    run.submissions.push(submission("s2", Vec::new()));
    run.trusted_context
        .submission_cohorts
        .insert("s2".to_owned(), RUN_COHORT.to_owned());

    let prepared = prepare_ok(run);
    assert_eq!(*prepared.mode(), ComparisonMode::Candidate);
    assert_eq!(
        prepared.versions().candidate_index_version.as_deref(),
        Some("index-1")
    );
    assert_eq!(
        prepared.versions().candidate_index_parameters,
        vec![param("nlist", "16")]
    );
    assert_eq!(prepared.submissions().len(), 2);
    assert!(prepared.exhaustive_pairs().is_err());
}

#[test]
fn allows_singleton_run_and_rejects_empty_submission_list() {
    let run = input_with(
        vec![submission("only", Vec::new())],
        memberships(&[("only", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    let prepared = prepare_ok(run);
    assert_eq!(prepared.submissions().len(), 1);
    assert_eq!(prepared.submissions()[0].submission_id(), "only");
    let pair_count = match prepared.exhaustive_pairs() {
        Ok(pairs) => pairs.count(),
        Err(_) => panic!("expected exhaustive enumeration in exhaustive mode"),
    };
    assert_eq!(pair_count, 0);

    let mut empty = valid_input();
    empty.submissions.clear();
    let _ = prepare_err(empty);
}

#[test]
fn diagnostics_and_exclusions_are_static_and_redacted() {
    let marker = "confidential-student-marker";
    let base64 = encode(marker.as_bytes());
    let mut run = valid_input();
    run.submissions[0].files = vec![RawFile {
        file_id: "leaky".to_owned(),
        filename: format!("../{marker}.txt"),
        media_type: MediaType::Text,
        content_base64: base64.clone(),
        content_sha256: sha256_hex(marker.as_bytes()),
    }];

    let prepared = prepare_ok(run);
    assert_eq!(prepared.exclusions().len(), 1);
    assert_excluded(
        &prepared,
        &submission_owner("s1"),
        "leaky",
        ExclusionReason::UnsafePath,
    );
    for exclusion in prepared.exclusions() {
        assert!(!exclusion.message.is_empty());
        assert!(!exclusion.message.contains(marker));
        assert!(!exclusion.message.contains(base64.as_str()));
    }
    let debug = format!("{prepared:?}");
    assert!(!debug.contains(marker));
    assert!(!debug.contains(base64.as_str()));

    let mut run = valid_input();
    run.submissions[0].files = vec![raw_file(
        "f1",
        "essay.txt",
        MediaType::Text,
        marker.as_bytes(),
    )];
    run.submissions[0].submission_id.clear();
    let error = prepare_err(run);
    assert_redacted(&error, &[marker, base64.as_str()]);
}

#[test]
fn enforces_submission_count_limit_before_acceptance() {
    let submissions: Vec<Submission> = (0..MAX_SUBMISSIONS)
        .map(|index| submission(&format!("submission-{index:03}"), Vec::new()))
        .collect();
    let cohorts: BTreeMap<String, String> = submissions
        .iter()
        .map(|submission| (submission.submission_id.clone(), RUN_COHORT.to_owned()))
        .collect();
    let accepted = prepare_ok(input_with(
        submissions.clone(),
        cohorts.clone(),
        manifest_for(&[RUN_COHORT]),
    ));
    assert_eq!(accepted.submissions().len(), MAX_SUBMISSIONS);
    drop(accepted);

    let extra_id = "confidential-extra-submission";
    let marker = "confidential-extra-marker";
    let base64 = encode(marker.as_bytes());
    let mut too_many = submissions;
    too_many.push(submission(
        extra_id,
        vec![text_file("f1", marker.as_bytes())],
    ));
    let mut cohorts = cohorts;
    cohorts.insert(extra_id.to_owned(), RUN_COHORT.to_owned());
    let error = prepare_err(input_with(too_many, cohorts, manifest_for(&[RUN_COHORT])));
    assert_eq!(error.code, "submission_limit_exceeded");
    assert_redacted(&error, &[extra_id, marker, base64.as_str()]);
}

fn aggregate_limit_input(with_extra: bool) -> RunInput {
    let block = vec![b'A'; MAX_FILE_BYTES];
    let block_base64 = encode(&block);
    let block_hash = sha256_hex(&block);
    let big_file = |file_id: &str, filename: &str| RawFile {
        file_id: file_id.to_owned(),
        filename: filename.to_owned(),
        media_type: MediaType::Text,
        content_base64: block_base64.clone(),
        content_sha256: block_hash.clone(),
    };

    let mut submission_files = Vec::new();
    for index in 0..13 {
        submission_files.push(big_file(&format!("ok-{index:02}"), "essay.txt"));
    }
    submission_files.push(big_file("unsafe", "../escape.txt"));
    submission_files.push(big_file("dup", "duplicate.txt"));
    submission_files.push(big_file("dup", "duplicate.txt"));
    submission_files.push(RawFile {
        file_id: "malformed".to_owned(),
        filename: "malformed.txt".to_owned(),
        media_type: MediaType::Text,
        content_base64: "not-base64!!".to_owned(),
        content_sha256: sha256_hex(b"malformed"),
    });
    if with_extra {
        submission_files.push(text_file("over", b"confidential-over-limit-content"));
    }

    let mut source_files = Vec::new();
    for index in 0..14 {
        source_files.push(big_file(&format!("src-ok-{index:02}"), "starter.txt"));
    }
    source_files.push(big_file("src-dup", "starter-dup.txt"));
    source_files.push(big_file("src-dup", "starter-dup.txt"));

    let mut run = input_with(
        vec![submission("s1", submission_files)],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    run.manifest.shared_sources = vec![shared_source("starter", RUN_COHORT, source_files)];
    run
}

#[test]
fn enforces_aggregate_decoded_byte_limit_across_owners() {
    let prepared = prepare_ok(aggregate_limit_input(false));
    assert_eq!(prepared.submissions()[0].files().len(), 13);
    assert_eq!(prepared.sources()[0].files().len(), 14);
    assert_eq!(
        prepared.submissions()[0].files()[0].decoded_byte_length(),
        MAX_FILE_BYTES
    );
    assert_eq!(
        prepared.sources()[0].files()[0].decoded_byte_length(),
        MAX_FILE_BYTES
    );
    let submission = submission_owner("s1");
    assert_excluded(
        &prepared,
        &submission,
        "unsafe",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        &submission,
        "malformed",
        ExclusionReason::Undecodable,
    );
    assert_excluded(
        &prepared,
        &submission,
        "dup",
        ExclusionReason::DuplicateFileId,
    );
    assert_eq!(count_exclusions(&prepared, &submission, Some("dup")), 2);
    let source = source_owner("starter");
    assert_excluded(
        &prepared,
        &source,
        "src-dup",
        ExclusionReason::DuplicateFileId,
    );
    assert_eq!(count_exclusions(&prepared, &source, Some("src-dup")), 2);
    assert_eq!(prepared.exclusions().len(), 6);
    drop(prepared);

    let marker = "confidential-over-limit-content";
    let base64 = encode(marker.as_bytes());
    let error = prepare_err(aggregate_limit_input(true));
    assert_eq!(error.code, "aggregate_size_limit_exceeded");
    assert_redacted(&error, &[marker, base64.as_str()]);
}

#[test]
fn isolates_pathological_paths_and_keeps_owner_attribution() {
    let content = b"safe body";
    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("good", content),
            raw_file("windows-device", "CON.txt", MediaType::Text, b"x"),
            raw_file("trailing-dot", "notes.", MediaType::Text, b"x"),
            raw_file("trailing-space", "notes ", MediaType::Text, b"x"),
            raw_file(
                "backslash-parent",
                "dir\\..\\escape.txt",
                MediaType::Text,
                b"x",
            ),
            raw_file("empty-segment", "dir//essay.txt", MediaType::Text, b"x"),
            raw_file("drive-prefix", "C:\\essay.txt", MediaType::Text, b"x"),
            raw_file("control", "bad\u{0}.txt", MediaType::Text, b"x"),
            raw_file("dot-segment", "./essay.txt", MediaType::Text, b"x"),
        ],
    )];
    let prepared = prepare_ok(run);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_id(), "good");
    assert_eq!(files[0].text().as_bytes(), content);
    let owner = submission_owner("s1");
    let rejected = [
        "windows-device",
        "trailing-dot",
        "trailing-space",
        "backslash-parent",
        "empty-segment",
        "drive-prefix",
        "control",
        "dot-segment",
    ];
    for file_id in rejected {
        assert_excluded(&prepared, &owner, file_id, ExclusionReason::UnsafePath);
    }
    assert_eq!(prepared.exclusions().len(), rejected.len());
}

#[test]
fn attributes_exclusions_to_typed_owners_for_same_file_id() {
    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![raw_file(
            "shared-id",
            "../submission.txt",
            MediaType::Text,
            b"body",
        )],
    )];
    run.manifest.shared_sources = vec![shared_source(
        "starter",
        RUN_COHORT,
        vec![raw_file(
            "shared-id",
            "../source.txt",
            MediaType::Text,
            b"body",
        )],
    )];
    let prepared = prepare_ok(run);
    assert_eq!(prepared.exclusions().len(), 2);
    assert_excluded(
        &prepared,
        &submission_owner("s1"),
        "shared-id",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        &source_owner("starter"),
        "shared-id",
        ExclusionReason::UnsafePath,
    );
    assert!(prepared.submissions()[0].files().is_empty());
    assert!(prepared.sources()[0].files().is_empty());
}

#[test]
fn preserves_shared_source_provenance_and_scope_in_snapshot() {
    let mut run = valid_input();
    run.submissions.push(submission("s2", Vec::new()));
    run.trusted_context
        .submission_cohorts
        .insert("s2".to_owned(), RUN_COHORT.to_owned());
    let mut starter = shared_source(
        "starter-1",
        RUN_COHORT,
        vec![raw_file(
            "src-main",
            "starter/main.rs",
            MediaType::Code,
            b"pub fn start() {}",
        )],
    );
    starter.provenance = "assignment starter template v2".to_owned();
    let mut empty = shared_source("starter-empty", RUN_COHORT, Vec::new());
    empty.provenance = "empty template".to_owned();
    run.manifest.shared_sources = vec![starter, empty];

    let prepared = prepare_ok(run);
    assert_eq!(prepared.sources().len(), 2);
    let starter = prepared
        .sources()
        .iter()
        .find(|source| source.registry_id() == "starter-1")
        .expect("in-scope shared source must be retained");
    assert_eq!(starter.provenance(), "assignment starter template v2");
    assert_eq!(starter.cohort_id(), RUN_COHORT);
    assert_eq!(starter.assignment_id(), RUN_ASSIGNMENT);
    assert_eq!(starter.files().len(), 1);
    assert_eq!(starter.files()[0].file_id(), "src-main");
    assert_eq!(starter.files()[0].text(), "pub fn start() {}");
    let empty = prepared
        .sources()
        .iter()
        .find(|source| source.registry_id() == "starter-empty")
        .expect("empty shared source must be retained");
    assert_eq!(empty.provenance(), "empty template");
    assert_eq!(empty.cohort_id(), RUN_COHORT);
    assert_eq!(empty.assignment_id(), RUN_ASSIGNMENT);
    assert!(empty.files().is_empty());
}

#[test]
fn snapshot_digest_mismatch_refuses_preparation_and_redacts() {
    let marker = "confidential-snapshot-marker";
    let base64 = encode(marker.as_bytes());
    let mut run = valid_input();
    run.submissions[0].files = vec![text_file("f1", marker.as_bytes())];
    let correct = produced_digest(&run);

    let mut wrong = run.clone();
    wrong.manifest.versions.input_snapshot_sha256 = sha256_hex(b"wrong declared digest");
    let before = wrong.clone();
    assert_eq!(wrong.produce_input_snapshot_sha256(), Ok(correct.clone()));
    assert_eq!(wrong, before, "produce must not mutate the input");
    assert_ne!(wrong.manifest.versions.input_snapshot_sha256, correct);

    let error = match wrong.prepare() {
        Err(error) => error,
        Ok(_) => panic!("expected a snapshot digest mismatch to refuse preparation"),
    };
    assert_eq!(error.code, "snapshot_digest_mismatch");
    assert_redacted(&error, &[marker, base64.as_str()]);

    let mut declared_other = run.clone();
    declared_other.manifest.versions.input_snapshot_sha256 = sha256_hex(b"another declared value");
    assert_eq!(
        declared_other.produce_input_snapshot_sha256(),
        Ok(correct.clone())
    );

    let mut accepted = run;
    accepted.manifest.versions.input_snapshot_sha256 = correct.clone();
    assert_eq!(
        accepted.produce_input_snapshot_sha256(),
        Ok(correct.clone())
    );
    let prepared = match accepted.prepare() {
        Ok(prepared) => prepared,
        Err(error) => panic!("expected matching digest to prepare: {error:?}"),
    };
    assert_eq!(prepared.versions().input_snapshot_sha256, correct);
    assert_eq!(prepared.verify_input_snapshot_sha256(), Ok(correct.clone()));
}

fn assert_digest_differs(base: &RunInput, label: &str, mutate: impl FnOnce(&mut RunInput)) {
    let baseline = produced_digest(base);
    let mut changed = base.clone();
    mutate(&mut changed);
    let changed_digest = produced_digest(&changed);
    assert_ne!(changed_digest, baseline, "digest must cover {label}");
}

fn assert_digest_unchanged(base: &RunInput, label: &str, mutate: impl FnOnce(&mut RunInput)) {
    let baseline = produced_digest(base);
    let mut changed = base.clone();
    mutate(&mut changed);
    let changed_digest = produced_digest(&changed);
    assert_eq!(changed_digest, baseline, "digest must ignore {label}");
}

#[test]
fn snapshot_digest_changes_for_covered_identity_scope_and_file_fields() {
    let mut base = input_with(
        vec![
            submission(
                "s1",
                vec![
                    raw_file("b", "b.txt", MediaType::Code, b"beta"),
                    raw_file("a", "a.txt", MediaType::Text, b"alpha"),
                ],
            ),
            submission("s2", Vec::new()),
        ],
        memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    base.manifest.shared_sources = vec![shared_source(
        "starter",
        RUN_COHORT,
        vec![raw_file(
            "s",
            "starter.txt",
            MediaType::Text,
            b"starter body",
        )],
    )];

    assert_digest_differs(&base, "submission identity", |run| {
        run.submissions[0].submission_id = "s1-renamed".to_owned();
        run.trusted_context.submission_cohorts.remove("s1");
        run.trusted_context
            .submission_cohorts
            .insert("s1-renamed".to_owned(), RUN_COHORT.to_owned());
    });
    assert_digest_differs(&base, "assignment scope", |run| {
        run.manifest.assignment_id = "assignment-2".to_owned();
        run.manifest.shared_sources[0].assignment_id = "assignment-2".to_owned();
    });
    assert_digest_differs(&base, "file identity", |run| {
        run.submissions[0].files[0].file_id = "c".to_owned();
    });
    assert_digest_differs(&base, "media type", |run| {
        run.submissions[0].files[0].media_type = MediaType::Mixed;
    });
    assert_digest_differs(&base, "file bytes and hash", |run| {
        let content = b"betb";
        run.submissions[0].files[0].content_base64 = encode(content);
        run.submissions[0].files[0].content_sha256 = sha256_hex(content);
    });
    assert_digest_differs(&base, "admitted file presence", |run| {
        run.submissions[0].files.remove(0);
    });
    assert_digest_differs(&base, "shared-source identity", |run| {
        run.manifest.shared_sources[0].registry_id = "starter-2".to_owned();
    });
    assert_digest_differs(&base, "shared-source provenance", |run| {
        run.manifest.shared_sources[0].provenance = "template source".to_owned();
    });
    assert_digest_differs(&base, "shared-source file bytes", |run| {
        let content = b"starter bodz";
        run.manifest.shared_sources[0].files[0].content_base64 = encode(content);
        run.manifest.shared_sources[0].files[0].content_sha256 = sha256_hex(content);
    });

    let file = raw_file("f", "f.txt", MediaType::Text, b"alpha");
    let as_submission_file = input_with(
        vec![submission("s1", vec![file.clone()])],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    let mut as_shared_source_file = input_with(
        vec![submission("s1", Vec::new())],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    as_shared_source_file.manifest.shared_sources =
        vec![shared_source("starter", RUN_COHORT, vec![file])];
    assert_ne!(
        produced_digest(&as_submission_file),
        produced_digest(&as_shared_source_file),
        "digest must cover the owner boundary"
    );

    let build_cross_with = |cohort_for_s3: &str| {
        let mut run = cross_cohort_input();
        run.submissions.push(submission("s3", Vec::new()));
        run.trusted_context
            .submission_cohorts
            .insert("s3".to_owned(), cohort_for_s3.to_owned());
        run.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
        run
    };
    assert_ne!(
        produced_digest(&build_cross_with("cohort-1")),
        produced_digest(&build_cross_with("cohort-2")),
        "digest must cover each submission's trusted cohort"
    );

    let build_source_scope = |cohort: &str| {
        let mut run = cross_cohort_input();
        run.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
        run.manifest.shared_sources = vec![shared_source(
            "starter",
            cohort,
            vec![text_file("sf", b"starter body")],
        )];
        run
    };
    assert_ne!(
        produced_digest(&build_source_scope("cohort-1")),
        produced_digest(&build_source_scope("cohort-2")),
        "digest must cover shared-source scope"
    );
}

#[test]
fn snapshot_digest_covers_exclusion_owner_presence_and_reason() {
    let unsafe_path_run = input_with(
        vec![submission(
            "s1",
            vec![raw_file("f", "../escape.txt", MediaType::Text, b"content")],
        )],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    let hash_mismatch_run = input_with(
        vec![submission(
            "s1",
            vec![RawFile {
                file_id: "f".to_owned(),
                filename: "ok.txt".to_owned(),
                media_type: MediaType::Text,
                content_base64: encode(b"content"),
                content_sha256: sha256_hex(b"other"),
            }],
        )],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    let unsafe_digest = produced_digest(&unsafe_path_run);
    let mismatch_digest = produced_digest(&hash_mismatch_run);
    assert_ne!(
        unsafe_digest, mismatch_digest,
        "digest must cover exclusion reason"
    );

    let mut other_file_id = hash_mismatch_run.clone();
    other_file_id.submissions[0].files[0].file_id = "g".to_owned();
    assert_ne!(
        produced_digest(&other_file_id),
        mismatch_digest,
        "digest must cover excluded file identity"
    );

    let two_duplicates = input_with(
        vec![submission(
            "s1",
            vec![
                raw_file("dup", "one.txt", MediaType::Text, b"x"),
                raw_file("dup", "two.txt", MediaType::Text, b"x"),
            ],
        )],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    let mut three_duplicates = two_duplicates.clone();
    three_duplicates.submissions[0]
        .files
        .push(raw_file("dup", "three.txt", MediaType::Text, b"x"));
    assert_ne!(
        produced_digest(&three_duplicates),
        produced_digest(&two_duplicates),
        "digest must retain exclusion multiplicity"
    );
}

#[test]
fn snapshot_digest_ignores_versions_metadata_and_declared_digest() {
    let mut base = input_with(
        vec![
            submission("s1", vec![text_file("f", b"alpha")]),
            submission("s2", Vec::new()),
        ],
        memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    );
    base.manifest.shared_sources = vec![shared_source(
        "starter",
        RUN_COHORT,
        vec![text_file("sf", b"starter")],
    )];

    assert_digest_unchanged(&base, "schema and policy versions", |run| {
        run.manifest.schema_version = "schema-2".to_owned();
        run.manifest.policy_version = "policy-2".to_owned();
    });
    assert_digest_unchanged(&base, "run identifier", |run| {
        run.manifest.run_id = "run-2".to_owned();
    });
    assert_digest_unchanged(&base, "version manifest", |run| {
        let versions = &mut run.manifest.versions;
        versions.pipeline_version = "pipeline-2".to_owned();
        versions.normalization_versions = vec!["normalization-2".to_owned()];
        versions.chunking_version = "chunking-2".to_owned();
        versions.encoder_artifact_id = "encoder-2".to_owned();
        versions.encoder_artifact_sha256 = sha256_hex(b"encoder-2");
        versions.tokenizer_revision = "tokenizer-2".to_owned();
        versions.calibration_version = Some("calibration-1".to_owned());
        versions.threshold_policy_version = "threshold-2".to_owned();
        versions.configuration_version = "configuration-2".to_owned();
        versions.random_seed = 99;
        versions.runtime_version = "runtime-2".to_owned();
        versions.handoff_version = "handoff-2".to_owned();
    });
    assert_digest_unchanged(&base, "declared input snapshot digest", |run| {
        run.manifest.versions.input_snapshot_sha256 = sha256_hex(b"declared-other");
    });
    assert_digest_unchanged(&base, "submission metadata", |run| {
        run.submissions[0].author_key = Some("author-other".to_owned());
        run.submissions[0].language = Some("fr".to_owned());
    });

    let mut cross = cross_cohort_input();
    cross.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
    assert_digest_unchanged(&cross, "cross-cohort authorization metadata", |run| {
        let authorization = run
            .trusted_context
            .cross_cohort_authorization
            .as_mut()
            .expect("authorization present");
        authorization.authorization_id = "auth-2".to_owned();
        authorization.authorized_by = "admin-2".to_owned();
        authorization.recorded_at = "2027-02-02T00:00:00Z".to_owned();
    });
    assert_digest_unchanged(&cross, "request authorization flag", |run| {
        run.manifest.comparison_scope.cross_cohort_authorized = true;
    });
}

#[test]
fn snapshot_digest_is_permutation_stable() {
    let mut forward = valid_input();
    forward.submissions = vec![
        submission(
            "s2",
            vec![
                raw_file("z", "z.txt", MediaType::Text, b"same content"),
                raw_file("bad", "../escape.txt", MediaType::Text, b"bad path"),
                raw_file("dup", "one.txt", MediaType::Text, b"dup"),
                raw_file("dup", "two.txt", MediaType::Text, b"dup"),
            ],
        ),
        submission(
            "s1",
            vec![raw_file("a", "a.txt", MediaType::Text, b"alpha")],
        ),
    ];
    forward.trusted_context.submission_cohorts =
        memberships(&[("s1", RUN_COHORT), ("s2", RUN_COHORT)]);
    forward.manifest.shared_sources = vec![
        shared_source(
            "starter-b",
            RUN_COHORT,
            vec![text_file("sf-b", b"source b")],
        ),
        shared_source(
            "starter-a",
            RUN_COHORT,
            vec![text_file("sf-a", b"source a")],
        ),
    ];
    let forward_digest = produced_digest(&forward);

    let mut reversed = forward.clone();
    reversed.submissions.reverse();
    for submission in &mut reversed.submissions {
        submission.files.reverse();
    }
    reversed.manifest.shared_sources.reverse();
    assert_eq!(produced_digest(&reversed), forward_digest);

    let prepared_forward = prepare_ok(forward);
    let prepared_reversed = prepare_ok(reversed);
    assert_eq!(
        prepared_forward.verify_input_snapshot_sha256(),
        Ok(forward_digest.clone())
    );
    assert_eq!(
        prepared_reversed.verify_input_snapshot_sha256(),
        Ok(forward_digest)
    );
    assert_eq!(pair_rows(&prepared_forward), pair_rows(&prepared_reversed));
    assert_eq!(prepared_forward.scope(), prepared_reversed.scope());
    assert_eq!(
        snapshot_summary(&prepared_forward),
        snapshot_summary(&prepared_reversed)
    );
    assert_eq!(
        canonical_exclusions(&prepared_forward),
        canonical_exclusions(&prepared_reversed)
    );
}

fn put_u64(bytes: &mut Vec<u8>, value: u64) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

fn frame_text(bytes: &mut Vec<u8>, text: &str) {
    let len = u64::try_from(text.len()).expect("framed field length fits u64");
    put_u64(bytes, len);
    bytes.extend_from_slice(text.as_bytes());
}

fn framed_file_record(bytes: &mut Vec<u8>, file_id: &str, media_type: &str, content: &str) {
    frame_text(bytes, file_id);
    frame_text(bytes, media_type);
    put_u64(
        bytes,
        u64::try_from(content.len()).expect("decoded byte length fits u64"),
    );
    frame_text(bytes, &sha256_hex(content.as_bytes()));
}

fn framed_exclusion(
    bytes: &mut Vec<u8>,
    owner_kind: &str,
    owner_id: &str,
    file_id: Option<&str>,
    reason: &str,
) {
    frame_text(bytes, owner_kind);
    frame_text(bytes, owner_id);
    match file_id {
        Some(file_id) => {
            put_u64(bytes, 1);
            frame_text(bytes, file_id);
        }
        None => put_u64(bytes, 0),
    }
    frame_text(bytes, reason);
}

#[test]
fn snapshot_digest_matches_independent_framing_vector() {
    let mut bad_hash = raw_file("bad-hash", "bad.txt", MediaType::Text, b"hash content");
    bad_hash.content_sha256 = sha256_hex(b"other content");

    let mut run = valid_input();
    run.submissions = vec![
        submission(
            "s-b",
            vec![
                text_file("dup", b"dup-one"),
                bad_hash,
                raw_file("traversal", "../escape.txt", MediaType::Text, b"unsafe"),
                text_file("dup", b"dup-two"),
                raw_file("z", "z.txt", MediaType::Text, b"shared body"),
                raw_file("a", "a.rs", MediaType::Code, b"fn x() {}"),
            ],
        ),
        submission("s-a", vec![text_file("m", b"alpha")]),
    ];
    run.trusted_context.submission_cohorts =
        memberships(&[("s-a", RUN_COHORT), ("s-b", RUN_COHORT)]);

    let mut starter_a = shared_source(
        "starter-a",
        RUN_COHORT,
        vec![
            raw_file("sdup", "one.txt", MediaType::Text, b"one"),
            raw_file("f", "starter.rs", MediaType::Code, b"starter code"),
            raw_file("sdup", "two.txt", MediaType::Text, b"two"),
        ],
    );
    starter_a.provenance = "template starter".to_owned();
    let mut starter_z = shared_source("starter-z", RUN_COHORT, Vec::new());
    starter_z.provenance = "empty template".to_owned();
    run.manifest.shared_sources = vec![starter_z, starter_a];

    let mut bytes = Vec::new();
    frame_text(&mut bytes, "homework-detector/input-snapshot/v1");

    frame_text(&mut bytes, "submissions");
    put_u64(&mut bytes, 2);
    frame_text(&mut bytes, "submission");
    frame_text(&mut bytes, "s-a");
    frame_text(&mut bytes, RUN_ASSIGNMENT);
    frame_text(&mut bytes, RUN_COHORT);
    put_u64(&mut bytes, 1);
    framed_file_record(&mut bytes, "m", "text", "alpha");
    frame_text(&mut bytes, "submission");
    frame_text(&mut bytes, "s-b");
    frame_text(&mut bytes, RUN_ASSIGNMENT);
    frame_text(&mut bytes, RUN_COHORT);
    put_u64(&mut bytes, 2);
    framed_file_record(&mut bytes, "a", "code", "fn x() {}");
    framed_file_record(&mut bytes, "z", "text", "shared body");

    frame_text(&mut bytes, "shared_sources");
    put_u64(&mut bytes, 2);
    frame_text(&mut bytes, "shared_source");
    frame_text(&mut bytes, "starter-a");
    frame_text(&mut bytes, "template starter");
    frame_text(&mut bytes, RUN_ASSIGNMENT);
    frame_text(&mut bytes, RUN_COHORT);
    put_u64(&mut bytes, 1);
    framed_file_record(&mut bytes, "f", "code", "starter code");
    frame_text(&mut bytes, "shared_source");
    frame_text(&mut bytes, "starter-z");
    frame_text(&mut bytes, "empty template");
    frame_text(&mut bytes, RUN_ASSIGNMENT);
    frame_text(&mut bytes, RUN_COHORT);
    put_u64(&mut bytes, 0);

    frame_text(&mut bytes, "exclusions");
    put_u64(&mut bytes, 6);
    framed_exclusion(
        &mut bytes,
        "submission",
        "s-b",
        Some("bad-hash"),
        "hash_mismatch",
    );
    framed_exclusion(
        &mut bytes,
        "submission",
        "s-b",
        Some("dup"),
        "duplicate_file_id",
    );
    framed_exclusion(
        &mut bytes,
        "submission",
        "s-b",
        Some("dup"),
        "duplicate_file_id",
    );
    framed_exclusion(
        &mut bytes,
        "submission",
        "s-b",
        Some("traversal"),
        "unsafe_path",
    );
    framed_exclusion(
        &mut bytes,
        "shared_source",
        "starter-a",
        Some("sdup"),
        "duplicate_file_id",
    );
    framed_exclusion(
        &mut bytes,
        "shared_source",
        "starter-a",
        Some("sdup"),
        "duplicate_file_id",
    );
    let expected = sha256_hex(&bytes);

    assert_eq!(produced_digest(&run), expected);

    let mut with_wrong_declared = run.clone();
    with_wrong_declared.manifest.versions.input_snapshot_sha256 =
        sha256_hex(b"wrong declared digest");
    assert_eq!(produced_digest(&with_wrong_declared), expected);

    let mut sealed_run = run;
    sealed_run.manifest.versions.input_snapshot_sha256 = expected.clone();
    let prepared = match sealed_run.prepare() {
        Ok(prepared) => prepared,
        Err(error) => panic!("expected independent vector digest to prepare: {error:?}"),
    };
    assert_eq!(
        prepared.verify_input_snapshot_sha256(),
        Ok(expected.clone())
    );
    assert_eq!(prepared.submissions().len(), 2);
    assert_eq!(prepared.sources().len(), 2);
    assert_eq!(prepared.exclusions().len(), 6);
}
