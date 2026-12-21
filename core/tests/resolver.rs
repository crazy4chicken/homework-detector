mod common;

use common::{
    DEFAULT_FILE_ID, RUN_COHORT, input_with, manifest_for, memberships, seal, sha256_hex,
    submission, text_file,
};
use homework_core::DetectionError;
use homework_core::evidence::Side;
use homework_core::pipeline::{
    AuthorizedContentResolver, PipelineOptions, PipelineOutput, run_pipeline,
};
use homework_core::{PreparedRun, RunManifest, Submission};

const NOT_AUTHORIZED_MESSAGE: &str = "content request is outside the authorized run scope";
const FILE_NOT_FOUND_MESSAGE: &str = "requested file is not present in the authorized snapshot";
const HASH_MISMATCH_MESSAGE: &str = "requested content hash does not match the authorized snapshot";
const RANGE_OUTSIDE_MESSAGE: &str = "requested byte range is outside the immutable file";
const RANGE_ALIGNMENT_MESSAGE: &str =
    "requested byte range does not align to UTF-8 scalar boundaries";

fn prepare(
    submissions: Vec<Submission>,
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    configure(&mut manifest);
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|item| (item.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(submissions, cohorts, manifest));
    let manifest = run.manifest.clone();
    let prepared = run.prepare().expect("resolver test run should prepare");
    (prepared, manifest)
}

fn prepare_bodies(
    files: &[(&str, &str)],
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    let submissions = files
        .iter()
        .map(|(id, body)| submission(id, vec![text_file(DEFAULT_FILE_ID, body.as_bytes())]))
        .collect();
    prepare(submissions, configure)
}

fn run_lexical(prepared: &PreparedRun, manifest: &RunManifest) -> PipelineOutput {
    run_pipeline(prepared, PipelineOptions::lexical_only(manifest))
        .expect("lexical-only pipeline should succeed")
}

fn pair_id_between(output: &PipelineOutput, left: &str, right: &str) -> String {
    output
        .artifact
        .pairs
        .iter()
        .find(|record| {
            (record.left_submission_id == left && record.right_submission_id == right)
                || (record.left_submission_id == right && record.right_submission_id == left)
        })
        .map(|record| record.pair_id.clone())
        .unwrap_or_else(|| {
            panic!("pipeline output should contain the pair between {left} and {right}")
        })
}

fn assert_detection_error(error: DetectionError, expected_code: &str, expected_message: &str) {
    assert_eq!(error.code, expected_code);
    assert_eq!(error.message, expected_message);
}

#[test]
fn resolver_returns_exact_authorized_bytes_for_pair_sides_and_submission() {
    const LEFT_BODY: &str = "Alpha-Ωmega\nsecond line";
    const RIGHT_BODY: &str = "Beta-λambda\nsecond line";

    let (prepared, manifest) = prepare_bodies(&[("a", LEFT_BODY), ("b", RIGHT_BODY)], |_| {});
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let left_hash = sha256_hex(LEFT_BODY.as_bytes());
    let right_hash = sha256_hex(RIGHT_BODY.as_bytes());

    let full_left = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &left_hash, None)
        .expect("authorized left file should resolve");
    assert_eq!(full_left.file_id, DEFAULT_FILE_ID);
    assert_eq!(full_left.content_sha256, left_hash);
    assert_eq!(full_left.start_byte, 0);
    assert_eq!(full_left.end_byte, LEFT_BODY.len() as u64);
    assert_eq!(full_left.text.as_bytes(), LEFT_BODY.as_bytes());

    let full_right = resolver
        .resolve_pair_file(&pair_id, Side::Right, DEFAULT_FILE_ID, &right_hash, None)
        .expect("authorized right file should resolve");
    assert_eq!(full_right.file_id, DEFAULT_FILE_ID);
    assert_eq!(full_right.content_sha256, right_hash);
    assert_eq!(full_right.start_byte, 0);
    assert_eq!(full_right.end_byte, RIGHT_BODY.len() as u64);
    assert_eq!(full_right.text.as_bytes(), RIGHT_BODY.as_bytes());

    let omega_start = LEFT_BODY.find('Ω').expect("left body contains omega");
    let omega_end = omega_start + 'Ω'.len_utf8();
    let omega = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &left_hash,
            Some(omega_start as u64..omega_end as u64),
        )
        .expect("exact UTF-8 scalar range should resolve");
    assert_eq!(omega.file_id, DEFAULT_FILE_ID);
    assert_eq!(omega.content_sha256, left_hash);
    assert_eq!(omega.start_byte, omega_start as u64);
    assert_eq!(omega.end_byte, omega_end as u64);
    assert_eq!(omega.text, "Ω");

    let tail_start = LEFT_BODY.find("second").expect("left body contains tail");
    let tail = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &left_hash,
            Some(tail_start as u64..LEFT_BODY.len() as u64),
        )
        .expect("suffix range should resolve");
    assert_eq!(tail.text, "second line");

    let total = LEFT_BODY.len() as u64;
    let empty = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &left_hash,
            Some(total..total),
        )
        .expect("empty range at file end should resolve");
    assert_eq!(empty.start_byte, total);
    assert_eq!(empty.end_byte, total);
    assert_eq!(empty.text, "");

    let by_submission = resolver
        .resolve_submission_file("a", DEFAULT_FILE_ID, &left_hash, None)
        .expect("authorized submission file should resolve");
    assert_eq!(by_submission.file_id, DEFAULT_FILE_ID);
    assert_eq!(by_submission.content_sha256, left_hash);
    assert_eq!(by_submission.start_byte, 0);
    assert_eq!(by_submission.end_byte, LEFT_BODY.len() as u64);
    assert_eq!(by_submission.text.as_bytes(), LEFT_BODY.as_bytes());
}

