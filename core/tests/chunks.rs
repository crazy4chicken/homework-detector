mod common;

use std::sync::Arc;

use common::{
    input_with, manifest_for, memberships, prepared, raw_file, seal, sha256_hex, submission,
};
use homework_core::chunks::{
    CHUNKING_VERSION, FILTERING_VERSION, OVERLAP_SCALARS, STEP_SCALARS, VIEW_ID, VIEW_VERSION,
    WINDOW_SCALARS, chunk_file, chunks,
};
use homework_core::{
    ExclusionOwner, MediaType, PreparedRun, RawFile, SnapshotFile, views::NormalizedView,
};

fn owner(id: &str) -> ExclusionOwner {
    ExclusionOwner::Submission(Arc::from(id))
}

fn prepare_one(file: RawFile) -> PreparedRun {
    let run = seal(input_with(
        vec![submission("s1", vec![file])],
        memberships(&[("s1", common::RUN_COHORT)]),
        manifest_for(&[common::RUN_COHORT]),
    ));
    match run.prepare() {
        Ok(prepared) => prepared,
        Err(error) => panic!("expected prepared test run to succeed: {error:?}"),
    }
}

fn first_file(run: &PreparedRun) -> &SnapshotFile {
    &run.submissions()[0].files()[0]
}

fn pattern_body(length: usize) -> String {
    (0..length)
        .map(|index| char::from(b'a' + (index % 26) as u8))
        .collect()
}

#[test]
fn empty_and_whitespace_only_content_yields_no_chunks_or_exclusions() {
    for body in ["", " \n\t\r "] {
        let run = prepared(&[("s1", body)]);
        let file = first_file(&run);
        let view = NormalizedView::new(file.text());
        assert!(
            view.text().is_empty(),
            "test fixture must normalize to empty content"
        );

        let result = chunk_file(&owner("s1"), file, &view);
        assert!(result.chunks.is_empty());
        assert!(result.excluded_spans.is_empty());
        assert_eq!(result.chunking_version, CHUNKING_VERSION);
        assert_eq!(result.filtering_version, FILTERING_VERSION);
        assert!(chunks(&owner("s1"), file, &view).is_empty());
    }
}

