use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use homework_core::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, ComparisonMode, ComparisonScope,
    CrossCohortAuthorization, DetectionError, Exclusion, ExclusionReason, MediaType,
    NamedParameter, PreparedRun, RawFile, RunInput, RunManifest, SharedSource, SnapshotFile,
    Submission, TrustedRunContext, VersionManifest,
};
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 1024;
const RUN_ASSIGNMENT: &str = "assignment-1";
const RUN_COHORT: &str = "cohort-1";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        hex.push_str(&format!("{:02x}", *byte));
    }
    hex
}

fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn param(name: &str, value: &str) -> NamedParameter {
    NamedParameter {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

fn versions() -> VersionManifest {
    VersionManifest {
        input_snapshot_sha256: sha256_hex(b"snapshot"),
        pipeline_version: "pipeline-1".to_owned(),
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
    }
}

fn manifest_for(cohort_ids: &[&str]) -> RunManifest {
    RunManifest {
        schema_version: "schema-1".to_owned(),
        policy_version: "policy-1".to_owned(),
        run_id: "run-1".to_owned(),
        cohort_id: RUN_COHORT.to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        comparison_scope: ComparisonScope {
            cohort_ids: cohort_ids.iter().map(|id| (*id).to_owned()).collect(),
            cross_cohort_authorized: false,
        },
        mode: ComparisonMode::Exhaustive,
        candidate_policy: None,
        shared_sources: Vec::new(),
        collaboration_groups: Vec::new(),
        versions: versions(),
    }
}

fn raw_file(file_id: &str, filename: &str, media_type: MediaType, content: &[u8]) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: filename.to_owned(),
        media_type,
        content_base64: encode(content),
        content_sha256: sha256_hex(content),
    }
}

fn text_file(file_id: &str, content: &[u8]) -> RawFile {
    raw_file(file_id, "essay.txt", MediaType::Text, content)
}

fn submission(id: &str, files: Vec<RawFile>) -> Submission {
    Submission {
        submission_id: id.to_owned(),
        author_key: Some(format!("author-{id}")),
        language: Some("en".to_owned()),
        files,
    }
}

fn memberships(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|entry| (entry.0.to_owned(), entry.1.to_owned()))
        .collect()
}

fn input_with(
    submissions: Vec<Submission>,
    submission_cohorts: BTreeMap<String, String>,
    manifest: RunManifest,
) -> RunInput {
    RunInput {
        manifest,
        submissions,
        trusted_context: TrustedRunContext {
            submission_cohorts,
            cross_cohort_authorization: None,
        },
    }
}

fn valid_input() -> RunInput {
    input_with(
        vec![submission("s1", vec![text_file("f1", b"alpha")])],
        memberships(&[("s1", RUN_COHORT)]),
        manifest_for(&[RUN_COHORT]),
    )
}

fn prepare_ok(run: RunInput, max_file_bytes: usize) -> PreparedRun {
    match run.prepare(max_file_bytes) {
        Ok(prepared) => prepared,
        Err(_) => panic!("expected prepare to succeed"),
    }
}

fn prepare_err(run: RunInput, max_file_bytes: usize) -> DetectionError {
    match run.prepare(max_file_bytes) {
        Err(error) => error,
        Ok(_) => panic!("expected prepare to fail"),
    }
}

fn snapshot_file<'a>(files: &'a [SnapshotFile], file_id: &str) -> Option<&'a SnapshotFile> {
    files.iter().find(|file| file.file_id() == file_id)
}

fn find_exclusion<'a>(
    run: &'a PreparedRun,
    submission_id: Option<&str>,
    file_id: &str,
) -> Option<&'a Exclusion> {
    run.exclusions().iter().find(|exclusion| {
        exclusion.submission_id.as_deref() == submission_id
            && exclusion.file_id.as_deref() == Some(file_id)
    })
}

fn assert_excluded(
    run: &PreparedRun,
    submission_id: Option<&str>,
    file_id: &str,
    reason: ExclusionReason,
) {
    let excluded = find_exclusion(run, submission_id, file_id)
        .unwrap_or_else(|| panic!("expected an exclusion for file {file_id}"));
    assert_eq!(
        excluded.reason, reason,
        "unexpected exclusion reason for {file_id}"
    );
}

fn candidate_policy() -> CandidatePolicy {
    CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
            CandidateSignal::EncoderRetrieval,
        ],
        budget_pair_ceiling: Some(100),
        blocking_policy_version: "blocking-1".to_owned(),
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
        vec![
            submission("s1", Vec::new()),
            submission("s2", Vec::new()),
        ],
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
    let run = prepare_ok(valid_input(), MAX_BYTES);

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
        let result = run.prepare(MAX_BYTES);
        assert!(result.is_err(), "expected rejection for {label}");
    }
}

