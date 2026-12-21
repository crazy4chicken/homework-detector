mod common;

use common::{
    RUN_COHORT, input_with, manifest_for, memberships, raw_file, seal, sha256_hex, submission,
    text_file,
};
use homework_core::evidence::{Side, SpanProvenance, validate_evidence_batch};
use homework_core::lexical::{
    Char5Jaccard, LexicalEvidenceKind, LexicalMatch, PreparedSubmission, compare_prepared,
    compare_submissions,
};
use homework_core::{MediaType, PreparedRun, RawFile, SnapshotSubmission};

fn build_run(specs: &[(&str, Vec<RawFile>)]) -> PreparedRun {
    let submissions = specs
        .iter()
        .map(|(id, files)| submission(id, files.clone()))
        .collect();
    let entries: Vec<(&str, &str)> = specs.iter().map(|(id, _)| (*id, RUN_COHORT)).collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(
        submissions,
        cohorts,
        manifest_for(&[RUN_COHORT]),
    ));
    run.prepare().expect("test run should prepare")
}

fn submission_by_id<'a>(run: &'a PreparedRun, id: &str) -> &'a SnapshotSubmission {
    run.submissions()
        .iter()
        .find(|submission| submission.submission_id() == id)
        .expect("submission exists")
}

fn compare(left: &SnapshotSubmission, right: &SnapshotSubmission) -> LexicalMatch {
    compare_submissions(left, right).expect("lexical comparison should succeed")
}

fn raw_slice<'a>(submission: &'a SnapshotSubmission, file_id: &str) -> &'a str {
    submission
        .files()
        .iter()
        .find(|file| file.file_id() == file_id)
        .expect("file exists")
        .text()
}

#[test]
fn tiny_empty_whitespace_and_zero_length_inputs() {
    let run = build_run(&[
        ("a", Vec::new()),
        ("b", vec![text_file("f1", b"")]),
        ("c", vec![text_file("f1", b" \n\t")]),
        ("d", vec![text_file("f1", b"ab")]),
        ("e", vec![text_file("f1", b"cd")]),
        ("f", vec![text_file("f1", b"abcde")]),
        ("g", vec![text_file("f1", b"")]),
        ("h", vec![text_file("f1", b" \n\t")]),
    ]);

    let empty_pair = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    assert!(!empty_pair.exact_match);
    assert_eq!(empty_pair.max_char5_jaccard, None);
    assert_eq!(empty_pair.matched_chunk_pairs, 0);
    assert!(empty_pair.evidence.is_empty());
    assert!(empty_pair.linked_evidence.is_empty());
    assert_eq!(empty_pair.left_matched_coverage, None);
    assert_eq!(empty_pair.right_matched_coverage, None);
    assert_eq!(empty_pair.bilateral_min_coverage, None);
    assert_eq!(empty_pair.localized_match_strength, 0.0);

    let zero_pair = compare(submission_by_id(&run, "b"), submission_by_id(&run, "g"));
    assert!(zero_pair.exact_match);
    assert_eq!(zero_pair.max_char5_jaccard, None);
    assert!(zero_pair.evidence.is_empty());
    assert_eq!(zero_pair.left_matched_coverage, None);
    assert_eq!(zero_pair.localized_match_strength, 1.0);

    let whitespace_pair = compare(submission_by_id(&run, "c"), submission_by_id(&run, "h"));
    assert!(whitespace_pair.exact_match);
    assert_eq!(whitespace_pair.max_char5_jaccard, None);
    assert_eq!(whitespace_pair.evidence.len(), 1);
    let span = &whitespace_pair.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ByteIdenticalFile);
    assert_eq!(span.strength, 3);
    assert_eq!(span.left.side, Side::Left);
    assert_eq!(span.right.side, Side::Right);
    assert_eq!((span.left.start_byte, span.left.end_byte), (0, 3));
    assert_eq!((span.right.start_byte, span.right.end_byte), (0, 3));
    assert!(matches!(&span.left.provenance, SpanProvenance::RawFile(_)));
    assert!(matches!(&span.right.provenance, SpanProvenance::RawFile(_)));
    assert_eq!(span.left.excerpt_byte_length, 3);
    assert_eq!(span.left.excerpt_sha256, sha256_hex(b" \n\t"));
    assert_eq!(span.right.excerpt_sha256, sha256_hex(b" \n\t"));
    assert_eq!(whitespace_pair.left_matched_coverage, Some(1.0));
    assert_eq!(whitespace_pair.right_matched_coverage, Some(1.0));

    let tiny_distinct = compare(submission_by_id(&run, "d"), submission_by_id(&run, "e"));
    assert_eq!(tiny_distinct.max_char5_jaccard, Some(0.0));
    assert_eq!(
        tiny_distinct.max_char5_jaccard_ratio,
        Some(Char5Jaccard {
            intersection: 0,
            union: 0
        })
    );
    assert!(!tiny_distinct.max_char5_at_least_half());
    assert_eq!(tiny_distinct.matched_chunk_pairs, 0);
    assert!(tiny_distinct.evidence.is_empty());

    let short_vs_chunk = compare(submission_by_id(&run, "d"), submission_by_id(&run, "f"));
    assert_eq!(short_vs_chunk.max_char5_jaccard, Some(0.0));
    assert_eq!(short_vs_chunk.matched_chunk_pairs, 0);
    assert!(short_vs_chunk.evidence.is_empty());

    let chunks_missing = compare(submission_by_id(&run, "a"), submission_by_id(&run, "f"));
    assert_eq!(chunks_missing.max_char5_jaccard, None);
    assert_eq!(chunks_missing.max_char5_jaccard_ratio, None);
    assert!(chunks_missing.evidence.is_empty());
}