#[test]
fn fixed_window_boundaries_match_frozen_scalar_protocol() {
    let cases: &[(usize, &[(usize, usize)])] = &[
        (0, &[]),
        (1, &[(0, 1)]),
        (256, &[(0, 256)]),
        (257, &[(0, 256), (192, 257)]),
        (448, &[(0, 256), (192, 448)]),
        (449, &[(0, 256), (192, 448), (384, 449)]),
    ];

    for &(length, expected) in cases {
        let body = pattern_body(length);
        let run = prepared(&[("s1", &body)]);
        let file = first_file(&run);
        let view = NormalizedView::new(file.text());
        assert_eq!(view.text(), body);
        let produced = chunks(&owner("s1"), file, &view);
        assert_eq!(produced.len(), expected.len(), "length {length}");

        for (ordinal, (chunk, &(start, end))) in produced.iter().zip(expected).enumerate() {
            assert_eq!(chunk.ordinal, ordinal as u64);
            assert_eq!(chunk.view_scalar_range(), start..end);
            assert_eq!(chunk.scalar_count, end - start);
            assert_eq!(chunk.view_range, start..end, "ASCII byte == scalar");
            assert_eq!(chunk.raw_range, start..end);
            assert_eq!(chunk.file_id, file.file_id());
            assert_eq!(chunk.content_sha256, file.content_sha256());
            assert_eq!(chunk.content_sha256, sha256_hex(body.as_bytes()));
            assert_eq!(chunk.media_type, MediaType::Text);
            assert_eq!(chunk.view_id, VIEW_ID);
            assert_eq!(chunk.view_version, VIEW_VERSION);
            assert_eq!(chunk.owner, owner("s1"));
            assert_eq!(chunk.owner_kind(), "submission");
            assert_eq!(chunk.owner_id(), "s1");
            assert_eq!(chunk.id.len(), 64);
            assert!(
                chunk
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
            assert_eq!(
                &view.text().as_bytes()[chunk.view_range.clone()],
                &body.as_bytes()[start..end]
            );
            assert_eq!(
                &file.text().as_bytes()[chunk.raw_range.clone()],
                &body.as_bytes()[start..end]
            );
        }
    }
    assert_eq!(STEP_SCALARS, 192);
    assert_eq!(OVERLAP_SCALARS, 64);
    assert_eq!(WINDOW_SCALARS, 256);
}

#[test]
fn overlap_recovers_a_passage_crossing_a_window_boundary() {
    let body = pattern_body(449);
    let run = prepared(&[("s1", &body)]);
    let file = first_file(&run);
    let view = NormalizedView::new(file.text());
    let produced = chunks(&owner("s1"), file, &view);
    assert_eq!(produced.len(), 3);

    for pair in produced.windows(2) {
        let earlier = &pair[0];
        let later = &pair[1];
        assert_eq!(
            earlier.view_scalar_range().end - later.view_scalar_range().start,
            OVERLAP_SCALARS
        );
        assert_eq!(
            earlier.view_range.end - later.view_range.start,
            OVERLAP_SCALARS
        );
    }

    let crossing = 250..270;
    let first = &produced[0];
    let second = &produced[1];
    assert!(
        !(first.view_range.start <= crossing.start && first.view_range.end >= crossing.end),
        "passage must cross the first boundary"
    );
    assert!(
        second.view_range.start <= crossing.start && second.view_range.end >= crossing.end,
        "overlapping window must contain the whole crossing passage"
    );
    assert_eq!(&view.text()[crossing.clone()], &body[crossing.clone()]);
}

#[test]
fn windows_count_unicode_scalars_not_bytes() {
    let body = "é".repeat(257);
    let run = prepared(&[("s1", &body)]);
    let file = first_file(&run);
    let view = NormalizedView::new(file.text());
    assert_eq!(view.text(), body);
    let produced = chunks(&owner("s1"), file, &view);
    assert_eq!(produced.len(), 2);

    assert_eq!(produced[0].view_scalar_range(), 0..256);
    assert_eq!(produced[0].scalar_count, 256);
    assert_eq!(produced[0].view_range, 0..512);
    assert_eq!(produced[0].raw_range, 0..512);

    assert_eq!(produced[1].view_scalar_range(), 192..257);
    assert_eq!(produced[1].scalar_count, 65);
    assert_eq!(produced[1].view_range, 384..514);
    assert_eq!(produced[1].raw_range, 384..514);
    assert_eq!(
        view.text()[produced[1].view_range.clone()].chars().count(),
        65
    );
}

#[test]
fn raw_ranges_use_original_bytes_after_whitespace_and_case_normalization() {
    let body = "  HELLO   WORLD  ";
    let run = prepared(&[("s1", &body)]);
    let file = first_file(&run);
    let view = NormalizedView::new(file.text());
    assert_eq!(view.text(), "hello world");
    let produced = chunks(&owner("s1"), file, &view);
    assert_eq!(produced.len(), 1);
    let chunk = &produced[0];
    assert_eq!(chunk.view_range, 0..11);
    assert_eq!(chunk.view_scalar_range(), 0..11);
    assert_eq!(chunk.scalar_count, 11);
    assert_eq!(chunk.raw_range, 2..15);
    assert_eq!(
        &file.text().as_bytes()[chunk.raw_range.clone()],
        b"HELLO   WORLD"
    );
}

#[test]
fn reordered_combining_marks_use_raw_envelope_offsets() {
    let small_body = "q\u{0315}\u{0300}";
    let small_run = prepared(&[("s1", small_body)]);
    let small_file = first_file(&small_run);
    let small_view = NormalizedView::new(small_file.text());
    assert_eq!(small_view.text(), "q\u{0300}\u{0315}");
    let small = chunks(&owner("s1"), small_file, &small_view);
    assert_eq!(small.len(), 1);
    assert_eq!(small[0].view_range, 0..5);
    assert_eq!(small[0].raw_range, 0..5);

    let body = format!("{}q\u{0315}\u{0300}", "a".repeat(254));
    let normalized = format!("{}q\u{0300}\u{0315}", "a".repeat(254));
    let run = prepared(&[("s1", &body)]);
    let file = first_file(&run);
    let view = NormalizedView::new(file.text());
    assert_eq!(view.text(), normalized);
    let produced = chunks(&owner("s1"), file, &view);
    assert_eq!(produced.len(), 2);

    assert_eq!(produced[0].view_scalar_range(), 0..256);
    assert_eq!(produced[0].view_range, 0..257);
    assert_eq!(
        produced[0].raw_range,
        0..file.text().len(),
        "first window's envelope must include the raw scalar reordered into it"
    );
    assert_eq!(produced[1].view_scalar_range(), 192..257);
    assert_eq!(produced[1].view_range, 192..259);
    assert_eq!(produced[1].raw_range, 192..file.text().len());
    assert_eq!(
        &file.text().as_bytes()[produced[1].raw_range.clone()],
        &body.as_bytes()[192..]
    );
}

#[test]
fn chunk_ids_follow_owner_file_view_chunking_and_ordinal_domain() {
    let run = prepared(&[("s1", "abc")]);
    let file = first_file(&run);
    let view = NormalizedView::new(file.text());
    let submission_owner = owner("s1");
    let produced = chunk_file(&submission_owner, file, &view);
    assert_eq!(produced.excluded_spans.len(), 0);
    assert_eq!(produced.chunking_version, "unicode-scalar-fixed-256-64-v1");
    assert_eq!(produced.filtering_version, "no-filter-v1");
    let chunk = &produced.chunks[0];

    let mut bytes = Vec::new();
    for field in [
        "homework-detector/chunk-id/v1",
        "submission",
        "s1",
        file.file_id(),
        file.content_sha256(),
        "nfkc-casefold-whitespace",
        "v1",
        "unicode-scalar-fixed-256-64-v1",
    ] {
        bytes.extend_from_slice(&(field.len() as u64).to_be_bytes());
        bytes.extend_from_slice(field.as_bytes());
    }
    bytes.extend_from_slice(&0u64.to_be_bytes());
    assert_eq!(chunk.id, sha256_hex(&bytes));
    assert_eq!(chunks(&submission_owner, file, &view), produced.chunks);

    let shared_owner = ExclusionOwner::SharedSource(Arc::from("s1"));
    let shared = chunks(&shared_owner, file, &view);
    assert_ne!(shared[0].id, chunk.id);
    assert_eq!(shared[0].owner_kind(), "shared_source");
    assert_eq!(shared[0].owner_id(), "s1");
    assert_eq!(shared[0].owner, shared_owner);

    let other_submission = chunks(&owner("s2"), file, &view);
    assert_ne!(other_submission[0].id, chunk.id);

    let same_content_other_file = prepare_one(raw_file("f2", "copy.txt", MediaType::Text, b"abc"));
    let other_file = first_file(&same_content_other_file);
    let other_view = NormalizedView::new(other_file.text());
    let other_file_chunks = chunks(&owner("s1"), other_file, &other_view);
    assert_ne!(other_file_chunks[0].id, chunk.id);

    let code_run = prepare_one(raw_file("code", "main.rs", MediaType::Code, b"abc"));
    let code_file = first_file(&code_run);
    let code_view = NormalizedView::new(code_file.text());
    let code = chunks(&owner("s1"), code_file, &code_view);
    assert_eq!(code[0].media_type, MediaType::Code);
    assert_ne!(code[0].id, chunk.id);

    let multi_body = pattern_body(257);
    let multi_run = prepared(&[("s1", &multi_body)]);
    let multi_file = first_file(&multi_run);
    let multi_view = NormalizedView::new(multi_file.text());
    let multi = chunks(&owner("s1"), multi_file, &multi_view);
    assert_eq!(multi.len(), 2);
    assert_ne!(multi[0].id, multi[1].id);
}