#[test]
fn resolver_rejects_unauthorized_pairs_and_out_of_scope_submissions() {
    let (prepared, manifest) = prepare_bodies(&[("a", "alpha body"), ("b", "beta body")], |_| {});
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let left_hash = sha256_hex(b"alpha body");

    let unknown_pair = resolver
        .resolve_pair_file(
            &"0".repeat(64),
            Side::Left,
            DEFAULT_FILE_ID,
            &left_hash,
            None,
        )
        .expect_err("unknown pair identifier must be rejected");
    assert_detection_error(
        unknown_pair,
        "content_not_authorized",
        NOT_AUTHORIZED_MESSAGE,
    );

    let hash_a = sha256_hex(b"alpha body");
    let hash_b = sha256_hex(b"beta body");
    let hash_c = sha256_hex(b"gamma body");
    let (other_prepared, other_manifest) = prepare(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"alpha body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma body")]),
            submission("d", vec![text_file(DEFAULT_FILE_ID, b"delta body")]),
        ],
        |manifest| manifest.assignment_id = "assignment-2".to_owned(),
    );
    let other_output = run_lexical(&other_prepared, &other_manifest);
    let other_pair_id = pair_id_between(&other_output, "a", "b");
    assert_ne!(
        pair_id, other_pair_id,
        "pair identifiers must bind to the authorized comparison scope"
    );

    let cross_scope_pair = resolver
        .resolve_pair_file(&other_pair_id, Side::Left, DEFAULT_FILE_ID, &hash_a, None)
        .expect_err("pair identifier from another scope must be rejected");
    assert_detection_error(
        cross_scope_pair,
        "content_not_authorized",
        NOT_AUTHORIZED_MESSAGE,
    );

    let other_resolver = AuthorizedContentResolver::new(&other_prepared);
    let reverse_cross_scope = other_resolver
        .resolve_pair_file(&pair_id, Side::Right, DEFAULT_FILE_ID, &hash_b, None)
        .expect_err("pair identifier from the first scope must be rejected");
    assert_detection_error(
        reverse_cross_scope,
        "content_not_authorized",
        NOT_AUTHORIZED_MESSAGE,
    );

    let out_of_scope = resolver
        .resolve_submission_file("c", DEFAULT_FILE_ID, &hash_c, None)
        .expect_err("submission outside the prepared run must be rejected");
    assert_detection_error(
        out_of_scope,
        "content_not_authorized",
        NOT_AUTHORIZED_MESSAGE,
    );

    let never_prepared = resolver
        .resolve_submission_file("missing-submission", DEFAULT_FILE_ID, &hash_c, None)
        .expect_err("unknown submission identifier must be rejected");
    assert_detection_error(
        never_prepared,
        "content_not_authorized",
        NOT_AUTHORIZED_MESSAGE,
    );
}