#[test]
fn rejects_incomplete_or_malformed_version_manifest() {
    let cases: Vec<(&str, Box<dyn Fn(&mut RunInput)>)> = vec![
        (
            "empty input snapshot hash",
            Box::new(|run| run.manifest.versions.input_snapshot_sha256.clear()),
        ),
        (
            "short input snapshot hash",
            Box::new(|run| run.manifest.versions.input_snapshot_sha256 = "abcd".to_owned()),
        ),
        (
            "uppercase input snapshot hash",
            Box::new(|run| {
                run.manifest.versions.input_snapshot_sha256 =
                    run.manifest.versions.input_snapshot_sha256.to_uppercase();
            }),
        ),
        (
            "non-hex input snapshot hash",
            Box::new(|run| run.manifest.versions.input_snapshot_sha256 = "z".repeat(64)),
        ),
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
        let result = run.prepare(MAX_BYTES);
        assert!(result.is_err(), "expected rejection for {label}");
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
                run.manifest
                    .candidate_policy
                    .as_mut()
                    .unwrap()
                    .signals = vec![CandidateSignal::ExactHash, CandidateSignal::ExactHash];
            }),
        ),
        (
            "missing blocking policy version",
            Box::new(|run| {
                run.manifest
                    .candidate_policy
                    .as_mut()
                    .unwrap()
                    .blocking_policy_version
                    .clear();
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
        let result = run.prepare(MAX_BYTES);
        assert!(result.is_err(), "expected rejection for {label}");
    }
}

#[test]
fn rejects_missing_or_out_of_scope_trusted_membership() {
    let mut run = valid_input();
    run.trusted_context.submission_cohorts.clear();
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    run.trusted_context
        .submission_cohorts
        .insert("s1".to_owned(), "cohort-other".to_owned());
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    run.trusted_context
        .submission_cohorts
        .insert("ghost".to_owned(), "cohort-other".to_owned());
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    run.submissions.push(submission("s2", Vec::new()));
    assert!(run.prepare(MAX_BYTES).is_err());
}

#[test]
fn rejects_forged_or_mismatched_cross_cohort_approval() {
    let mut run = cross_cohort_input();
    run.manifest.comparison_scope.cross_cohort_authorized = true;
    assert!(run.prepare(MAX_BYTES).is_err());

    let run = cross_cohort_input();
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.assignment_id = "assignment-other".to_owned();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids = vec!["cohort-1".to_owned()];
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids.push("cohort-3".to_owned());
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.cohort_ids.push("cohort-1".to_owned());
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.authorized_by.clear();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    let mut authorization = cross_cohort_authorization();
    authorization.authorization_id.clear();
    run.trusted_context.cross_cohort_authorization = Some(authorization);
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = cross_cohort_input();
    run.trusted_context.cross_cohort_authorization = Some(cross_cohort_authorization());
    run.trusted_context
        .submission_cohorts
        .insert("s2".to_owned(), "cohort-1".to_owned());
    assert!(run.prepare(MAX_BYTES).is_err());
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
    let prepared = prepare_ok(run, MAX_BYTES);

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
    assert!(run.prepare(MAX_BYTES).is_ok());
}

#[test]
fn isolates_file_defects_and_keeps_valid_files() {
    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("good-text", b"hello"),
            raw_file("good-code", "main.rs", MediaType::Code, b"fn main() {}"),
            raw_file(
                "bad-parent",
                "../escape.txt",
                MediaType::Text,
                b"escape",
            ),
            raw_file(
                "bad-absolute",
                "/etc/passwd",
                MediaType::Text,
                b"absolute",
            ),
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

    let prepared = prepare_ok(run, MAX_BYTES);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].file_id(), "good-text");
    assert_eq!(files[1].file_id(), "good-code");
    assert_eq!(files[1].text(), "fn main() {}");
    assert_excluded(
        &prepared,
        Some("s1"),
        "bad-parent",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "bad-absolute",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "bad-control",
        ExclusionReason::UnsafePath,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "bad-base64",
        ExclusionReason::Undecodable,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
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

    let prepared = prepare_ok(run, MAX_BYTES);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.file_id(), "good");
    assert_eq!(file.filename(), "utf8.txt");
    assert_eq!(*file.media_type(), MediaType::Text);
    assert_eq!(file.text(), "café\nnaïve");
    assert_eq!(file.text().as_bytes(), content);
    assert_eq!(file.content_sha256(), good_hash);
    assert_excluded(
        &prepared,
        Some("s1"),
        "mismatch",
        ExclusionReason::HashMismatch,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "uppercase",
        ExclusionReason::HashMismatch,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "short",
        ExclusionReason::HashMismatch,
    );
    assert_eq!(prepared.exclusions().len(), 3);
}