#[test]
fn no_match_and_runs_shorter_than_five_emit_no_evidence() {
    let run = build_run(&[
        ("a", vec![text_file("f1", b"zzzabcdqqq")]),
        ("b", vec![text_file("f1", b"yyyabcdwww")]),
        ("c", vec![text_file("f1", b"zzzabcdeqqq")]),
        ("d", vec![text_file("f1", b"yyyabcdewww")]),
    ]);

    let four_run = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    assert!(!four_run.exact_match);
    assert_eq!(four_run.max_char5_jaccard, Some(0.0));
    assert_eq!(four_run.matched_chunk_pairs, 0);
    assert!(four_run.evidence.is_empty());
    assert_eq!(four_run.left_matched_coverage, Some(0.0));
    assert_eq!(four_run.right_matched_coverage, Some(0.0));
    assert_eq!(four_run.localized_match_strength, 0.0);

    let five_run = compare(submission_by_id(&run, "c"), submission_by_id(&run, "d"));
    assert_eq!(five_run.matched_chunk_pairs, 1);
    assert_eq!(five_run.evidence.len(), 1);
    let evidence = &five_run.evidence[0];
    assert_eq!(evidence.kind, LexicalEvidenceKind::ExactRun);
    assert_eq!(evidence.strength, 5);
    assert_eq!(evidence.left.file_id, "f1");
    assert_eq!((evidence.left.start_byte, evidence.left.end_byte), (3, 8));
    assert_eq!((evidence.right.start_byte, evidence.right.end_byte), (3, 8));
    assert_eq!(evidence.left.excerpt_sha256, sha256_hex(b"abcde"));
    assert_eq!(evidence.right.excerpt_sha256, sha256_hex(b"abcde"));
    match &evidence.left.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.view_range, 3..8);
        }
        SpanProvenance::RawFile(_) => panic!("expected chunk provenance"),
    }
    assert_eq!(evidence.left.view.view_id, "nfkc-casefold-whitespace");
    assert_eq!(evidence.left.view.view_version, "v1");
    let left_file = raw_slice(submission_by_id(&run, "c"), "f1");
    assert_eq!(
        &left_file[evidence.left.start_byte as usize..evidence.left.end_byte as usize],
        "abcde"
    );
}

#[test]
fn exact_chunk_jaccard_ratios_and_thresholds() {
    let run = build_run(&[
        ("a", vec![text_file("f1", b"abcde12345")]),
        ("b", vec![text_file("f1", b"abcde67890")]),
        ("c", vec![text_file("f1", b"abcde")]),
        ("d", vec![text_file("f1", b"abcde ")]),
        ("e", vec![text_file("f1", b"abcdefgh")]),
        ("f", vec![text_file("f1", b"abcdefghij")]),
    ]);

    let partial = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    assert_eq!(
        partial.max_char5_jaccard_ratio,
        Some(Char5Jaccard {
            intersection: 1,
            union: 11
        })
    );
    let value = partial.max_char5_jaccard.expect("chunks present");
    assert!((value - 1.0 / 11.0).abs() < 1e-12);
    assert!(!partial.max_char5_at_least_half());
    assert!(!partial.max_char5_at_least_nine_tenths());
    assert_eq!(partial.matched_chunk_pairs, 1);
    assert_eq!(partial.evidence.len(), 1);
    assert_eq!(partial.evidence[0].strength, 5);

    // Raw files differ by trailing whitespace, so normalization views match
    // exactly and the ratio is one without byte-identical file evidence.
    let normalized_equal = compare(submission_by_id(&run, "c"), submission_by_id(&run, "d"));
    assert!(!normalized_equal.exact_match);
    assert_eq!(
        normalized_equal.max_char5_jaccard_ratio,
        Some(Char5Jaccard {
            intersection: 1,
            union: 1
        })
    );
    assert_eq!(normalized_equal.max_char5_jaccard, Some(1.0));
    assert!(normalized_equal.max_char5_at_least_half());
    assert!(normalized_equal.max_char5_at_least_nine_tenths());
    assert_eq!(normalized_equal.evidence.len(), 1);
    assert_eq!(normalized_equal.evidence[0].strength, 5);

    let moderate = compare(submission_by_id(&run, "e"), submission_by_id(&run, "f"));
    assert_eq!(
        moderate.max_char5_jaccard_ratio,
        Some(Char5Jaccard {
            intersection: 4,
            union: 6
        })
    );
    assert!(moderate.max_char5_at_least_half());
    assert!(!moderate.max_char5_at_least_nine_tenths());
    assert_eq!(moderate.evidence.len(), 1);
    assert_eq!(moderate.evidence[0].strength, 8);
}