#[test]
fn resolver_rejects_missing_foreign_and_excluded_files() {
    const SECRET_A: &str = "TOP_SECRET_LEFT_FILE_BODY";
    const SECRET_B: &str = "TOP_SECRET_RIGHT_FILE_BODY";
    const SECRET_CORRUPT: &str = "TOP_SECRET_CORRUPT_FILE_BODY";

    let mut corrupt = text_file("corrupt", SECRET_CORRUPT.as_bytes());
    corrupt.content_sha256 = "0".repeat(64);
    let submissions = vec![
        submission(
            "a",
            vec![text_file(DEFAULT_FILE_ID, SECRET_A.as_bytes()), corrupt],
        ),
        submission("b", vec![text_file("b-only", SECRET_B.as_bytes())]),
    ];
    let (prepared, manifest) = prepare(submissions, |_| {});
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let hash_a = sha256_hex(SECRET_A.as_bytes());
    let hash_b = sha256_hex(SECRET_B.as_bytes());

    let missing = resolver
        .resolve_pair_file(&pair_id, Side::Left, "missing-file", &hash_a, None)
        .expect_err("missing file identifier must be rejected");
    assert_detection_error(missing, "content_file_not_found", FILE_NOT_FOUND_MESSAGE);

    let foreign = resolver
        .resolve_pair_file(&pair_id, Side::Left, "b-only", &hash_b, None)
        .expect_err("file owned by the other pair side must not resolve");
    assert_detection_error(foreign, "content_file_not_found", FILE_NOT_FOUND_MESSAGE);

    let excluded = resolver
        .resolve_pair_file(&pair_id, Side::Left, "corrupt", &"0".repeat(64), None)
        .expect_err("excluded file must not resolve");
    assert_detection_error(excluded, "content_file_not_found", FILE_NOT_FOUND_MESSAGE);

    let submission_foreign = resolver
        .resolve_submission_file("a", "b-only", &hash_b, None)
        .expect_err("submission must not resolve another submission's file");
    assert_detection_error(
        submission_foreign,
        "content_file_not_found",
        FILE_NOT_FOUND_MESSAGE,
    );

    let right_file = resolver
        .resolve_pair_file(&pair_id, Side::Right, "b-only", &hash_b, None)
        .expect("the foreign file resolves only on its authorized side");
    assert_eq!(right_file.file_id, "b-only");
    assert_eq!(right_file.content_sha256, hash_b);
    assert_eq!(right_file.text, SECRET_B);
}

#[test]
fn resolver_rejects_hash_mismatches() {
    let (prepared, manifest) = prepare_bodies(
        &[("a", "left secret body"), ("b", "right secret body")],
        |_| {},
    );
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let left_hash = sha256_hex(b"left secret body");
    let right_hash = sha256_hex(b"right secret body");
    let forged_hash = sha256_hex(b"forged content");

    let wrong_hash = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &forged_hash, None)
        .expect_err("mismatched expected hash must be rejected");
    assert_detection_error(wrong_hash, "content_hash_mismatch", HASH_MISMATCH_MESSAGE);

    let swapped_hash = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &right_hash, None)
        .expect_err("hash from the other pair side must be rejected");
    assert_detection_error(swapped_hash, "content_hash_mismatch", HASH_MISMATCH_MESSAGE);

    let malformed_hash = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            "not-a-sha256-digest",
            None,
        )
        .expect_err("malformed expected hash must be rejected");
    assert_detection_error(
        malformed_hash,
        "content_hash_mismatch",
        HASH_MISMATCH_MESSAGE,
    );

    let uppercase_hash = left_hash.to_uppercase();
    assert_ne!(uppercase_hash, left_hash);
    let case_mismatch = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &uppercase_hash, None)
        .expect_err("hash comparison must require the canonical digest");
    assert_detection_error(
        case_mismatch,
        "content_hash_mismatch",
        HASH_MISMATCH_MESSAGE,
    );

    let submission_mismatch = resolver
        .resolve_submission_file("a", DEFAULT_FILE_ID, &forged_hash, None)
        .expect_err("submission resolution must also verify the expected hash");
    assert_detection_error(
        submission_mismatch,
        "content_hash_mismatch",
        HASH_MISMATCH_MESSAGE,
    );
}