#[test]
fn enforces_decoded_byte_limit_boundary_without_truncation() {
    let at_limit: &[u8] = b"12345678";
    let over_limit: &[u8] = b"123456789";
    let utf8_at_limit = "éééé".as_bytes();
    let utf8_over_limit = "ééééé".as_bytes();
    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![
            text_file("at-limit", at_limit),
            text_file("over-limit", over_limit),
            raw_file("utf8-at-limit", "utf8-at-limit.txt", MediaType::Text, utf8_at_limit),
            raw_file(
                "utf8-over-limit",
                "utf8-over-limit.txt",
                MediaType::Text,
                utf8_over_limit,
            ),
        ],
    )];

    let prepared = prepare_ok(run, 8);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].file_id(), "at-limit");
    assert_eq!(files[0].text().as_bytes(), at_limit);
    assert_eq!(files[1].file_id(), "utf8-at-limit");
    assert_eq!(files[1].text(), "éééé");
    assert_eq!(files[1].text().as_bytes().len(), 8);
    assert_excluded(
        &prepared,
        Some("s1"),
        "over-limit",
        ExclusionReason::Oversized,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "utf8-over-limit",
        ExclusionReason::Oversized,
    );
    assert_eq!(prepared.exclusions().len(), 2);

    let mut run = valid_input();
    run.submissions = vec![submission(
        "s1",
        vec![text_file("empty", b""), text_file("one-byte", b"x")],
    )];
    let prepared = prepare_ok(run, 0);
    assert_eq!(prepared.submissions()[0].files().len(), 1);
    assert_eq!(prepared.submissions()[0].files()[0].file_id(), "empty");
    assert_eq!(prepared.submissions()[0].files()[0].text(), "");
    assert_excluded(
        &prepared,
        Some("s1"),
        "one-byte",
        ExclusionReason::Oversized,
    );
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

    let prepared = prepare_ok(run, MAX_BYTES);
    let files = prepared.submissions()[0].files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_id(), "valid-utf8");
    assert_eq!(files[0].text(), "π≈3.14");
    assert!(!files[0].text().contains('\u{fffd}'));
    assert_excluded(
        &prepared,
        Some("s1"),
        "text-invalid",
        ExclusionReason::Undecodable,
    );
    assert_excluded(
        &prepared,
        Some("s1"),
        "code-invalid",
        ExclusionReason::Undecodable,
    );
    assert_eq!(prepared.exclusions().len(), 2);
}