#[test]
fn canonical_order_and_prepared_reuse() {
    let run = build_run(&[
        ("a", vec![text_file("f1", b"prefix-1234567890")]),
        ("b", vec![text_file("f1", b"other-1234567890")]),
        ("c", vec![text_file("f1", b"again-1234567890")]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let third = submission_by_id(&run, "c");

    let forward = compare(left, right);
    let swapped = compare(right, left);
    assert_eq!(forward, swapped);
    assert_eq!(forward.evidence.len(), 1);
    assert_eq!(forward.evidence[0].left.side, Side::Left);
    assert_eq!(
        forward.evidence[0].left.content_sha256,
        sha256_hex(b"prefix-1234567890")
    );
    assert_eq!(
        forward.evidence[0].right.content_sha256,
        sha256_hex(b"other-1234567890")
    );
    assert_eq!(forward.evidence[0].strength, 11);

    let prepared_left = PreparedSubmission::new(left);
    let prepared_right = PreparedSubmission::new(right);
    let prepared_third = PreparedSubmission::new(third);

    let prepared_forward =
        compare_prepared(&prepared_left, &prepared_right).expect("prepared comparison succeeds");
    let prepared_swapped =
        compare_prepared(&prepared_right, &prepared_left).expect("prepared comparison succeeds");
    assert_eq!(prepared_forward, forward);
    assert_eq!(prepared_swapped, forward);

    // One prepared submission is reusable across multiple pair comparisons.
    let prepared_third_match =
        compare_prepared(&prepared_left, &prepared_third).expect("prepared comparison succeeds");
    let direct_third_match = compare(left, third);
    assert_eq!(prepared_third_match, direct_third_match);
    assert_eq!(prepared_left.submission_id(), "a");
    assert_eq!(prepared_left.files()[0].file_id(), "f1");
    assert_eq!(prepared_left.files()[0].view().text(), "prefix-1234567890");
    assert_eq!(prepared_left.files()[0].chunks().len(), 1);
    assert_eq!(
        prepared_left.files()[0].chunks()[0].nonspace_scalar_count(),
        17
    );
    // Repeating a prepared comparison is deterministic.
    assert_eq!(
        compare_prepared(&prepared_left, &prepared_right).expect("prepared comparison succeeds"),
        prepared_forward
    );
}

#[test]
fn full_file_evidence_is_canonical_non_inflating_and_links_one_sided_overlaps() {
    let run = build_run(&[
        (
            "a",
            vec![
                text_file("f1", b"abcdefghij"),
                text_file("f2", b"abcdefghij"),
            ],
        ),
        ("b", vec![text_file("f1", b"abcdefghij")]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let result = compare(left, right);

    assert!(result.exact_match);
    assert_eq!(result.max_char5_jaccard, Some(1.0));
    assert_eq!(result.evidence.len(), 1);
    let top = &result.evidence[0];
    assert_eq!(top.kind, LexicalEvidenceKind::ByteIdenticalFile);
    assert_eq!(top.strength, 10);
    assert_eq!(top.left.file_id, "f1");
    assert_eq!(top.right.file_id, "f1");
    assert_eq!((top.left.start_byte, top.left.end_byte), (0, 10));
    assert_eq!((top.right.start_byte, top.right.end_byte), (0, 10));
    assert!(matches!(&top.left.provenance, SpanProvenance::RawFile(_)));
    assert!(matches!(&top.right.provenance, SpanProvenance::RawFile(_)));

    assert_eq!(result.linked_evidence.len(), 1);
    let linked = &result.linked_evidence[0];
    assert_eq!(linked.evidence.kind, LexicalEvidenceKind::ByteIdenticalFile);
    assert_eq!(linked.evidence.left.file_id, "f2");
    assert_eq!(linked.evidence.right.file_id, "f1");
    assert_eq!(linked.overlaps, vec![0]);

    // The right file is counted once even though two left files match it.
    assert_eq!(result.left_matched_coverage, Some(0.5));
    assert_eq!(result.right_matched_coverage, Some(1.0));
    assert_eq!(result.bilateral_min_coverage, Some(0.5));
    assert_eq!(result.spatial_distribution, 0.5);

    let top_pairs = result.evidence_span_pairs("pair-1");
    assert_eq!(top_pairs.len(), 1);
    assert_eq!(top_pairs[0].evidence_id.len(), 64);
    let linked_pairs = result.linked_evidence_span_pairs("pair-1");
    assert_eq!(linked_pairs.len(), 1);
    assert_eq!(
        linked_pairs[0].overlaps,
        vec![top_pairs[0].evidence_id.clone()]
    );

    // Long byte-identical files collapse all subset runs overlapping on both
    // sides; only the full-file span remains (linked list stays empty).
    let long_text = "abcdefghij".repeat(40);
    let long_run = build_run(&[
        ("a", vec![text_file("f1", long_text.as_bytes())]),
        ("b", vec![text_file("f1", long_text.as_bytes())]),
    ]);
    let long_result = compare(
        submission_by_id(&long_run, "a"),
        submission_by_id(&long_run, "b"),
    );
    assert!(long_result.exact_match);
    assert_eq!(long_result.evidence.len(), 1);
    assert_eq!(
        long_result.evidence[0].kind,
        LexicalEvidenceKind::ByteIdenticalFile
    );
    assert_eq!(long_result.evidence[0].strength, 400);
    assert_eq!(
        (
            long_result.evidence[0].left.start_byte,
            long_result.evidence[0].left.end_byte
        ),
        (0, 400)
    );
    assert!(long_result.linked_evidence.is_empty());
    assert_eq!(long_result.left_matched_coverage, Some(1.0));
    assert_eq!(long_result.right_matched_coverage, Some(1.0));
    assert!(long_result.matched_chunk_pairs > 0);
}

#[test]
fn multi_file_localized_subset_evidence_and_raw_verification() {
    let copied_left = "copied passage\nwith\ttabs and spacing here";
    let copied_right = "copied passage with tabs and spacing here";
    let left_unique = "qqqqq11111aaaaa22222zzzzz";
    let right_unique = "wwwww99999bbbbb88888yyyyy";

    let left_files = vec![
        text_file("f1", left_unique.as_bytes()),
        raw_file("f2", "notes.txt", MediaType::Text, copied_left.as_bytes()),
    ];
    let right_files = vec![
        text_file("f1", right_unique.as_bytes()),
        text_file("f2", copied_right.as_bytes()),
    ];
    let run = build_run(&[("a", left_files.clone()), ("b", right_files)]);

    // File input order is irrelevant to prepared lexical results.
    let reversed_left_files = vec![left_files[1].clone(), left_files[0].clone()];
    let reversed_run = build_run(&[
        ("a", reversed_left_files),
        (
            "b",
            vec![
                text_file("f1", right_unique.as_bytes()),
                text_file("f2", copied_right.as_bytes()),
            ],
        ),
    ]);

    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let result = compare(left, right);
    let reversed_result = compare(
        submission_by_id(&reversed_run, "a"),
        submission_by_id(&reversed_run, "b"),
    );
    assert_eq!(result, reversed_result);

    assert!(!result.exact_match);
    assert_eq!(result.max_char5_jaccard, Some(1.0));
    assert_eq!(result.matched_chunk_pairs, 1);
    assert_eq!(result.evidence.len(), 1);
    let span = &result.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ExactRun);
    assert_eq!(span.left.file_id, "f2");
    assert_eq!(span.right.file_id, "f2");
    assert_eq!(span.strength, 35);
    assert_eq!(
        (span.left.start_byte, span.left.end_byte),
        (0, copied_left.len() as u64)
    );
    assert_eq!(
        (span.right.start_byte, span.right.end_byte),
        (0, copied_right.len() as u64)
    );
    let left_raw =
        &copied_left.as_bytes()[span.left.start_byte as usize..span.left.end_byte as usize];
    let right_raw =
        &copied_right.as_bytes()[span.right.start_byte as usize..span.right.end_byte as usize];
    assert_eq!(span.left.excerpt_sha256, sha256_hex(left_raw));
    assert_eq!(span.right.excerpt_sha256, sha256_hex(right_raw));
    assert_eq!(span.left.excerpt_byte_length, copied_left.len() as u64);
    assert_eq!(span.right.excerpt_byte_length, copied_right.len() as u64);

    let left_total = (left_unique.len() + copied_left.len()) as f64;
    let right_total = (right_unique.len() + copied_right.len()) as f64;
    let left_coverage = copied_left.len() as f64 / left_total;
    let right_coverage = copied_right.len() as f64 / right_total;
    let left_cov = result.left_matched_coverage.expect("coverage available");
    let right_cov = result.right_matched_coverage.expect("coverage available");
    assert!((left_cov - left_coverage).abs() < 1e-12);
    assert!((right_cov - right_coverage).abs() < 1e-12);
    assert!(
        (result.bilateral_min_coverage.expect("bilateral") - left_coverage.min(right_coverage))
            .abs()
            < 1e-12
    );
    let expected_spatial =
        (copied_left.len() as f64 / left_total).min(copied_right.len() as f64 / right_total);
    assert!((result.spatial_distribution - expected_spatial).abs() < 1e-12);
    assert_eq!(result.localized_match_strength, 1.0);

    let pairs = result.evidence_span_pairs("pair-multi");
    assert_eq!(pairs.len(), 1);
    let batch = validate_evidence_batch("pair-multi", left, right, pairs);
    assert!(batch.rejected.is_empty());
    assert_eq!(batch.accepted.len(), 1);
}

#[test]
fn overlapping_chunks_and_duplicate_matches_do_not_inflate_evidence() {
    let prefix_left = "leftprefix";
    let prefix_right = "rightprefix";
    let shared = "repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789 repeated-block-0123456789";
    let left_text = format!("{prefix_left} {shared} lefttail");
    let right_text = format!("{prefix_right} {shared} righttail");
    let run = build_run(&[
        ("a", vec![text_file("f1", left_text.as_bytes())]),
        ("b", vec![text_file("f1", right_text.as_bytes())]),
    ]);
    let result = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    let left_submission = submission_by_id(&run, "a");
    let right_submission = submission_by_id(&run, "b");

    assert!(!result.exact_match);
    assert!(result.max_char5_jaccard.is_some());
    assert!(result.matched_chunk_pairs > 0);
    assert!(!result.evidence.is_empty());

    // Top evidence is non-overlapping per side; raw span pair keys are unique
    // across both top and linked evidence.
    let mut keys = std::collections::BTreeSet::new();
    for index in 0..result.evidence.len() {
        let span = &result.evidence[index];
        assert_eq!(span.left.file_id, "f1");
        assert_eq!(span.right.file_id, "f1");
        let key = (
            span.left.start_byte,
            span.left.end_byte,
            span.right.start_byte,
            span.right.end_byte,
        );
        assert!(keys.insert(key));
        for other in &result.evidence[index + 1..] {
            assert!(!intervals_overlap(
                span.left.start_byte,
                span.left.end_byte,
                other.left.start_byte,
                other.left.end_byte
            ));
            assert!(!intervals_overlap(
                span.right.start_byte,
                span.right.end_byte,
                other.right.start_byte,
                other.right.end_byte
            ));
        }
    }
    for linked in &result.linked_evidence {
        let span = &linked.evidence;
        let key = (
            span.left.start_byte,
            span.left.end_byte,
            span.right.start_byte,
            span.right.end_byte,
        );
        assert!(keys.insert(key));
        assert!(!linked.overlaps.is_empty());
    }
    assert!(
        result
            .evidence
            .windows(2)
            .all(|window| window[0].strength >= window[1].strength)
    );

    for coverage in [
        result.left_matched_coverage.unwrap(),
        result.right_matched_coverage.unwrap(),
    ] {
        assert!((0.0..=1.0).contains(&coverage));
    }
    assert!((0.0..=1.0).contains(&result.spatial_distribution));

    let mut all_pairs = result.evidence_span_pairs("pair-overlap");
    all_pairs.extend(
        result
            .linked_evidence_span_pairs("pair-overlap")
            .into_iter()
            .map(|linked| linked.evidence),
    );
    let batch =
        validate_evidence_batch("pair-overlap", left_submission, right_submission, all_pairs);
    assert!(batch.rejected.is_empty());
}

fn intervals_overlap(left_start: u64, left_end: u64, right_start: u64, right_end: u64) -> bool {
    left_start < right_end && right_start < left_end
}

fn cjk_range(start: u32, count: u32) -> String {
    (start..start + count).filter_map(char::from_u32).collect()
}

#[test]
fn chunk_provenance_uses_earliest_normalized_anchor_and_full_run_range() {
    let shared = cjk_range(0x4E00, 100);
    let left_text = format!("{}{}", cjk_range(0x5000, 200), shared);
    let right_text = format!("{}{}", cjk_range(0x6000, 200), shared);
    let run = build_run(&[
        ("a", vec![text_file("f1", left_text.as_bytes())]),
        ("b", vec![text_file("f1", right_text.as_bytes())]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let result = compare(left, right);

    assert_eq!(result.evidence.len(), 1);
    let evidence = &result.evidence[0];
    assert_eq!(evidence.strength, 100);
    // The shared run starts at scalar 200 (byte 600) and ends at byte 900.
    // Chunk 0's normalized window is 0..768 and chunk 1's is 576..900, so the
    // earliest anchor is chunk 0 even though the full run extends past it.
    assert_eq!(
        (evidence.left.start_byte, evidence.left.end_byte),
        (600, 900)
    );
    assert_eq!(
        (evidence.right.start_byte, evidence.right.end_byte),
        (600, 900)
    );

    let prepared_left = PreparedSubmission::new(left);
    let first_chunk_id = prepared_left.files()[0].chunks()[0].text_chunk().id.clone();
    match &evidence.left.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.chunk_id, first_chunk_id);
            assert_eq!(provenance.view_range, 600..900);
        }
        SpanProvenance::RawFile(_) => panic!("expected chunk provenance"),
    }
    match &evidence.right.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.view_range, 600..900);
        }
        SpanProvenance::RawFile(_) => panic!("expected chunk provenance"),
    }

    let pairs = result.evidence_span_pairs("pair-anchor");
    let batch = validate_evidence_batch("pair-anchor", left, right, pairs);
    assert!(batch.rejected.is_empty());
    assert_eq!(batch.accepted.len(), 1);
}

#[test]
fn unicode_normalization_reordering_and_scalar_strength() {
    let run = build_run(&[
        ("a", vec![text_file("f1", "Cafe\u{0301} test".as_bytes())]),
        ("b", vec![text_file("f1", "CAFÉ TEST".as_bytes())]),
        (
            "c",
            vec![text_file(
                "f1",
                "abcdef e\u{0301}\u{0323} ghijkl".as_bytes(),
            )],
        ),
        (
            "d",
            vec![text_file(
                "f1",
                "abcdef e\u{0323}\u{0301} ghijkl".as_bytes(),
            )],
        ),
        ("e", vec![text_file("f1", "壬癸甲乙丙丁戊".as_bytes())]),
        ("f", vec![text_file("f1", "子丑甲乙丙丁戊寅".as_bytes())]),
    ]);

    let normalized = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    assert!(!normalized.exact_match);
    assert_eq!(normalized.max_char5_jaccard, Some(1.0));
    assert_eq!(normalized.evidence.len(), 1);
    let span = &normalized.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ExactRun);
    assert_eq!(span.strength, 8);
    assert_eq!(span.left.file_id, "f1");
    assert_eq!(span.right.file_id, "f1");
    let left_text = raw_slice(submission_by_id(&run, "a"), "f1");
    let right_text = raw_slice(submission_by_id(&run, "b"), "f1");
    assert_eq!(
        &left_text.as_bytes()[span.left.start_byte as usize..span.left.end_byte as usize],
        left_text.as_bytes()
    );
    assert_eq!(
        &right_text.as_bytes()[span.right.start_byte as usize..span.right.end_byte as usize],
        right_text.as_bytes()
    );
    assert_eq!(span.left.excerpt_sha256, sha256_hex(left_text.as_bytes()));
    assert_eq!(span.right.excerpt_sha256, sha256_hex(right_text.as_bytes()));

    // Canonically equivalent combining-mark orders normalize to the same
    // sequence and cite the full raw envelope containing both marks.
    let reordered = compare(submission_by_id(&run, "c"), submission_by_id(&run, "d"));
    assert!(!reordered.exact_match);
    assert_eq!(reordered.max_char5_jaccard, Some(1.0));
    assert_eq!(reordered.evidence.len(), 1);
    let reordered_span = &reordered.evidence[0];
    let reordered_left = raw_slice(submission_by_id(&run, "c"), "f1");
    let reordered_right = raw_slice(submission_by_id(&run, "d"), "f1");
    assert_eq!(
        (reordered_span.left.start_byte, reordered_span.left.end_byte),
        (0, reordered_left.len() as u64)
    );
    assert_eq!(
        (
            reordered_span.right.start_byte,
            reordered_span.right.end_byte
        ),
        (0, reordered_right.len() as u64)
    );

    // Strength counts Unicode scalars, not raw bytes.
    let cjk = compare(submission_by_id(&run, "e"), submission_by_id(&run, "f"));
    assert_eq!(cjk.evidence.len(), 1);
    let cjk_span = &cjk.evidence[0];
    assert_eq!(cjk_span.kind, LexicalEvidenceKind::ExactRun);
    assert_eq!(cjk_span.strength, 5);
    // Each CJK scalar is three UTF-8 bytes; the shared five-scalar run spans
    // bytes 6..21 on both sides, not 5 raw bytes.
    assert_eq!((cjk_span.left.start_byte, cjk_span.left.end_byte), (6, 21));
    assert_eq!(
        (cjk_span.right.start_byte, cjk_span.right.end_byte),
        (6, 21)
    );
    assert_eq!(
        cjk_span.left.excerpt_sha256,
        sha256_hex("甲乙丙丁戊".as_bytes())
    );
    assert_eq!(
        cjk_span.right.excerpt_sha256,
        sha256_hex("甲乙丙丁戊".as_bytes())
    );
}

#[test]
fn repeated_1mib_identical_input_is_bounded_and_reserves_exact_file_span() {
    let content = vec![b'a'; 1_048_576];
    let run = build_run(&[
        ("a", vec![text_file("f1", &content)]),
        ("b", vec![text_file("f1", &content)]),
    ]);
    let result = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));

    assert!(result.exact_match);
    assert_eq!(result.max_char5_jaccard, Some(1.0));
    assert_eq!(
        result.max_char5_jaccard_ratio,
        Some(Char5Jaccard {
            intersection: 1,
            union: 1
        })
    );
    // 5461 fixed 256-scalar windows over 1 MiB; every chunk pair shares the
    // single 'aaaaa' gram, and the full chunk run supplies a unique raw key.
    assert_eq!(result.matched_chunk_pairs, 29_822_521);
    assert_eq!(result.evidence.len(), 1);
    let span = &result.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ByteIdenticalFile);
    assert_eq!(span.strength, 1_048_576);
    assert_eq!((span.left.start_byte, span.left.end_byte), (0, 1_048_576));
    assert_eq!((span.right.start_byte, span.right.end_byte), (0, 1_048_576));
    assert!(matches!(&span.left.provenance, SpanProvenance::RawFile(_)));
    assert!(matches!(&span.right.provenance, SpanProvenance::RawFile(_)));
    assert!(result.linked_evidence.is_empty());
    assert_eq!(result.left_matched_coverage, Some(1.0));
    assert_eq!(result.right_matched_coverage, Some(1.0));
    assert_eq!(result.spatial_distribution, 1.0);
    assert!(result.near_duplicate);
    assert_eq!(
        result.near_duplicate_ratio,
        Some(Char5Jaccard {
            intersection: 1,
            union: 1
        })
    );
}

