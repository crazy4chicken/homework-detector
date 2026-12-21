mod common;

use std::ops::Range;

use common::{
    DEFAULT_FILE_ID, RUN_COHORT, input_with, manifest_for, memberships, prepared, raw_file, seal,
    sha256_hex, submission, text_file,
};
use homework_core::chunks::{TextChunk, chunks};
use homework_core::evidence::{
    ChunkProvenance, EvidenceAnnotation, EvidenceSpanPair, EvidenceValidation, LineColumn,
    RawFileProvenance, RawSpan, Side, SpanFactory, SpanProvenance, TextEncoding, evidence_id,
    evidence_pair, validate_evidence_batch, verified_span,
};
use homework_core::views::{NormalizedView, VIEW_ID, VIEW_VERSION};
use homework_core::{
    DetectionError, ExclusionOwner, ExclusionReason, MediaType, PreparedRun, SnapshotFile,
    SnapshotSubmission, Submission,
};

fn prepare_submissions(submissions: Vec<Submission>) -> PreparedRun {
    let cohorts = {
        let entries: Vec<(&str, &str)> = submissions
            .iter()
            .map(|item| (item.submission_id.as_str(), RUN_COHORT))
            .collect();
        memberships(&entries)
    };
    let run = seal(input_with(
        submissions,
        cohorts,
        manifest_for(&[RUN_COHORT]),
    ));
    match run.prepare() {
        Ok(prepared) => prepared,
        Err(error) => panic!("expected prepare to succeed: {error:?}"),
    }
}

fn owner(submission_id: &str) -> ExclusionOwner {
    ExclusionOwner::Submission(submission_id.into())
}

fn chunks_for(
    submission: &SnapshotSubmission,
    file: &SnapshotFile,
    view: &NormalizedView,
) -> Vec<TextChunk> {
    chunks(&owner(submission.submission_id()), file, view)
}

fn view_for(file: &SnapshotFile) -> NormalizedView {
    NormalizedView::new(file.text())
}

fn full_span(side: Side, file: &SnapshotFile, view: &NormalizedView) -> RawSpan {
    match verified_span(side, file, view, None, 0..file.decoded_byte_length()) {
        Ok(span) => span,
        Err(error) => panic!("expected full-file span to verify: {error:?}"),
    }
}

fn run_span(
    owner: &ExclusionOwner,
    side: Side,
    file: &SnapshotFile,
    view: &NormalizedView,
    chunks: &[TextChunk],
    view_range: Range<usize>,
) -> Result<RawSpan, DetectionError> {
    SpanFactory::new(owner, file, view, chunks).for_run(side, view_range)
}

fn refit_excerpt(span: &mut RawSpan, file: &SnapshotFile) {
    let start = span.start_byte as usize;
    let end = span.end_byte as usize;
    let bytes = &file.text().as_bytes()[start..end];
    span.excerpt_sha256 = sha256_hex(bytes);
    span.excerpt_byte_length = (end - start) as u64;
}

fn expect_rejected(
    pair_id: &str,
    left: &SnapshotSubmission,
    right: &SnapshotSubmission,
    pair: EvidenceSpanPair,
    expected_code: &str,
) {
    let evidence_id = pair.evidence_id.clone();
    let batch = validate_evidence_batch(pair_id, left, right, vec![pair]);
    assert!(
        batch.accepted.is_empty(),
        "expected rejection for {expected_code}"
    );
    assert_eq!(batch.validations.len(), 1);
    let validation = &batch.validations[0];
    assert_eq!(validation.evidence_id, evidence_id);
    assert!(!validation.valid);
    assert_eq!(validation.reason.as_deref(), Some(expected_code));
    assert_eq!(batch.rejected.len(), 1);
    assert_eq!(batch.rejected[0].evidence_id, evidence_id);
    assert_eq!(batch.rejected[0].reason, expected_code);
}
#[test]
fn exact_file_provenance_verifies_and_validates_full_file() {
    let run = prepared(&[("s1", "alpha"), ("s2", "alpha")]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);

    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);

    assert_eq!(left.side, Side::Left);
    assert_eq!(right.side, Side::Right);
    assert_eq!(left.file_id, DEFAULT_FILE_ID);
    assert_eq!(left.content_sha256, sha256_hex(b"alpha"));
    assert_eq!(left.start_byte, 0);
    assert_eq!(left.end_byte, 5);
    assert_eq!(left.encoding, TextEncoding::Utf8);
    assert_eq!(left.view.view_id, VIEW_ID);
    assert_eq!(left.view.view_version, VIEW_VERSION);
    assert_eq!(left.excerpt_sha256, sha256_hex(b"alpha"));
    assert_eq!(left.excerpt_byte_length, 5);
    assert_eq!(
        left.line_column,
        LineColumn::Available {
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 6,
        }
    );
    match &left.provenance {
        SpanProvenance::RawFile(provenance) => {
            assert_eq!(provenance.file_id, DEFAULT_FILE_ID);
            assert_eq!(provenance.content_sha256, left.content_sha256);
        }
        other => panic!("expected raw-file provenance, got {other:?}"),
    }

    let pair = evidence_pair(
        "pair-1",
        left.clone(),
        right.clone(),
        vec![EvidenceAnnotation::Boilerplate],
    );
    assert_eq!(pair.evidence_id, evidence_id("pair-1", &left, &right));

    let batch = validate_evidence_batch(
        "pair-1",
        left_submission,
        right_submission,
        vec![pair.clone()],
    );
    assert_eq!(batch.accepted, vec![pair.clone()]);
    assert_eq!(
        batch.validations,
        vec![EvidenceValidation {
            evidence_id: pair.evidence_id.clone(),
            valid: true,
            reason: None,
        }]
    );
    assert!(batch.rejected.is_empty());
}