#[test]
fn resolver_rejects_invalid_and_utf8_misaligned_ranges() {
    const BODY: &str = "abΩcd";
    const TOTAL: u64 = 6;

    let (prepared, manifest) = prepare_bodies(&[("a", BODY), ("b", "other body")], |_| {});
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let hash = sha256_hex(BODY.as_bytes());
    assert_eq!(BODY.len() as u64, TOTAL);
    assert_eq!(&BODY.as_bytes()[2..4], "Ω".as_bytes());

    let inverted = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(4..2))
        .expect_err("start after end must be rejected");
    assert_detection_error(inverted, "content_range_invalid", RANGE_OUTSIDE_MESSAGE);

    let past_end = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &hash,
            Some(0..TOTAL + 1),
        )
        .expect_err("range beyond the file end must be rejected");
    assert_detection_error(past_end, "content_range_invalid", RANGE_OUTSIDE_MESSAGE);

    let empty_past_end = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &hash,
            Some(TOTAL + 1..TOTAL + 1),
        )
        .expect_err("empty range beyond the file end must be rejected");
    assert_detection_error(
        empty_past_end,
        "content_range_invalid",
        RANGE_OUTSIDE_MESSAGE,
    );

    let huge = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &hash,
            Some(u64::MAX - 1..u64::MAX),
        )
        .expect_err("huge range must be rejected without conversion overflow");
    assert_detection_error(huge, "content_range_invalid", RANGE_OUTSIDE_MESSAGE);

    let split_start = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(3..5))
        .expect_err("range starting inside a UTF-8 scalar must be rejected");
    assert_detection_error(
        split_start,
        "content_range_invalid",
        RANGE_ALIGNMENT_MESSAGE,
    );

    let split_end = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(2..3))
        .expect_err("range ending inside a UTF-8 scalar must be rejected");
    assert_detection_error(split_end, "content_range_invalid", RANGE_ALIGNMENT_MESSAGE);

    let inside_scalar = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(3..3))
        .expect_err("empty range inside a UTF-8 scalar must be rejected");
    assert_detection_error(
        inside_scalar,
        "content_range_invalid",
        RANGE_ALIGNMENT_MESSAGE,
    );

    let omega = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(2..4))
        .expect("range on UTF-8 scalar boundaries should resolve");
    assert_eq!(omega.start_byte, 2);
    assert_eq!(omega.end_byte, 4);
    assert_eq!(omega.text, "Ω");

    let prefix = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(0..2))
        .expect("prefix range should resolve");
    assert_eq!(prefix.text, "ab");

    let suffix = resolver
        .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, &hash, Some(4..TOTAL))
        .expect("suffix range should resolve");
    assert_eq!(suffix.text, "cd");

    let empty_end = resolver
        .resolve_pair_file(
            &pair_id,
            Side::Left,
            DEFAULT_FILE_ID,
            &hash,
            Some(TOTAL..TOTAL),
        )
        .expect("empty range at the file end should resolve");
    assert_eq!(empty_end.start_byte, TOTAL);
    assert_eq!(empty_end.end_byte, TOTAL);
    assert_eq!(empty_end.text, "");
}

#[test]
fn resolver_errors_are_static_and_redacted_for_every_failure_kind() {
    const SECRET_BODY: &str = "SECRET_BODY_marker_9f3a_Ω";
    const SECRET_OTHER: &str = "SECRET_OTHER_BODY_marker_4b2c";
    const SECRET_PAIR: &str = "SECRET_PAIR_ID_marker";
    const SECRET_SUBMISSION: &str = "SECRET_SUBMISSION_ID_marker";
    const SECRET_FILE: &str = "SECRET_FILE_ID_marker";
    const SECRET_HASH: &str = "SECRET_HASH_marker";

    let (prepared, manifest) = prepare_bodies(&[("a", SECRET_BODY), ("b", SECRET_OTHER)], |_| {});
    let output = run_lexical(&prepared, &manifest);
    let pair_id = pair_id_between(&output, "a", "b");
    let resolver = AuthorizedContentResolver::new(&prepared);
    let correct_hash = sha256_hex(SECRET_BODY.as_bytes());
    let omega_start = SECRET_BODY.find('Ω').expect("body contains omega") as u64;

    let failures = [
        (
            resolver
                .resolve_pair_file(SECRET_PAIR, Side::Left, SECRET_FILE, SECRET_HASH, None)
                .expect_err("unauthorized pair must fail"),
            "content_not_authorized",
        ),
        (
            resolver
                .resolve_submission_file(SECRET_SUBMISSION, SECRET_FILE, SECRET_HASH, None)
                .expect_err("out-of-scope submission must fail"),
            "content_not_authorized",
        ),
        (
            resolver
                .resolve_pair_file(&pair_id, Side::Left, SECRET_FILE, &correct_hash, None)
                .expect_err("missing file must fail"),
            "content_file_not_found",
        ),
        (
            resolver
                .resolve_pair_file(&pair_id, Side::Left, DEFAULT_FILE_ID, SECRET_HASH, None)
                .expect_err("hash mismatch must fail"),
            "content_hash_mismatch",
        ),
        (
            resolver
                .resolve_pair_file(
                    &pair_id,
                    Side::Left,
                    DEFAULT_FILE_ID,
                    &correct_hash,
                    Some(5..2),
                )
                .expect_err("invalid range must fail"),
            "content_range_invalid",
        ),
        (
            resolver
                .resolve_pair_file(
                    &pair_id,
                    Side::Left,
                    DEFAULT_FILE_ID,
                    &correct_hash,
                    Some(omega_start + 1..omega_start + 2),
                )
                .expect_err("misaligned range must fail"),
            "content_range_invalid",
        ),
    ];

    let markers = [
        SECRET_BODY,
        SECRET_OTHER,
        SECRET_PAIR,
        SECRET_SUBMISSION,
        SECRET_FILE,
        SECRET_HASH,
        "SECRET_",
        "Ω",
    ];
    for (error, expected_code) in failures {
        assert_eq!(error.code, expected_code);
        assert!(!error.message.is_empty());
        for marker in markers {
            assert!(
                !error.code.contains(marker),
                "error code leaked {marker}: {}",
                error.code
            );
            assert!(
                !error.message.contains(marker),
                "error message leaked {marker}: {}",
                error.message
            );
        }
    }
}