#[test]
fn repeated_sequence_runs_stay_deduplicated_without_exact_file_span() {
    let left_text = "a".repeat(1000);
    let right_text = format!("{} ", "a".repeat(1000));
    let run = build_run(&[
        ("a", vec![text_file("f1", left_text.as_bytes())]),
        ("b", vec![text_file("f1", right_text.as_bytes())]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let result = compare(left, right);

    assert!(!result.exact_match);
    assert_eq!(result.max_char5_jaccard, Some(1.0));
    // Five overlapping chunks per side; every chunk pair shares grams.
    assert_eq!(result.matched_chunk_pairs, 25);
    assert!(!result.evidence.is_empty());
    assert!(
        result
            .evidence
            .iter()
            .all(|entry| entry.kind == LexicalEvidenceKind::ExactRun)
    );
    assert!(result.near_duplicate);
    let pairs = result.evidence_span_pairs("pair-repeated");
    let batch = validate_evidence_batch("pair-repeated", left, right, pairs);
    assert!(batch.rejected.is_empty());
    assert_eq!(batch.accepted.len(), result.evidence.len());
}

#[test]
fn exact_file_reservation_beats_shifted_expansion_runs() {
    let raw = "\u{FDFA}\u{FDFA}";
    let run = build_run(&[
        ("a", vec![text_file("f1", raw.as_bytes())]),
        ("b", vec![text_file("f1", raw.as_bytes())]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let result = compare(left, right);

    assert!(result.exact_match);
    assert_eq!(result.matched_chunk_pairs, 1);
    assert_eq!(result.evidence.len(), 1);
    let span = &result.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ByteIdenticalFile);
    assert_eq!(span.strength, 6);
    assert_eq!((span.left.start_byte, span.left.end_byte), (0, 6));
    assert_eq!((span.right.start_byte, span.right.end_byte), (0, 6));
    assert!(matches!(&span.left.provenance, SpanProvenance::RawFile(_)));
    assert!(matches!(&span.right.provenance, SpanProvenance::RawFile(_)));
    assert!(result.linked_evidence.is_empty());
    assert_eq!(result.left_matched_coverage, Some(1.0));
    assert_eq!(result.right_matched_coverage, Some(1.0));

    let pairs = result.evidence_span_pairs("pair-expansion");
    let batch = validate_evidence_batch("pair-expansion", left, right, pairs);
    assert!(batch.rejected.is_empty());
    assert_eq!(batch.accepted.len(), 1);
}

#[test]
fn normalized_boundary_provenance_uses_earliest_chunk_by_first_scalar() {
    // Raw order places acute marks before low combining marks while NFKC
    // canonical ordering puts the low-class marks first. Chunk 0 therefore
    // spans raw bytes contributed by late marks, so a raw-start chunk lookup
    // would select chunk 0 for a shared run whose first normalized scalar is
    // past scalar 256 and belongs to chunk 1.
    let high_marks = "\u{0301}".repeat(20);
    let left_low_marks = "\u{0323}".repeat(60);
    let right_low_marks = "\u{0327}".repeat(60);
    let left_text = format!("{}{}{}{}", "x".repeat(240), "-", high_marks, left_low_marks);
    let right_text = format!(
        "{}{}{}{}",
        "y".repeat(240),
        "-",
        high_marks,
        right_low_marks
    );
    let run = build_run(&[
        ("a", vec![text_file("f1", left_text.as_bytes())]),
        ("b", vec![text_file("f1", right_text.as_bytes())]),
    ]);
    let left = submission_by_id(&run, "a");
    let right = submission_by_id(&run, "b");
    let prepared_left = PreparedSubmission::new(left);
    let prepared_right = PreparedSubmission::new(right);
    let result = compare_prepared(&prepared_left, &prepared_right)
        .expect("prepared comparison should succeed");

    assert!(!result.exact_match);
    assert_eq!(result.matched_chunk_pairs, 1);
    assert_eq!(result.evidence.len(), 1);
    let span = &result.evidence[0];
    assert_eq!(span.kind, LexicalEvidenceKind::ExactRun);
    assert_eq!(span.strength, 20);
    assert_eq!((span.left.start_byte, span.left.end_byte), (241, 281));
    assert_eq!((span.right.start_byte, span.right.end_byte), (241, 281));

    let left_file = &prepared_left.files()[0];
    let chunks = left_file.chunks();
    assert_eq!(chunks.len(), 2);
    let chunk0 = chunks[0].text_chunk();
    let chunk1 = chunks[1].text_chunk();
    assert!(chunk0.raw_range.start <= 241 && 241 < chunk0.raw_range.end);
    assert!(chunk1.raw_range.start <= 241 && 281 <= chunk1.raw_range.end);
    let SpanProvenance::Chunk(provenance) = &span.left.provenance else {
        panic!("normalized run should carry chunk provenance");
    };
    assert_eq!(provenance.chunk_id, chunk1.id);
    assert_eq!(provenance.view_range, 361..401);
    assert!(
        !(chunk0.view_range.start <= provenance.view_range.start
            && provenance.view_range.start < chunk0.view_range.end)
    );
    assert!(chunk1.view_range.start <= provenance.view_range.start);
    assert!(provenance.view_range.end <= chunk1.view_range.end);
    assert!(provenance.view_range.start >= 271);

    let SpanProvenance::Chunk(right_provenance) = &span.right.provenance else {
        panic!("normalized run should carry chunk provenance");
    };
    let right_file = &prepared_right.files()[0];
    assert_eq!(
        right_provenance.chunk_id,
        right_file.chunks()[1].text_chunk().id
    );
    assert_eq!(right_provenance.view_range, 361..401);

    let pairs = result.evidence_span_pairs("pair-boundary");
    let batch = validate_evidence_batch("pair-boundary", left, right, pairs);
    assert!(batch.rejected.is_empty());
    assert_eq!(batch.accepted.len(), 1);
}

#[test]
fn near_duplicate_is_file_pair_maximum_and_separate_from_chunk_maximum() {
    // Chunk maximum is 1.0 on the shared 'a' chunk while whole-file 5-gram
    // Jaccard stays below 0.9 because the right file has a distinct tail.
    let run = build_run(&[
        ("a", vec![text_file("f1", "a".repeat(300).as_bytes())]),
        (
            "b",
            vec![text_file(
                "f1",
                format!("{}{}", "a".repeat(300), "b".repeat(300)).as_bytes(),
            )],
        ),
    ]);
    let high_chunk = compare(submission_by_id(&run, "a"), submission_by_id(&run, "b"));
    assert_eq!(high_chunk.max_char5_jaccard, Some(1.0));
    assert!(!high_chunk.near_duplicate);
    assert!(
        high_chunk
            .near_duplicate_ratio
            .expect("ratio available")
            .value()
            < 0.9
    );

    // Datasets-aligned maximum compares one admitted file per side, never a
    // concatenation of all files on a side.
    let concatenation_run = build_run(&[
        (
            "a",
            vec![text_file(
                "f1",
                format!("{}{}", "a".repeat(10), "b".repeat(10)).as_bytes(),
            )],
        ),
        (
            "b",
            vec![
                text_file("f1", "a".repeat(10).as_bytes()),
                text_file("f2", "b".repeat(10).as_bytes()),
            ],
        ),
    ]);
    let file_pair_max = compare(
        submission_by_id(&concatenation_run, "a"),
        submission_by_id(&concatenation_run, "b"),
    );
    assert!(!file_pair_max.near_duplicate);

    // Both-empty 5-gram sets compare the stripped sequences for equality.
    let empty_run = build_run(&[
        ("a", vec![text_file("f1", b"abc")]),
        ("b", vec![text_file("f1", b"abc ")]),
        ("c", vec![text_file("f1", b"abd")]),
    ]);
    let equal_short = compare(
        submission_by_id(&empty_run, "a"),
        submission_by_id(&empty_run, "b"),
    );
    assert!(equal_short.near_duplicate);
    assert_eq!(equal_short.near_duplicate_ratio, None);
    let unequal_short = compare(
        submission_by_id(&empty_run, "a"),
        submission_by_id(&empty_run, "c"),
    );
    assert!(!unequal_short.near_duplicate);
    assert_eq!(unequal_short.near_duplicate_ratio, None);

    assert!(
        PreparedSubmission::new(submission_by_id(&empty_run, "a"))
            .is_near_duplicate(&PreparedSubmission::new(submission_by_id(&empty_run, "b")))
    );
}