#[test]
fn raw_file_span_requires_complete_nonempty_file() {
    let run = prepared(&[("s1", "abc"), ("s2", "abc")]);
    let submissions = run.submissions();
    let file = &submissions[0].files()[0];
    let view = view_for(file);

    let error = match verified_span(Side::Left, file, &view, None, 0..2) {
        Ok(_) => panic!("partial raw-file span must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.code, "evidence_raw_file_bounds");
    assert!(!error.message.contains("abc"));

    let error = match verified_span(Side::Left, file, &view, None, 0..0) {
        Ok(_) => panic!("zero-length raw-file span must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.code, "evidence_span_bounds");

    let empty_run = prepared(&[("e1", ""), ("e2", "")]);
    let empty_file = &empty_run.submissions()[0].files()[0];
    assert_eq!(empty_file.decoded_byte_length(), 0);
    let empty_view = view_for(empty_file);
    let error = match verified_span(Side::Left, empty_file, &empty_view, None, 0..0) {
        Ok(_) => panic!("empty file must not emit a zero-length span"),
        Err(error) => error,
    };
    assert_eq!(error.code, "evidence_span_bounds");
}

#[test]
fn evidence_id_is_deterministic_and_commits_source_fields() {
    let run = prepared(&[("s1", "alpha"), ("s2", "alpha")]);
    let submissions = run.submissions();
    let left_file = &submissions[0].files()[0];
    let right_file = &submissions[1].files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);

    let base = evidence_id("pair-1", &left, &right);
    assert_eq!(base.len(), 64);
    assert!(
        base.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert_eq!(base, evidence_id("pair-1", &left, &right));
    assert_ne!(base, evidence_id("pair-2", &left, &right));

    let mut changed = left.clone();
    changed.start_byte += 1;
    assert_ne!(base, evidence_id("pair-1", &changed, &right));

    let mut changed = left.clone();
    changed.end_byte -= 1;
    assert_ne!(base, evidence_id("pair-1", &changed, &right));

    let mut changed = right.clone();
    changed.content_sha256 = "0".repeat(64);
    assert_ne!(base, evidence_id("pair-1", &left, &changed));

    let mut changed = left.clone();
    changed.file_id = "other".to_owned();
    assert_ne!(base, evidence_id("pair-1", &changed, &right));

    let mut changed = left.clone();
    changed.view.view_version = "v2".to_owned();
    assert_ne!(base, evidence_id("pair-1", &changed, &right));

    // Frozen evidence-ID domain commits file-aware fields, not the side label;
    // identical left/right field values therefore yield the same digest.
    assert_eq!(base, evidence_id("pair-1", &right, &left));

    let mut distinct_left = left.clone();
    distinct_left.file_id = "left-file".to_owned();
    distinct_left.end_byte = 4;
    let mut distinct_right = right.clone();
    distinct_right.file_id = "right-file".to_owned();
    distinct_right.end_byte = 5;
    assert_ne!(
        evidence_id("pair-1", &distinct_left, &distinct_right),
        evidence_id("pair-1", &distinct_right, &distinct_left)
    );
}

#[test]
fn chunk_provenance_allows_overlap_extension_and_uses_smallest_ordinal() {
    let body = "a".repeat(520);
    let run = prepared(&[("s1", body.as_str()), ("s2", body.as_str())]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_owner = owner(left_submission.submission_id());
    let right_owner = owner(right_submission.submission_id());
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);

    let left_chunks = chunks_for(left_submission, left_file, &left_view);
    let right_chunks = chunks_for(right_submission, right_file, &right_view);
    assert_eq!(left_chunks.len(), 3);
    assert_eq!(left_chunks[0].raw_range, 0..256);
    assert_eq!(left_chunks[1].raw_range, 192..448);
    assert_eq!(left_chunks[2].raw_range, 384..520);

    // Start in the overlap of chunks 0 and 1; the run extends far past chunk 0.
    let left = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        200..480,
    ) {
        Ok(span) => span,
        Err(error) => panic!("overlap-spanning chunk span must verify: {error:?}"),
    };
    let right = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        200..480,
    ) {
        Ok(span) => span,
        Err(error) => panic!("overlap-spanning chunk span must verify: {error:?}"),
    };
    match &left.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.chunk_id, left_chunks[0].id);
            assert_eq!(provenance.view_range, 200..480);
        }
        other => panic!("expected chunk provenance, got {other:?}"),
    }
    assert_eq!((left.start_byte, left.end_byte), (200, 480));
    assert_eq!(right.start_byte, 200);
    assert_eq!(right.end_byte, 480);

    let pair = evidence_pair("pair-overlap", left.clone(), right.clone(), Vec::new());
    let batch = validate_evidence_batch(
        "pair-overlap",
        left_submission,
        right_submission,
        vec![pair.clone()],
    );
    assert_eq!(batch.accepted, vec![pair]);
    assert!(batch.rejected.is_empty());

    // Choosing the later overlapping chunk for the same run start violates the
    // smallest-ordinal chunk provenance rule.
    let mut wrong_left = left.clone();
    wrong_left.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: left_chunks[1].id.clone(),
        view_range: 200..480,
    });
    let mut wrong_right = right.clone();
    wrong_right.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: right_chunks[1].id.clone(),
        view_range: 200..480,
    });
    let wrong_pair = evidence_pair("pair-wrong", wrong_left, wrong_right, Vec::new());
    expect_rejected(
        "pair-wrong",
        left_submission,
        right_submission,
        wrong_pair,
        "evidence_chunk_provenance",
    );

    // A run starting in chunk 1 is bound to chunk 1 and may extend past that
    // chunk's normalized window and raw envelope.
    let boundary_left = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        300..470,
    ) {
        Ok(span) => span,
        Err(error) => panic!("chunk 1 must contain start 300: {error:?}"),
    };
    let boundary_right = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        300..470,
    ) {
        Ok(span) => span,
        Err(error) => panic!("chunk 1 must contain start 300: {error:?}"),
    };
    match &boundary_left.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.chunk_id, left_chunks[1].id);
            assert_eq!(provenance.view_range, 300..470);
        }
        other => panic!("expected chunk provenance, got {other:?}"),
    }
    let boundary_pair = evidence_pair("pair-boundary", boundary_left, boundary_right, Vec::new());
    let batch = validate_evidence_batch(
        "pair-boundary",
        left_submission,
        right_submission,
        vec![boundary_pair.clone()],
    );
    assert_eq!(batch.accepted, vec![boundary_pair.clone()]);
    assert!(batch.rejected.is_empty());

    // A run start outside the available chunk set is rejected at creation.
    let error = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks[..1],
        300..400,
    ) {
        Ok(_) => panic!("span start outside chunk 1 must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.code, "evidence_chunk_containment");

    // Mutating provenance to a chunk that does not contain the first normalized
    // scalar is rejected at emission.
    let mut outside = boundary_pair.clone();
    outside.left.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: left_chunks[0].id.clone(),
        view_range: 300..470,
    });
    expect_rejected(
        "pair-boundary",
        left_submission,
        right_submission,
        outside,
        "evidence_chunk_containment",
    );

    // A normalized view range whose raw envelope differs from the span range
    // is rejected, as is an invalid normalized range.
    let mut drift = boundary_pair.clone();
    drift.left.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: left_chunks[1].id.clone(),
        view_range: 300..471,
    });
    expect_rejected(
        "pair-boundary",
        left_submission,
        right_submission,
        drift,
        "evidence_raw_envelope_mismatch",
    );

    let mut invalid_range = boundary_pair.clone();
    invalid_range.left.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: left_chunks[1].id.clone(),
        view_range: 999..1000,
    });
    expect_rejected(
        "pair-boundary",
        left_submission,
        right_submission,
        invalid_range,
        "evidence_view_range",
    );
}