#[test]
fn snapshots_in_scope_shared_sources_and_isolates_source_files() {
    let good: &[u8] = b"pub fn start() {}";
    let oversized = vec![b'x'; 33];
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

    let prepared = prepare_ok(run, 32);
    assert_eq!(prepared.sources().len(), 1);
    let source = &prepared.sources()[0];
    assert_eq!(source.registry_id(), "starter-1");
    assert_eq!(source.files().len(), 1);
    assert_eq!(source.files()[0].file_id(), "starter-main");
    assert_eq!(source.files()[0].text().as_bytes(), good);
    assert_excluded(
        &prepared,
        None,
        "starter-bad-hash",
        ExclusionReason::HashMismatch,
    );
    assert_excluded(
        &prepared,
        None,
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
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    run.manifest.shared_sources = vec![shared_source(
        "starter-1",
        "cohort-other",
        vec![text_file("sf", b"starter")],
    )];
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    run.manifest.shared_sources = vec![
        shared_source("starter-1", RUN_COHORT, Vec::new()),
        shared_source("starter-1", RUN_COHORT, Vec::new()),
    ];
    assert!(run.prepare(MAX_BYTES).is_err());

    let mut run = valid_input();
    let mut source = shared_source("starter-1", RUN_COHORT, Vec::new());
    source.provenance.clear();
    run.manifest.shared_sources = vec![source];
    assert!(run.prepare(MAX_BYTES).is_err());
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

    let prepared = prepare_ok(run, MAX_BYTES);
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

    assert_excluded(
        &prepared,
        Some("s1"),
        "dup",
        ExclusionReason::DuplicateFileId,
    );
    let dup_exclusions = prepared
        .exclusions()
        .iter()
        .filter(|exclusion| exclusion.file_id.as_deref() == Some("dup"))
        .count();
    assert_eq!(dup_exclusions, 2);
    assert_excluded(
        &prepared,
        None,
        "dup-src",
        ExclusionReason::DuplicateFileId,
    );
    let source_dup_exclusions = prepared
        .exclusions()
        .iter()
        .filter(|exclusion| exclusion.file_id.as_deref() == Some("dup-src"))
        .count();
    assert_eq!(source_dup_exclusions, 2);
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
                vec![raw_file(
                    "bad",
                    "bad.txt",
                    MediaType::Text,
                    &[0xffu8],
                )],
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

    let prepared = prepare_ok(run, MAX_BYTES);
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
        Some("s4"),
        "bad",
        ExclusionReason::Undecodable,
    );

    let rows = pair_rows(&prepared);
    assert_eq!(rows.len(), 6);
    let mut pair_ids = BTreeSet::new();
    let mut unordered_pairs = BTreeSet::new();
    for (pair_id, left, right) in &rows {
        assert_eq!(pair_id.len(), 64);
        assert!(pair_id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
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
        memberships(&[
            ("A", RUN_COHORT),
            ("B", RUN_COHORT),
            ("C", RUN_COHORT),
        ]),
        manifest_for(&[RUN_COHORT]),
    );

    let prepared = prepare_ok(run, MAX_BYTES);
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
    let members = memberships(&[
        ("s1", RUN_COHORT),
        ("s2", RUN_COHORT),
        ("s3", RUN_COHORT),
    ]);

    let forward = prepare_ok(
        input_with(
            submissions.clone(),
            members.clone(),
            manifest_for(&[RUN_COHORT]),
        ),
        MAX_BYTES,
    );
    let reversed_submissions: Vec<Submission> = submissions.iter().cloned().rev().collect();
    let reversed = prepare_ok(
        input_with(
            reversed_submissions,
            members,
            manifest_for(&[RUN_COHORT]),
        ),
        MAX_BYTES,
    );
    assert_eq!(pair_rows(&forward), pair_rows(&reversed));

    let authorization = cross_cohort_authorization();
    let ordered_scope = prepare_ok(
        {
            let mut run = cross_cohort_input();
            run.trusted_context.cross_cohort_authorization = Some(authorization.clone());
            run
        },
        MAX_BYTES,
    );
    let reversed_scope = prepare_ok(
        {
            let mut run = cross_cohort_input();
            run.manifest.comparison_scope.cohort_ids =
                vec!["cohort-2".to_owned(), "cohort-1".to_owned()];
            run.trusted_context.cross_cohort_authorization = Some(authorization);
            run
        },
        MAX_BYTES,
    );
    assert_eq!(
        reversed_scope.scope().included_cohort_ids,
        vec!["cohort-1".to_owned(), "cohort-2".to_owned()]
    );
    assert_eq!(
        pair_rows(&ordered_scope),
        pair_rows(&reversed_scope)
    );
}

#[test]
fn candidate_mode_prepares_separately_and_rejects_exhaustive_enumeration() {
    let mut run = candidate_input();
    run.submissions.push(submission("s2", Vec::new()));
    run.trusted_context
        .submission_cohorts
        .insert("s2".to_owned(), RUN_COHORT.to_owned());

    let prepared = prepare_ok(run, MAX_BYTES);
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
    let prepared = prepare_ok(run, MAX_BYTES);
    assert_eq!(prepared.submissions().len(), 1);
    assert_eq!(prepared.submissions()[0].submission_id(), "only");
    let pair_count = match prepared.exhaustive_pairs() {
        Ok(pairs) => pairs.count(),
        Err(_) => panic!("expected exhaustive enumeration in exhaustive mode"),
    };
    assert_eq!(pair_count, 0);

    let mut empty = valid_input();
    empty.submissions.clear();
    assert!(empty.prepare(MAX_BYTES).is_err());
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

    let prepared = prepare_ok(run, MAX_BYTES);
    assert_eq!(prepared.exclusions().len(), 1);
    assert_excluded(
        &prepared,
        Some("s1"),
        "leaky",
        ExclusionReason::UnsafePath,
    );
    for exclusion in prepared.exclusions() {
        assert!(!exclusion.message.is_empty());
        assert!(!exclusion.message.contains(marker));
        assert!(!exclusion.message.contains(base64.as_str()));
    }

    let mut run = valid_input();
    run.submissions[0].files = vec![raw_file(
        "f1",
        "essay.txt",
        MediaType::Text,
        marker.as_bytes(),
    )];
    run.submissions[0].submission_id.clear();
    let error = prepare_err(run, MAX_BYTES);
    assert!(!error.code.is_empty());
    assert!(!error.message.is_empty());
    assert!(!error.message.contains(marker));
    assert!(!error.message.contains(base64.as_str()));
}