#[test]
fn span_factory_rejects_corrupted_chunk_metadata() {
    let body = "a".repeat(300);
    let run = prepared(&[("s1", body.as_str()), ("s2", body.as_str())]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let file = &left_submission.files()[0];
    let file_owner = owner(left_submission.submission_id());
    let view = view_for(file);
    let file_chunks = chunks_for(left_submission, file, &view);
    assert_eq!(file_chunks.len(), 2);
    let valid_chunk = &file_chunks[0];

    let valid = match run_span(
        &file_owner,
        Side::Left,
        file,
        &view,
        std::slice::from_ref(valid_chunk),
        10..20,
    ) {
        Ok(span) => span,
        Err(error) => panic!("valid chunk span must verify: {error:?}"),
    };
    assert_eq!(valid.end_byte, 20);
    match &valid.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.chunk_id, valid_chunk.id);
            assert_eq!(provenance.view_range, 10..20);
        }
        other => panic!("expected chunk provenance, got {other:?}"),
    }

    // Raw-only construction of chunk provenance is rejected; chunk spans must
    // carry their normalized run range through SpanFactory.
    assert_eq!(
        verified_span(Side::Left, file, &view, Some(valid_chunk), 10..20)
            .expect_err("raw-only chunk construction must reject")
            .code,
        "evidence_chunk_view_range_required"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.owner = owner("other-submission");
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("owner mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.file_id = "other".to_owned();
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("file mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.content_sha256 = "0".repeat(64);
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("hash mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.view_id = "other-view";
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("view id mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.view_version = "v2";
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("view version mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.scalar_count += 1;
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("scalar count mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.view_scalar_start += 1;
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("scalar start mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.view_range = 0..10;
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            5..15,
        )
        .expect_err("view range mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.id = "A".repeat(64);
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("malformed chunk id must reject")
        .code,
        "evidence_chunk_id"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.raw_range = 0..1000;
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("chunk raw range beyond file must reject")
        .code,
        "evidence_chunk_provenance"
    );

    let mut corrupted = valid_chunk.clone();
    corrupted.raw_range = 100..200;
    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(&corrupted),
            10..20,
        )
        .expect_err("chunk raw range mismatch must reject")
        .code,
        "evidence_chunk_provenance"
    );

    assert_eq!(
        run_span(
            &file_owner,
            Side::Left,
            file,
            &view,
            std::slice::from_ref(valid_chunk),
            10..301,
        )
        .expect_err("span end beyond file must reject")
        .code,
        "evidence_span_bounds"
    );
}

#[test]
fn unicode_line_and_column_boundaries_are_checked() {
    let text = "aé\nβγ\r\nz\rlast";
    let run = prepared(&[("u1", text), ("u2", text)]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_owner = owner(left_submission.submission_id());
    let right_owner = owner(right_submission.submission_id());
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    let left_chunks = chunks_for(left_submission, left_file, &left_view);
    let right_chunks = chunks_for(right_submission, right_file, &right_view);
    assert_eq!(left_chunks.len(), 1);
    assert_eq!(right_chunks.len(), 1);
    assert_eq!(left_chunks[0].raw_range, 0..text.len());
    assert_eq!(left_view.text(), "aé βγ z last");

    let span = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        4..8,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    assert_eq!(
        span.line_column,
        LineColumn::Available {
            start_line: 2,
            start_column: 1,
            end_line: 2,
            end_column: 3,
        }
    );

    let span = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        1..6,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    assert_eq!(
        span.line_column,
        LineColumn::Available {
            start_line: 1,
            start_column: 2,
            end_line: 2,
            end_column: 2,
        }
    );

    let span = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        9..15,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    assert_eq!((span.start_byte, span.end_byte), (10, 16));
    assert_eq!(
        span.line_column,
        LineColumn::Available {
            start_line: 3,
            start_column: 1,
            end_line: 4,
            end_column: 5,
        }
    );

    let span = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        4..9,
    ) {
        Ok(span) => span,
        Err(error) => panic!("CRLF prefix span must verify: {error:?}"),
    };
    assert_eq!((span.start_byte, span.end_byte), (4, 10));
    assert_eq!(
        span.line_column,
        LineColumn::Available {
            start_line: 2,
            start_column: 1,
            end_line: 3,
            end_column: 1,
        }
    );

    let left = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        4..8,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    let right = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        4..8,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    let pair = evidence_pair("pair-unicode", left.clone(), right, Vec::new());
    let batch = validate_evidence_batch(
        "pair-unicode",
        left_submission,
        right_submission,
        vec![pair.clone()],
    );
    assert_eq!(batch.accepted, vec![pair]);
    assert!(batch.rejected.is_empty());

    // A manually corrupted range splitting a UTF-8 scalar cannot carry
    // available line/column positions.
    let right_unicode = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        4..8,
    ) {
        Ok(span) => span,
        Err(error) => panic!("unicode span must verify: {error:?}"),
    };
    let mut split = left.clone();
    split.start_byte = 2;
    split.end_byte = 3;
    refit_excerpt(&mut split, left_file);
    let split_pair = evidence_pair(
        "pair-split",
        split.clone(),
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-split",
        left_submission,
        right_submission,
        split_pair,
        "evidence_scalar_boundary",
    );

    // Caller-supplied unavailable diagnostics are rejected; only the derived
    // static boundary reason passes line/column validation.
    let mut arbitrary_reason = split.clone();
    arbitrary_reason.line_column = LineColumn::Unavailable {
        reason: "split UTF-8 scalar".to_owned(),
    };
    let arbitrary_pair = evidence_pair(
        "pair-arbitrary-reason",
        arbitrary_reason,
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-arbitrary-reason",
        left_submission,
        right_submission,
        arbitrary_pair,
        "evidence_line_column_unavailable",
    );

    let mut derived_reason = split;
    derived_reason.line_column = LineColumn::Unavailable {
        reason: "offsets are not valid UTF-8 scalar boundaries".to_owned(),
    };
    let derived_pair = evidence_pair(
        "pair-derived-reason",
        derived_reason,
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-derived-reason",
        left_submission,
        right_submission,
        derived_pair,
        "evidence_raw_envelope_mismatch",
    );

    let mut wrong_column = left.clone();
    wrong_column.line_column = LineColumn::Available {
        start_line: 2,
        start_column: 2,
        end_line: 2,
        end_column: 3,
    };
    let wrong_pair = evidence_pair(
        "pair-column",
        wrong_column,
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-column",
        left_submission,
        right_submission,
        wrong_pair,
        "evidence_line_column_mismatch",
    );

    let mut zero_column = left.clone();
    zero_column.line_column = LineColumn::Available {
        start_line: 2,
        start_column: 0,
        end_line: 2,
        end_column: 3,
    };
    let zero_pair = evidence_pair("pair-zero", zero_column, right_unicode.clone(), Vec::new());
    expect_rejected(
        "pair-zero",
        left_submission,
        right_submission,
        zero_pair,
        "evidence_line_column_mismatch",
    );

    let mut empty_reason = left.clone();
    empty_reason.line_column = LineColumn::Unavailable {
        reason: String::new(),
    };
    let empty_pair = evidence_pair(
        "pair-empty-reason",
        empty_reason,
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-empty-reason",
        left_submission,
        right_submission,
        empty_pair,
        "evidence_line_column_unavailable",
    );

    let mut control_reason = left.clone();
    control_reason.line_column = LineColumn::Unavailable {
        reason: "line\nbreak".to_owned(),
    };
    let control_pair = evidence_pair(
        "pair-control-reason",
        control_reason,
        right_unicode.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-control-reason",
        left_submission,
        right_submission,
        control_pair,
        "evidence_line_column_unavailable",
    );

    let mut forged_reason = left;
    forged_reason.line_column = LineColumn::Unavailable {
        reason: "offsets are not valid UTF-8 scalar boundaries".to_owned(),
    };
    let forged_pair = evidence_pair(
        "pair-forged-reason",
        forged_reason,
        right_unicode,
        Vec::new(),
    );
    expect_rejected(
        "pair-forged-reason",
        left_submission,
        right_submission,
        forged_pair,
        "evidence_line_column_unavailable",
    );
}

#[test]
fn batch_rejects_each_corruption_with_redacted_reasons() {
    let secret = "TOP_SECRET_ESSAY_CONTENT_9271";
    let run = prepared(&[("s1", secret), ("s2", secret)]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);
    let base = evidence_pair("pair-corrupt", left.clone(), right.clone(), Vec::new());

    let mut pair = base.clone();
    pair.left.side = Side::Right;
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_side_mismatch",
    );

    let mut pair = base.clone();
    pair.right.side = Side::Left;
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_side_mismatch",
    );

    let mut pair = base.clone();
    pair.left.view.view_version = "v2".to_owned();
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_view_mismatch",
    );

    let mut pair = base.clone();
    pair.right.view.view_id = "other-view".to_owned();
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_view_mismatch",
    );

    let mut pair = base.clone();
    pair.left.content_sha256 = sha256_hex(b"different");
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_file_hash_mismatch",
    );

    let mut pair = base.clone();
    pair.left.file_id = "missing-file".to_owned();
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_file_not_found",
    );

    let mut pair = base.clone();
    let start = pair.left.start_byte;
    pair.left.end_byte = start;
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_span_bounds",
    );

    let mut pair = base.clone();
    pair.left.end_byte = left_file.decoded_byte_length() as u64 + 1;
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_span_bounds",
    );

    let mut pair = base.clone();
    pair.left.excerpt_byte_length -= 1;
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_excerpt_length_mismatch",
    );

    let mut pair = base.clone();
    pair.left.excerpt_sha256 = sha256_hex(b"wrong-excerpt");
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_excerpt_hash_mismatch",
    );

    let mut pair = base.clone();
    let file_id = pair.left.file_id.clone();
    pair.left.provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id,
        content_sha256: sha256_hex(b"different"),
    });
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_provenance_mismatch",
    );

    let mut pair = base.clone();
    pair.left.end_byte = 3;
    pair.left.line_column = LineColumn::Available {
        start_line: 1,
        start_column: 1,
        end_line: 1,
        end_column: 4,
    };
    refit_excerpt(&mut pair.left, left_file);
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_provenance_bounds",
    );

    let mut pair = base.clone();
    pair.left.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: "0".repeat(64),
        view_range: 0..left_file.decoded_byte_length(),
    });
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_chunk_not_found",
    );

    let mut pair = base.clone();
    pair.left.line_column = LineColumn::Available {
        start_line: 1,
        start_column: 2,
        end_line: 1,
        end_column: secret.chars().count() as u32 + 1,
    };
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_line_column_mismatch",
    );

    let mut pair = base.clone();
    pair.left.line_column = LineColumn::Available {
        start_line: 0,
        start_column: 1,
        end_line: 1,
        end_column: secret.chars().count() as u32 + 1,
    };
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_line_column_mismatch",
    );

    let mut pair = base.clone();
    pair.evidence_id = "0".repeat(64);
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_id_mismatch",
    );

    // Every rejection reason is static and carries no excerpt content.
    let mut leaked = base.clone();
    leaked.left.excerpt_sha256 = sha256_hex(b"wrong");
    let leaked_batch = validate_evidence_batch(
        "pair-corrupt",
        left_submission,
        right_submission,
        vec![leaked],
    );
    let reason = leaked_batch.validations[0]
        .reason
        .clone()
        .expect("rejected validation must carry a reason");
    assert!(!reason.contains(secret));
    assert!(!reason.contains("TOP_SECRET"));
    assert!(!leaked_batch.rejected[0].reason.contains(secret));
    assert!(
        reason
            .chars()
            .all(|character| character.is_ascii_lowercase() || character == '_')
    );

    let error = match verified_span(
        Side::Left,
        left_file,
        &left_view,
        None,
        0..left_file.decoded_byte_length() + 1,
    ) {
        Ok(_) => panic!("out-of-bounds span must fail"),
        Err(error) => error,
    };
    assert!(!error.message.contains(secret));
    assert!(!error.message.contains("TOP_SECRET"));

    let mut pair = base.clone();
    pair.left.line_column = LineColumn::Unavailable {
        reason: format!("excerpt: {secret}"),
    };
    expect_rejected(
        "pair-corrupt",
        left_submission,
        right_submission,
        pair,
        "evidence_line_column_unavailable",
    );
}

#[test]
fn source_resolution_is_bound_to_side_owner_and_admitted_files() {
    let mut excluded_file = raw_file("f2", "bad.txt", MediaType::Text, b"beta");
    excluded_file.content_sha256 = sha256_hex(b"other");

    let run = prepare_submissions(vec![
        submission(
            "s1",
            vec![
                text_file("f1", b"alpha"),
                excluded_file,
                raw_file("only-left", "left.txt", MediaType::Text, b"lefty"),
            ],
        ),
        submission(
            "s2",
            vec![raw_file("f1", "right.txt", MediaType::Text, b"omega")],
        ),
    ]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];

    assert_eq!(left_submission.files().len(), 2);
    assert_eq!(right_submission.files().len(), 1);
    assert_eq!(run.exclusions().len(), 1);
    let exclusion = &run.exclusions()[0];
    assert_eq!(exclusion.reason, ExclusionReason::HashMismatch);
    assert_eq!(exclusion.file_id.as_deref(), Some("f2"));
    match &exclusion.owner {
        ExclusionOwner::Submission(owner_id) => assert_eq!(&**owner_id, "s1"),
        other => panic!("expected submission owner, got {other:?}"),
    }

    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_owner = owner(left_submission.submission_id());
    let right_owner = owner(right_submission.submission_id());
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    let left_chunks = chunks_for(left_submission, left_file, &left_view);
    let right_chunks = chunks_for(right_submission, right_file, &right_view);

    // Same file_id on both sides resolves to each side's own content.
    let left_span = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        0..left_file.decoded_byte_length(),
    ) {
        Ok(span) => span,
        Err(error) => panic!("left side span must verify: {error:?}"),
    };
    let right_span = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        0..right_file.decoded_byte_length(),
    ) {
        Ok(span) => span,
        Err(error) => panic!("right side span must verify: {error:?}"),
    };
    let valid_pair = evidence_pair(
        "pair-valid",
        left_span.clone(),
        right_span.clone(),
        Vec::new(),
    );
    let batch = validate_evidence_batch(
        "pair-valid",
        left_submission,
        right_submission,
        vec![valid_pair.clone()],
    );
    assert_eq!(batch.accepted, vec![valid_pair.clone()]);
    assert!(batch.rejected.is_empty());

    // Using the right side's content fields on the left side fails the hash
    // check instead of resolving by file_id alone.
    let mut swapped_content = valid_pair.clone();
    swapped_content.left.content_sha256 = right_span.content_sha256.clone();
    expect_rejected(
        "pair-valid",
        left_submission,
        right_submission,
        swapped_content,
        "evidence_file_hash_mismatch",
    );

    // A file that exists only in the left submission cannot resolve on the
    // right side.
    let only_left_file = &left_submission.files()[1];
    let only_left_view = view_for(only_left_file);
    let only_left_span = full_span(Side::Right, only_left_file, &only_left_view);
    let side_pair = evidence_pair("pair-side", left_span.clone(), only_left_span, Vec::new());
    expect_rejected(
        "pair-side",
        left_submission,
        right_submission,
        side_pair,
        "evidence_file_not_found",
    );

    // An excluded file is absent from the immutable snapshot and can never be
    // cited as evidence.
    let mut excluded_span = left_span.clone();
    excluded_span.file_id = "f2".to_owned();
    excluded_span.content_sha256 = sha256_hex(b"beta");
    excluded_span.start_byte = 0;
    excluded_span.end_byte = 4;
    excluded_span.excerpt_sha256 = sha256_hex(b"beta");
    excluded_span.excerpt_byte_length = 4;
    excluded_span.line_column = LineColumn::Available {
        start_line: 1,
        start_column: 1,
        end_line: 1,
        end_column: 5,
    };
    excluded_span.provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id: "f2".to_owned(),
        content_sha256: sha256_hex(b"beta"),
    });
    let excluded_pair = evidence_pair(
        "pair-excluded",
        excluded_span,
        right_span.clone(),
        Vec::new(),
    );
    expect_rejected(
        "pair-excluded",
        left_submission,
        right_submission,
        excluded_pair,
        "evidence_file_not_found",
    );

    // The remaining admitted file on a submission with an excluded file still
    // supplies valid evidence.
    let left_valid_pair = evidence_pair(
        "pair-left-valid",
        left_span.clone(),
        right_span.clone(),
        Vec::new(),
    );
    let batch = validate_evidence_batch(
        "pair-left-valid",
        left_submission,
        right_submission,
        vec![left_valid_pair.clone()],
    );
    assert_eq!(batch.accepted, vec![left_valid_pair]);
}

#[test]
fn batch_keeps_order_and_rejects_whole_pair_without_partial_evidence() {
    let run = prepared(&[("s1", "alpha"), ("s2", "alpha")]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);

    let valid_one = evidence_pair("pair-mixed", left.clone(), right.clone(), Vec::new());
    let mut invalid = valid_one.clone();
    invalid.right.excerpt_sha256 = sha256_hex(b"wrong");
    invalid.evidence_id = evidence_id("pair-mixed", &invalid.left, &invalid.right);
    let valid_two = evidence_pair(
        "pair-mixed",
        left,
        right,
        vec![EvidenceAnnotation::RepeatedAcrossCohort],
    );

    let batch = validate_evidence_batch(
        "pair-mixed",
        left_submission,
        right_submission,
        vec![valid_one.clone(), invalid.clone(), valid_two.clone()],
    );
    assert_eq!(batch.accepted, vec![valid_one.clone(), valid_two.clone()]);
    assert_eq!(batch.validations.len(), 3);
    assert!(batch.validations[0].valid);
    assert_eq!(batch.validations[0].evidence_id, valid_one.evidence_id);
    assert!(!batch.validations[1].valid);
    assert_eq!(batch.validations[1].evidence_id, invalid.evidence_id);
    assert_eq!(
        batch.validations[1].reason.as_deref(),
        Some("evidence_excerpt_hash_mismatch")
    );
    assert!(batch.validations[2].valid);
    assert_eq!(batch.validations[2].evidence_id, valid_two.evidence_id);
    assert_eq!(batch.rejected.len(), 1);
    assert_eq!(batch.rejected[0].evidence_id, invalid.evidence_id);
    assert_eq!(batch.rejected[0].reason, "evidence_excerpt_hash_mismatch");

    let empty =
        validate_evidence_batch("pair-mixed", left_submission, right_submission, Vec::new());
    assert!(empty.accepted.is_empty());
    assert!(empty.validations.is_empty());
    assert!(empty.rejected.is_empty());

    // An invalid side rejects the whole pair; no one-sided evidence survives.
    let mut one_sided = valid_one.clone();
    one_sided.left.excerpt_sha256 = sha256_hex(b"wrong");
    let batch = validate_evidence_batch(
        "pair-mixed",
        left_submission,
        right_submission,
        vec![one_sided],
    );
    assert!(batch.accepted.is_empty());
    assert_eq!(batch.rejected.len(), 1);
}

#[test]
fn whitespace_only_identical_files_use_raw_file_provenance_without_chunks() {
    let text = " \t\n ";
    let run = prepared(&[("w1", text), ("w2", text)]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);

    assert_eq!(left_view.text(), "");
    assert_eq!(right_view.text(), "");
    assert!(chunks_for(left_submission, left_file, &left_view).is_empty());
    assert!(chunks_for(right_submission, right_file, &right_view).is_empty());

    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);
    assert_eq!(left.start_byte, 0);
    assert_eq!(left.end_byte, text.len() as u64);
    assert!(matches!(&left.provenance, SpanProvenance::RawFile(_)));
    assert!(matches!(&left.line_column, LineColumn::Available { .. }));

    let pair = evidence_pair("pair-ws", left, right, Vec::new());
    let batch = validate_evidence_batch(
        "pair-ws",
        left_submission,
        right_submission,
        vec![pair.clone()],
    );
    assert_eq!(batch.accepted, vec![pair]);
    assert!(batch.rejected.is_empty());
}

#[test]
fn exact_file_evidence_rejects_unequal_hashes_and_mixed_provenance() {
    let run = prepared(&[("s1", "alpha"), ("s2", "omega")]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);

    let left = full_span(Side::Left, left_file, &left_view);
    let right = full_span(Side::Right, right_file, &right_view);
    let unequal_pair = evidence_pair("pair-unequal", left.clone(), right.clone(), Vec::new());
    expect_rejected(
        "pair-unequal",
        left_submission,
        right_submission,
        unequal_pair,
        "evidence_full_file_hash_mismatch",
    );

    // Whitespace-only files with equal normalized empty views are not
    // byte-identical, so raw-file provenance still cannot pair them.
    let whitespace_run = prepared(&[("w1", " \t\n "), ("w2", "\n")]);
    let whitespace_submissions = whitespace_run.submissions();
    let whitespace_left = &whitespace_submissions[0].files()[0];
    let whitespace_right = &whitespace_submissions[1].files()[0];
    let whitespace_left_view = view_for(whitespace_left);
    let whitespace_right_view = view_for(whitespace_right);
    assert_eq!(whitespace_left_view.text(), "");
    assert_eq!(whitespace_right_view.text(), "");
    let whitespace_pair = evidence_pair(
        "pair-unequal-whitespace",
        full_span(Side::Left, whitespace_left, &whitespace_left_view),
        full_span(Side::Right, whitespace_right, &whitespace_right_view),
        Vec::new(),
    );
    expect_rejected(
        "pair-unequal-whitespace",
        &whitespace_submissions[0],
        &whitespace_submissions[1],
        whitespace_pair,
        "evidence_full_file_hash_mismatch",
    );

    // Mixed chunk and raw-file provenance is rejected even when both spans
    // are individually valid for byte-identical files.
    let mixed_run = prepared(&[("m1", "alpha"), ("m2", "alpha")]);
    let mixed_submissions = mixed_run.submissions();
    let mixed_left_submission = &mixed_submissions[0];
    let mixed_right_submission = &mixed_submissions[1];
    let mixed_left_file = &mixed_left_submission.files()[0];
    let mixed_right_file = &mixed_right_submission.files()[0];
    let mixed_left_owner = owner(mixed_left_submission.submission_id());
    let mixed_left_view = view_for(mixed_left_file);
    let mixed_right_view = view_for(mixed_right_file);
    let mixed_chunks = chunks_for(mixed_left_submission, mixed_left_file, &mixed_left_view);
    let chunk_span = match run_span(
        &mixed_left_owner,
        Side::Left,
        mixed_left_file,
        &mixed_left_view,
        &mixed_chunks,
        0..mixed_left_file.decoded_byte_length(),
    ) {
        Ok(span) => span,
        Err(error) => panic!("chunk span must verify: {error:?}"),
    };
    let raw_span = full_span(Side::Right, mixed_right_file, &mixed_right_view);
    let mixed_pair = evidence_pair("pair-mixed-kind", chunk_span, raw_span, Vec::new());
    expect_rejected(
        "pair-mixed-kind",
        mixed_left_submission,
        mixed_right_submission,
        mixed_pair,
        "evidence_provenance_mismatch",
    );
}

#[test]
fn combining_mark_reordering_selects_chunk_by_normalized_start() {
    let raw = format!("q{}{}", "\u{0301}".repeat(256), "\u{0316}");
    let run = prepared(&[("r1", raw.as_str()), ("r2", raw.as_str())]);
    let submissions = run.submissions();
    let left_submission = &submissions[0];
    let right_submission = &submissions[1];
    let left_owner = owner(left_submission.submission_id());
    let right_owner = owner(right_submission.submission_id());
    let left_file = &left_submission.files()[0];
    let right_file = &right_submission.files()[0];
    let left_view = view_for(left_file);
    let right_view = view_for(right_file);
    assert_eq!(left_view.text().chars().count(), 258);
    assert_eq!(
        left_view.text().chars().take(3).collect::<Vec<_>>(),
        vec!['q', '\u{0316}', '\u{0301}']
    );
    let left_chunks = chunks_for(left_submission, left_file, &left_view);
    let right_chunks = chunks_for(right_submission, right_file, &right_view);
    assert_eq!(left_chunks.len(), 2);
    assert_eq!(right_chunks.len(), 2);
    assert_eq!(left_chunks[0].view_range, 0..511);
    assert_eq!(left_chunks[1].view_range, 383..515);
    assert_eq!(left_chunks[0].raw_range, 0..515);
    assert_eq!(left_chunks[1].raw_range, 381..513);

    // Normalized scalar 256 starts at normalized byte 511 and raw byte 509.
    // Its raw start lies inside chunk 0's raw envelope, but chunk 1 is the
    // earliest window containing the first normalized scalar.
    let left = match run_span(
        &left_owner,
        Side::Left,
        left_file,
        &left_view,
        &left_chunks,
        511..515,
    ) {
        Ok(span) => span,
        Err(error) => panic!("reordered run must verify: {error:?}"),
    };
    let right = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        511..515,
    ) {
        Ok(span) => span,
        Err(error) => panic!("reordered run must verify: {error:?}"),
    };
    assert_eq!((left.start_byte, left.end_byte), (509, 513));
    match &left.provenance {
        SpanProvenance::Chunk(provenance) => {
            assert_eq!(provenance.chunk_id, left_chunks[1].id);
            assert_eq!(provenance.view_range, 511..515);
        }
        other => panic!("expected chunk provenance, got {other:?}"),
    }

    let pair = evidence_pair("pair-reorder", left.clone(), right, Vec::new());
    let batch = validate_evidence_batch(
        "pair-reorder",
        left_submission,
        right_submission,
        vec![pair.clone()],
    );
    assert_eq!(batch.accepted, vec![pair]);
    assert!(batch.rejected.is_empty());

    let mut wrong_chunk = left;
    wrong_chunk.provenance = SpanProvenance::Chunk(ChunkProvenance {
        chunk_id: left_chunks[0].id.clone(),
        view_range: 511..515,
    });
    let wrong_right = match run_span(
        &right_owner,
        Side::Right,
        right_file,
        &right_view,
        &right_chunks,
        511..515,
    ) {
        Ok(span) => span,
        Err(error) => panic!("reordered run must verify: {error:?}"),
    };
    let wrong_pair = evidence_pair("pair-reorder-wrong", wrong_chunk, wrong_right, Vec::new());
    expect_rejected(
        "pair-reorder-wrong",
        left_submission,
        right_submission,
        wrong_pair,
        "evidence_chunk_containment",
    );
}
