//! Integration tests for the validated evaluation-bundle projection.
//!
//! These tests use only the committed public synthetic development fixture
//! (`datasets/fixtures/m1-synthetic-v2`), a real sealed `EvaluationBundle`, a
//! real prepared Core run, and the real lexical-only pipeline. No model, scorer,
//! or evaluator is mocked and no score is fabricated; these are structural
//! development fixtures, not real acceptance data.

mod common;

use std::collections::BTreeSet;

use common::evaluation::{
    CODE_PAIR_EXAMPLE, EXACT_DUPLICATE_EXAMPLE, EvaluationFixture, ExpectedEvidenceMetrics,
    FixtureRunOptions, HARD_NEGATIVE_EXAMPLE, MULTIBYTE_EXAMPLE, REVERSED_PAIR_EXAMPLE,
    RealEvaluationView, RealMetricView, SyntheticFixture, all_eligible_pair_ids,
    build_bundle_with_splits, build_prepared, build_resolver, build_resolver_with,
    evaluate_fixture_real, evaluation_fixture, expected_evidence_metrics, mismatched_file,
    reference_for, run_lexical, run_lexical_with_reference, run_real_evaluation,
    try_run_lexical_with_reference,
};
use common::sha256_hex;
use homework_core::coverage::PairStatus;
use homework_core::evaluation::{
    EvaluationInput, EvaluationOrientation, EvaluationSpan, verify_evaluation_split_isolation,
};
use homework_core::evidence::Side as CanonicalSide;
use homework_core::pipeline::PipelineOutput;
use homework_core::{
    CandidateRecall, ComparisonMode, CoverageReason, DetectionError, ExclusionOwner,
    ExclusionReason, ExhaustiveRecallReference, PreparedRun, RunManifest,
};
use homework_datasets::{
    ContentManifestEntry, EvaluationBundle, InMemoryAuthorizedContentResolver,
    Label as DatasetLabel, Side as ExchangeSide, Split, SupportingSpan,
};

fn project<'a>(fixture: &'a EvaluationFixture) -> EvaluationInput<'a> {
    let mut resolver = fixture.resolver.clone();
    EvaluationInput::new(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        Split::Train,
        &mut resolver,
        fixture.recall_reference.as_ref(),
    )
    .expect("valid synthetic evaluation fixture must project")
}

fn expect_error(
    prepared: &PreparedRun,
    output: &PipelineOutput,
    bundle: &EvaluationBundle,
    resolver: &mut InMemoryAuthorizedContentResolver,
    split: Split,
    reference: Option<&ExhaustiveRecallReference>,
    expected_code: &str,
) -> DetectionError {
    let error = match EvaluationInput::new(prepared, output, bundle, split, resolver, reference) {
        Ok(_) => panic!("expected evaluation projection rejection with `{expected_code}`"),
        Err(error) => error,
    };
    assert_eq!(error.code, expected_code, "unexpected rejection: {error:?}");
    assert!(!error.message.is_empty());
    for forbidden in [
        "Synthetic long-form essay",
        "salt marsh",
        "café",
        "🧭",
        "courier left a note",
    ] {
        assert!(
            !error.message.contains(forbidden),
            "redacted error leaked raw content `{forbidden}`: {}",
            error.message
        );
    }
    error
}

fn span_on<'a>(
    spans: &'a [EvaluationSpan<'a>],
    example_id: &str,
    side: ExchangeSide,
) -> &'a EvaluationSpan<'a> {
    spans
        .iter()
        .find(|span| span.example_id == example_id && span.side == side)
        .unwrap_or_else(|| panic!("missing {side:?} span for `{example_id}`"))
}

fn manifest_entry_mut<'a>(
    bundle: &'a mut EvaluationBundle,
    example_id: &str,
    side: ExchangeSide,
    file_id: &str,
) -> &'a mut ContentManifestEntry {
    bundle
        .content_manifest
        .entries
        .iter_mut()
        .find(|entry| {
            entry.example_id == example_id && entry.side == side && entry.file_id == file_id
        })
        .unwrap_or_else(|| panic!("missing manifest entry `{file_id}` for `{example_id}` {side:?}"))
}

fn gold_span_mut<'a>(
    bundle: &'a mut EvaluationBundle,
    adjudication_id: &str,
    side: ExchangeSide,
    file_id: &str,
) -> &'a mut SupportingSpan {
    bundle
        .adjudications
        .get_mut(adjudication_id)
        .expect("fixture adjudication exists")
        .supporting_spans
        .iter_mut()
        .find(|span| span.side == side && span.file_id == file_id)
        .unwrap_or_else(|| {
            panic!("missing gold span `{file_id}` in `{adjudication_id}` on {side:?}")
        })
}

fn post_budget_evaluated(status: PairStatus) -> bool {
    matches!(status, PairStatus::Evaluated | PairStatus::Partial)
}

fn assert_optional_f64_close(actual: Option<f64>, expected: Option<f64>, context: &str) {
    match (actual, expected) {
        (None, None) => {}
        (Some(actual), Some(expected)) => assert!(
            (actual - expected).abs() < 1e-12,
            "{context}: actual {actual} expected {expected}"
        ),
        (actual, expected) => {
            panic!("{context}: optional values differ: actual {actual:?} expected {expected:?}")
        }
    }
}

fn assert_evidence_matches(actual: &ExpectedEvidenceMetrics, expected: &ExpectedEvidenceMetrics) {
    assert_eq!(
        actual.total_spans, expected.total_spans,
        "evidence total_spans"
    );
    assert_eq!(
        actual.offset_validity, expected.offset_validity,
        "evidence offset_validity"
    );
    assert_eq!(
        actual.hash_validity, expected.hash_validity,
        "evidence hash_validity"
    );
    assert_optional_f64_close(
        actual.span_precision,
        expected.span_precision,
        "evidence span_precision",
    );
    assert_optional_f64_close(
        actual.span_recall,
        expected.span_recall,
        "evidence span_recall",
    );
    assert_optional_f64_close(actual.mean_iou, expected.mean_iou, "evidence mean_iou");
    assert_eq!(
        actual.matched_spans, expected.matched_spans,
        "evidence matched_spans"
    );
    assert_eq!(
        actual.predicted_spans, expected.predicted_spans,
        "evidence predicted_spans"
    );
    assert_eq!(
        actual.gold_spans, expected.gold_spans,
        "evidence gold_spans"
    );
    assert_optional_f64_close(
        actual.top_evidence_contains_copied_passage_rate,
        expected.top_evidence_contains_copied_passage_rate,
        "evidence top_evidence_contains_copied_passage_rate",
    );
    assert_eq!(
        actual.top_evidence_examples, expected.top_evidence_examples,
        "evidence top_evidence_examples"
    );
}

fn assert_redacted_message(message: &str) {
    for forbidden in [
        "Synthetic long-form essay",
        "salt marsh",
        "café",
        "🧭",
        "courier left a note",
    ] {
        assert!(
            !message.contains(forbidden),
            "redacted diagnostic leaked raw content `{forbidden}`: {message}"
        );
    }
}

fn expect_real_error(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    bundle: &EvaluationBundle,
    resolver: &mut InMemoryAuthorizedContentResolver,
    split: Split,
    reference: Option<&ExhaustiveRecallReference>,
    expected_code: &str,
) -> DetectionError {
    let error = match run_real_evaluation(prepared, manifest, bundle, split, resolver, reference) {
        Ok(view) => panic!(
            "expected real evaluator rejection `{expected_code}` but got {:?}",
            view.evidence_status
        ),
        Err(error) => error,
    };
    assert_eq!(error.code, expected_code, "unexpected rejection: {error:?}");
    assert!(!error.message.is_empty());
    assert_redacted_message(&error.message);
    error
}

fn assert_coverage_recall(
    actual: &common::evaluation::RealRecallView,
    expected_value: Option<f64>,
    expected_n: usize,
    expected_status: &str,
) {
    assert_optional_f64_close(actual.value, expected_value, "coverage recall value");
    assert_eq!(actual.n, expected_n, "coverage recall n");
    assert_eq!(actual.status, expected_status, "coverage recall status");
}

fn assert_ok_evidence(view: &RealEvaluationView, expected: &ExpectedEvidenceMetrics) {
    assert_eq!(view.evidence_status, "ok");
    assert_eq!(view.evidence.offset_validity, 1.0);
    assert_eq!(view.evidence.hash_validity, Some(1.0));
    assert_evidence_matches(&view.evidence, expected);
}

#[test]
fn reversed_exchange_pair_projects_distinct_file_identities_in_exchange_orientation() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, EXACT_DUPLICATE_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let input = project(&fixture);

    // Bound provenance/versions/split proof come from the real prepared run,
    // real pipeline output, and sealed bundle.
    assert_eq!(input.bundle_id, fixture.bundle.bundle_id.as_str());
    assert_eq!(input.bundle_version, fixture.bundle.bundle_version.as_str());
    let expected_bundle_sha256 = fixture.bundle.compute_bundle_sha256();
    assert_eq!(
        input.bundle_sha256.as_str(),
        expected_bundle_sha256.as_str()
    );
    assert_eq!(input.split, Split::Train);
    assert_eq!(input.dataset_scope, &fixture.bundle.scope);
    assert_eq!(input.run_scope, fixture.prepared.scope());
    let snapshot = fixture
        .prepared
        .verify_input_snapshot_sha256()
        .expect("prepared snapshot verifies");
    assert_eq!(input.input_snapshot_sha256, snapshot.as_str());
    assert_eq!(input.manifest, &fixture.manifest);
    assert_eq!(
        input.analysis_context,
        &fixture.output.provenance.analysis_context
    );
    let replay = fixture
        .output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("pipeline output carries verified replay provenance");
    assert_eq!(input.replay_provenance, replay);
    assert_eq!(
        input.loaded_artifacts,
        fixture.output.loaded_artifacts.as_slice()
    );
    assert_eq!(
        input.pipeline_version,
        fixture.manifest.versions.pipeline_version.as_str()
    );
    assert_eq!(
        input.handoff_version,
        fixture.manifest.versions.handoff_version.as_str()
    );
    assert_eq!(input.split_proof, &fixture.bundle.split_proof);

    // No raw fixture bytes are retained or rendered by the projection.
    let rendered = format!("{input:?}");
    for forbidden in ["Synthetic long-form essay", "salt marsh", "café", "🧭"] {
        assert!(
            !rendered.contains(forbidden),
            "projection Debug leaked raw content `{forbidden}`"
        );
    }

    assert_eq!(input.examples.len(), 2);
    assert!(input.calibration_partition.is_empty());
    let metadata = *input
        .metadata
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("metadata projected");
    assert_eq!(
        metadata.component_id,
        fixture.fixture.example(REVERSED_PAIR_EXAMPLE).component_id
    );
    assert_eq!(
        *input
            .strata
            .get(REVERSED_PAIR_EXAMPLE)
            .expect("strata projected"),
        &fixture.fixture.example(REVERSED_PAIR_EXAMPLE).stratum
    );

    let file_001 = &fixture.fixture.submissions["syn2-sub-001"].files[0];
    let file_002 = &fixture.fixture.submissions["syn2-sub-002"].files[0];
    let file_003 = &fixture.fixture.submissions["syn2-sub-003"].files[0];
    let file_004 = &fixture.fixture.submissions["syn2-sub-004"].files[0];

    // Reversed exchange row: canonical left is syn2-sub-001, exchange left is
    // syn2-sub-002. The projection must keep exchange sides and distinct file
    // identities while exposing the scoped canonical pair join.
    let reversed = input
        .examples
        .iter()
        .find(|example| example.example_id == REVERSED_PAIR_EXAMPLE)
        .expect("reversed example projected");
    assert_eq!(reversed.left_id, "syn2-sub-002");
    assert_eq!(reversed.right_id, "syn2-sub-001");
    assert_eq!(reversed.label, DatasetLabel::CopyingPositive);
    assert_eq!(reversed.split, Split::Train);
    assert_eq!(reversed.source_group_id, "syn2-group-001");

    let reversed_join = input
        .joins
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("reversed join projected");
    assert_eq!(reversed_join.example_id, REVERSED_PAIR_EXAMPLE);
    assert_eq!(reversed_join.assignment_id, "assignment-1");
    assert_eq!(reversed_join.exchange_left_id, "syn2-sub-002");
    assert_eq!(reversed_join.exchange_right_id, "syn2-sub-001");
    assert_eq!(reversed_join.canonical_left_submission_id, "syn2-sub-001");
    assert_eq!(reversed_join.canonical_right_submission_id, "syn2-sub-002");
    assert_eq!(reversed_join.orientation, EvaluationOrientation::Swapped);
    assert!(reversed_join.reversed());
    assert_eq!(reversed_join.as_str(), "swapped");
    assert_eq!(
        reversed_join.canonical_side_for_exchange_side(ExchangeSide::Left),
        CanonicalSide::Right
    );
    assert_eq!(
        reversed_join.canonical_side_for_exchange_side(ExchangeSide::Right),
        CanonicalSide::Left
    );
    assert_eq!(
        reversed_join.exchange_side_for_canonical_side(CanonicalSide::Left),
        ExchangeSide::Right
    );
    assert_eq!(
        reversed_join.exchange_side_for_canonical_side(CanonicalSide::Right),
        ExchangeSide::Left
    );
    let reversed_pair = fixture
        .output
        .handoff
        .pairs
        .iter()
        .find(|pair| pair.pair_id == reversed_join.canonical_pair_id)
        .expect("joined pair exists in pipeline output");
    assert_eq!(reversed_pair.left_submission_id, "syn2-sub-001");
    assert_eq!(reversed_pair.right_submission_id, "syn2-sub-002");

    // Resolved per-side file identities are exchange-oriented and sorted.
    let resolved = input
        .resolved_files
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("resolved files projected");
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].exchange_side, ExchangeSide::Left);
    assert_eq!(resolved[0].canonical_side, CanonicalSide::Right);
    assert_eq!(resolved[0].submission_id, "syn2-sub-002");
    assert_eq!(resolved[0].file_id, file_002.file_id);
    assert_eq!(resolved[0].content_sha256, file_002.content_sha256);
    assert_eq!(resolved[0].byte_length, file_002.byte_length);
    assert_eq!(resolved[1].exchange_side, ExchangeSide::Right);
    assert_eq!(resolved[1].canonical_side, CanonicalSide::Left);
    assert_eq!(resolved[1].submission_id, "syn2-sub-001");
    assert_eq!(resolved[1].file_id, file_001.file_id);
    assert_eq!(resolved[1].content_sha256, file_001.content_sha256);
    assert_eq!(resolved[1].byte_length, file_001.byte_length);

    // Gold spans are remapped from the reversed adjudication to exchange sides:
    // exchange Left owns syn2-sub-002/syn2-file-002; exchange Right owns
    // syn2-sub-001/syn2-file-001.
    let original = fixture.fixture.example(REVERSED_PAIR_EXAMPLE);
    let expected_exchange_left_gold = original
        .adjudication
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Right)
        .expect("original right gold span");
    let expected_exchange_right_gold = original
        .adjudication
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Left)
        .expect("original left gold span");
    let gold = input
        .gold_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("gold spans projected");
    assert_eq!(gold.len(), 2);
    let gold_left = span_on(gold, REVERSED_PAIR_EXAMPLE, ExchangeSide::Left);
    assert_eq!(gold_left.submission_id, "syn2-sub-002");
    assert_eq!(gold_left.file_id, file_002.file_id);
    assert_eq!(gold_left.content_sha256, file_002.content_sha256);
    assert_eq!(gold_left.canonical_side, CanonicalSide::Right);
    assert_eq!(gold_left.file_byte_length, file_002.byte_length);
    assert_eq!(gold_left.start_byte, expected_exchange_left_gold.start_byte);
    assert_eq!(gold_left.end_byte, expected_exchange_left_gold.end_byte);
    let gold_right = span_on(gold, REVERSED_PAIR_EXAMPLE, ExchangeSide::Right);
    assert_eq!(gold_right.submission_id, "syn2-sub-001");
    assert_eq!(gold_right.file_id, file_001.file_id);
    assert_eq!(gold_right.content_sha256, file_001.content_sha256);
    assert_eq!(gold_right.canonical_side, CanonicalSide::Left);
    assert_eq!(gold_right.file_byte_length, file_001.byte_length);
    assert_eq!(
        gold_right.start_byte,
        expected_exchange_right_gold.start_byte
    );
    assert_eq!(gold_right.end_byte, expected_exchange_right_gold.end_byte);

    // Predicted evidence is remapped once from canonical to exchange sides.
    let predicted = input
        .predicted_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("predicted spans projected");
    assert!(!predicted.is_empty());
    assert!(predicted.iter().any(|span| span.side == ExchangeSide::Left));
    assert!(
        predicted
            .iter()
            .any(|span| span.side == ExchangeSide::Right)
    );
    assert_eq!(predicted.len(), 2 * reversed_pair.evidence.len());
    for span in predicted {
        assert!(span.start_byte < span.end_byte);
        assert!(span.end_byte <= span.file_byte_length);
        assert_eq!(span.example_id, REVERSED_PAIR_EXAMPLE);
        match span.side {
            ExchangeSide::Left => {
                assert_eq!(span.submission_id, "syn2-sub-002");
                assert_eq!(span.file_id, file_002.file_id);
                assert_eq!(span.content_sha256, file_002.content_sha256);
                assert_eq!(span.canonical_side, CanonicalSide::Right);
                assert_eq!(span.file_byte_length, file_002.byte_length);
            }
            ExchangeSide::Right => {
                assert_eq!(span.submission_id, "syn2-sub-001");
                assert_eq!(span.file_id, file_001.file_id);
                assert_eq!(span.content_sha256, file_001.content_sha256);
                assert_eq!(span.canonical_side, CanonicalSide::Left);
                assert_eq!(span.file_byte_length, file_001.byte_length);
            }
        }
    }

    // Forward exchange row: even though syn2-ex-002 has byte-identical files,
    // file ids and submissions must stay distinct and unswapped per side.
    let forward = input
        .examples
        .iter()
        .find(|example| example.example_id == EXACT_DUPLICATE_EXAMPLE)
        .expect("forward example projected");
    assert_eq!(forward.left_id, "syn2-sub-003");
    assert_eq!(forward.right_id, "syn2-sub-004");
    let forward_join = input
        .joins
        .get(EXACT_DUPLICATE_EXAMPLE)
        .expect("forward join projected");
    assert_eq!(forward_join.orientation, EvaluationOrientation::Forward);
    assert!(!forward_join.reversed());
    assert_eq!(forward_join.as_str(), "forward");
    assert_eq!(forward_join.exchange_left_id, "syn2-sub-003");
    assert_eq!(forward_join.exchange_right_id, "syn2-sub-004");
    assert_eq!(
        forward_join.canonical_side_for_exchange_side(ExchangeSide::Left),
        CanonicalSide::Left
    );
    assert_eq!(
        forward_join.canonical_side_for_exchange_side(ExchangeSide::Right),
        CanonicalSide::Right
    );
    let forward_gold = input
        .gold_spans
        .get(EXACT_DUPLICATE_EXAMPLE)
        .expect("forward gold spans projected");
    let forward_gold_left = span_on(forward_gold, EXACT_DUPLICATE_EXAMPLE, ExchangeSide::Left);
    assert_eq!(forward_gold_left.submission_id, "syn2-sub-003");
    assert_eq!(forward_gold_left.file_id, file_003.file_id);
    assert_eq!(forward_gold_left.canonical_side, CanonicalSide::Left);
    let forward_gold_right = span_on(forward_gold, EXACT_DUPLICATE_EXAMPLE, ExchangeSide::Right);
    assert_eq!(forward_gold_right.submission_id, "syn2-sub-004");
    assert_eq!(forward_gold_right.file_id, file_004.file_id);
    assert_eq!(forward_gold_right.canonical_side, CanonicalSide::Right);
    assert_eq!(file_003.content_sha256, file_004.content_sha256);
    let forward_predicted = input
        .predicted_spans
        .get(EXACT_DUPLICATE_EXAMPLE)
        .expect("forward predicted spans projected");
    assert!(!forward_predicted.is_empty());
    for span in forward_predicted {
        match span.side {
            ExchangeSide::Left => {
                assert_eq!(span.file_id, file_003.file_id);
                assert_eq!(span.submission_id, "syn2-sub-003");
                assert_eq!(span.canonical_side, CanonicalSide::Left);
            }
            ExchangeSide::Right => {
                assert_eq!(span.file_id, file_004.file_id);
                assert_eq!(span.submission_id, "syn2-sub-004");
                assert_eq!(span.canonical_side, CanonicalSide::Right);
            }
        }
    }

    // Outcomes match real canonical pairs; lexical-only run exposes no score.
    let outcome = input
        .outcomes
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("outcome projected");
    assert_eq!(outcome.pair_id, reversed_pair.pair_id.as_str());
    assert_eq!(outcome.status, PairStatus::Evaluated);
    assert_eq!(outcome.reason_codes, reversed_pair.reason_codes.as_slice());
    assert_eq!(outcome.rank, reversed_pair.rank);
    assert_eq!(outcome.raw_score, None);
    assert_eq!(outcome.evidence_count, reversed_pair.evidence.len());
    assert!(input.raw_scores.is_empty());
    assert!(!input.fully_explained_ids.contains(REVERSED_PAIR_EXAMPLE));

    // Coverage and reference IDs are filtered to the exchange projection while
    // retaining the full pair counts.
    let ledger = &fixture.output.artifact.coverage;
    assert_eq!(input.coverage.scope, fixture.prepared.scope());
    assert_eq!(input.coverage.mode, ComparisonMode::Exhaustive);
    assert_eq!(input.coverage.eligible_pairs, 6);
    assert_eq!(input.coverage.evaluated_pairs, 6);
    assert_eq!(input.coverage.partial_pairs, 0);
    assert_eq!(input.coverage.not_evaluated_pairs, 0);
    assert!(input.coverage.complete);
    assert_eq!(input.coverage.recall, &ledger.recall);
    assert_eq!(
        input.coverage.inclusion_rules,
        ledger.inclusion_rules.as_str()
    );
    assert_eq!(
        input.coverage.enumeration_rule,
        ledger.enumeration_rule.as_deref()
    );
    assert_eq!(
        input.coverage.not_evaluated_by_reason,
        ledger.not_evaluated_by_reason.as_slice()
    );
    assert!(input.coverage.approximation.is_none());
    let exchange_examples: BTreeSet<&str> =
        fixture.example_ids.iter().map(String::as_str).collect();
    assert_eq!(input.candidate_evaluated_ids, exchange_examples);
    // All outcomes lack a real raw score in this lexical-only run.
    assert_eq!(input.not_evaluated_ids, exchange_examples);
    assert_eq!(
        input.exhaustive_reference_ids,
        Some(exchange_examples.clone())
    );
    assert_eq!(input.exhaustive_reference_pair_count, Some(6));
    assert_eq!(input.exhaustive_reference_unmapped_pair_count, Some(4));
    assert_eq!(input.exclusions, fixture.prepared.exclusions());
}

#[test]
fn projection_rejects_snapshot_scope_hash_and_offset_mismatches() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let other_digest = sha256_hex(b"synthetic mismatched snapshot");
    let mut resolver = fixture.resolver.clone();

    // Snapshot digest drift in handoff, provenance, and version manifest.
    let mut output = fixture.output.clone();
    output.handoff.input_snapshot_sha256 = other_digest.clone();
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );
    let mut output = fixture.output.clone();
    output.provenance.input_snapshot_sha256 = other_digest.clone();
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );
    let mut output = fixture.output.clone();
    output.handoff.manifest.versions.input_snapshot_sha256 = other_digest.clone();
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );

    // Handoff scope/coverage drift against the prepared run or artifact.
    let mut output = fixture.output.clone();
    output.handoff.scope.assignment_id = "assignment-other".to_owned();
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );
    let mut output = fixture.output.clone();
    output.artifact.coverage.eligible_pairs += 1;
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );

    // Bundle scope does not match the prepared run scope.
    let mut bundle = fixture.bundle.clone();
    bundle.scope.assignment_id = "assignment-other".to_owned();
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_scope_mismatch",
    );
    let mut bundle = fixture.bundle.clone();
    bundle.scope.cohort_ids.push("cohort-2".to_owned());
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_scope_mismatch",
    );
    let mut bundle = fixture.bundle.clone();
    bundle.scope.cross_cohort_authorized = true;
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_scope_mismatch",
    );

    // Bundle-level validation defect (missing companion metadata).
    let mut bundle = fixture.bundle.clone();
    bundle.metadata.remove(REVERSED_PAIR_EXAMPLE);
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );

    // Bundle-only schema-valid mutation whose content hash disagrees with the
    // prepared snapshot file.
    let adjudication_id = fixture
        .fixture
        .example(REVERSED_PAIR_EXAMPLE)
        .adjudication_id
        .clone();
    let fake_hash = sha256_hex(b"synthetic mismatched content");
    let mut bundle = fixture.bundle.clone();
    manifest_entry_mut(
        &mut bundle,
        REVERSED_PAIR_EXAMPLE,
        ExchangeSide::Left,
        "syn2-file-001",
    )
    .content_sha256 = fake_hash.clone();
    gold_span_mut(
        &mut bundle,
        &adjudication_id,
        ExchangeSide::Left,
        "syn2-file-001",
    )
    .content_sha256 = fake_hash;
    bundle.bundle_version = "1.0.0+case-hash-mismatch".to_owned();
    let bundle = bundle
        .seal()
        .expect("hash-changed bundle remains valid under bundle-only validation");
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_content_manifest_mismatch",
    );

    // Bundle-only schema-valid mutation whose file identity disagrees with the
    // prepared snapshot file.
    let mut bundle = fixture.bundle.clone();
    manifest_entry_mut(
        &mut bundle,
        REVERSED_PAIR_EXAMPLE,
        ExchangeSide::Right,
        "syn2-file-002",
    )
    .file_id = "syn2-file-999".to_owned();
    gold_span_mut(
        &mut bundle,
        &adjudication_id,
        ExchangeSide::Right,
        "syn2-file-002",
    )
    .file_id = "syn2-file-999".to_owned();
    bundle.bundle_version = "1.0.0+case-file-identity-mismatch".to_owned();
    let bundle = bundle
        .seal()
        .expect("renamed bundle remains valid under bundle-only validation");
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_content_manifest_mismatch",
    );

    // Authorized source bytes no longer match the declared immutable digest.
    let mut tampered = build_resolver_with(
        &fixture.fixture,
        &fixture.bundle,
        |example_id, side, file_id, bytes| {
            if example_id == REVERSED_PAIR_EXAMPLE
                && side == ExchangeSide::Left
                && file_id == "syn2-file-001"
            {
                bytes[0] ^= 0x20;
            }
        },
    );
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut tampered,
        Split::Train,
        None,
        "evaluation_resolver_rejected",
    );

    // Selecting a split whose exchange rows are populated but whose prepared
    // submissions belong to other splits is rejected by split isolation.
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Test,
        None,
        "evaluation_off_split_submission",
    );

    // Recall references must match the verified snapshot/scope and label.
    let mut bad_reference = reference_for(&fixture.prepared, "synthetic-reference");
    bad_reference.input_snapshot_sha256 = other_digest;
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&bad_reference),
        "evaluation_reference_mismatch",
    );
    let wrong_label = reference_for(&fixture.prepared, "wrong-reference-label");
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&wrong_label),
        "evaluation_reference_mismatch",
    );
    let mut unknown_pair_reference =
        reference_for(&fixture.prepared, "exhaustive-complete-enumeration");
    unknown_pair_reference
        .reference_pair_ids
        .push("pair-outside-prepared-run".to_owned());
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&unknown_pair_reference),
        "evaluation_reference_mismatch",
    );

    // Offset mismatch: resealed bundle whose gold span cuts through a multibyte
    // UTF-8 scalar is rejected against the authorized original content.
    let multibyte = evaluation_fixture(
        &[MULTIBYTE_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let example = multibyte.fixture.example(MULTIBYTE_EXAMPLE);
    let left_file = &example.left_files[0];
    let text = std::str::from_utf8(&left_file.bytes).expect("fixture content is valid UTF-8");
    let multibyte_adjudication_id = example.adjudication_id.clone();
    let multibyte_span = example
        .adjudication
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Left && span.file_id == left_file.file_id)
        .expect("multibyte left gold span");
    let start = multibyte_span.start_byte as usize;
    let end = multibyte_span.end_byte as usize;
    let interior = (start..end)
        .find(|&index| !text.is_char_boundary(index))
        .expect("fixture gold span contains a multibyte character");
    let mut resolver = multibyte.resolver.clone();
    for mutate_end in [false, true] {
        let mut bundle = multibyte.bundle.clone();
        let target = gold_span_mut(
            &mut bundle,
            &multibyte_adjudication_id,
            ExchangeSide::Left,
            &left_file.file_id,
        );
        if mutate_end {
            target.end_byte = interior as u64;
        } else {
            target.start_byte = interior as u64;
        }
        bundle.bundle_version = format!(
            "1.0.0+case-utf8-offset-{}",
            if mutate_end { "end" } else { "start" }
        );
        let bundle = bundle
            .seal()
            .expect("interior UTF-8 offset remains valid under bundle-only schema");
        let error = expect_error(
            &multibyte.prepared,
            &multibyte.output,
            &bundle,
            &mut resolver,
            Split::Train,
            None,
            "evaluation_span_utf8_boundary",
        );
        assert!(error.message.contains("UTF-8"));
    }

    // Offset mismatch: gold span beyond the file's raw length is rejected by
    // bundle validation before projection.
    let mut bundle = multibyte.bundle.clone();
    gold_span_mut(
        &mut bundle,
        &multibyte_adjudication_id,
        ExchangeSide::Left,
        &left_file.file_id,
    )
    .end_byte = left_file.byte_length + 1;
    let error = expect_error(
        &multibyte.prepared,
        &multibyte.output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );
    assert!(error.message.contains("gold_span_out_of_bounds"));
}

#[test]
fn coverage_reference_ids_keep_known_unknown_empty_and_full_pair_counts() {
    let exhaustive = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let input = project(&exhaustive);
    let ledger = &exhaustive.output.artifact.coverage;
    let exchange_examples: BTreeSet<&str> =
        exhaustive.example_ids.iter().map(String::as_str).collect();
    assert_eq!(input.coverage.mode, ComparisonMode::Exhaustive);
    assert_eq!(input.coverage.eligible_pairs, 6);
    assert_eq!(input.coverage.evaluated_pairs, 6);
    assert_eq!(input.coverage.partial_pairs, 0);
    assert_eq!(input.coverage.not_evaluated_pairs, 0);
    assert!(input.coverage.complete);
    assert_eq!(input.coverage.recall, &ledger.recall);
    assert!(matches!(
        input.coverage.recall,
        CandidateRecall::Validated { estimate, reference, .. }
            if (*estimate - 1.0).abs() < 1e-12
                && reference.as_str() == "exhaustive-complete-enumeration"
    ));
    assert_eq!(input.candidate_evaluated_ids, exchange_examples);
    assert_eq!(
        input.exhaustive_reference_ids,
        Some(exchange_examples.clone())
    );
    assert_eq!(input.exhaustive_reference_pair_count, Some(6));
    assert_eq!(input.exhaustive_reference_mapped_pair_count, Some(2));
    assert_eq!(input.exhaustive_reference_unmapped_pair_count, Some(4));
    assert_eq!(input.candidate_evaluated_reference_pair_count, Some(6));
    assert_eq!(input.exhaustive_reference_positive_count, Some(2));
    assert_eq!(input.candidate_evaluated_reference_positive_count, Some(2));
    assert!(input.recall_reference_binding.is_none());
    assert_eq!(
        input.exhaustive_reference_mapped_pair_count.unwrap()
            + input.exhaustive_reference_unmapped_pair_count.unwrap(),
        input.exhaustive_reference_pair_count.unwrap()
    );

    // Candidate mode without a caller reference: recall is unknown (not an
    // empty validated reference), while post-budget coverage counts are kept.
    let unknown = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        false,
    );
    let input = project(&unknown);
    let ledger = &unknown.output.artifact.coverage;
    assert_eq!(input.coverage.mode, ComparisonMode::Candidate);
    assert_eq!(input.coverage.eligible_pairs, 6);
    assert_eq!(input.coverage.evaluated_pairs, ledger.evaluated_pairs);
    assert!(input.coverage.evaluated_pairs <= 1);
    assert_eq!(input.coverage.partial_pairs, ledger.partial_pairs);
    assert_eq!(
        input.coverage.not_evaluated_pairs,
        ledger.not_evaluated_pairs
    );
    assert!(input.coverage.not_evaluated_pairs >= 5);
    assert_eq!(
        input.coverage.eligible_pairs,
        input.coverage.evaluated_pairs + input.coverage.not_evaluated_pairs
    );
    assert_eq!(
        input.coverage.not_evaluated_by_reason,
        ledger.not_evaluated_by_reason.as_slice()
    );
    assert!(!input.coverage.complete);
    assert_eq!(input.coverage.recall, &ledger.recall);
    assert!(matches!(
        input.coverage.recall,
        CandidateRecall::Unknown { .. }
    ));
    assert_eq!(input.exhaustive_reference_ids, None);
    assert_eq!(input.exhaustive_reference_pair_count, None);
    assert_eq!(input.exhaustive_reference_mapped_pair_count, None);
    assert_eq!(input.exhaustive_reference_unmapped_pair_count, None);
    assert_eq!(input.candidate_evaluated_reference_pair_count, None);
    assert_eq!(input.exhaustive_reference_positive_count, None);
    assert_eq!(input.candidate_evaluated_reference_positive_count, None);
    assert!(input.recall_reference_binding.is_none());
    let post_budget: BTreeSet<&str> = input
        .outcomes
        .iter()
        .filter(|(_, outcome)| post_budget_evaluated(outcome.status))
        .map(|(example_id, _)| *example_id)
        .collect();
    assert_eq!(input.candidate_evaluated_ids, post_budget);
    let not_evaluated: BTreeSet<&str> = input
        .outcomes
        .iter()
        .filter(|(_, outcome)| outcome.status == PairStatus::NotEvaluated)
        .map(|(example_id, _)| *example_id)
        .collect();
    assert!(
        !not_evaluated.is_empty(),
        "pair budget 1 cannot evaluate both exchange pairs"
    );
    assert!(post_budget.is_disjoint(&not_evaluated));
    for example_id in &not_evaluated {
        let outcome = input.outcomes.get(*example_id).expect("outcome exists");
        assert_eq!(outcome.status, PairStatus::NotEvaluated);
        assert_eq!(outcome.reason_codes.len(), 1);
        assert_eq!(outcome.evidence_count, 0);
        assert!(outcome.raw_score.is_none());
        assert!(!input.raw_scores.contains_key(*example_id));
        assert!(input.predicted_spans.get(*example_id).unwrap().is_empty());
        assert!(input.not_evaluated_ids.contains(*example_id));
        assert!(!input.candidate_evaluated_ids.contains(*example_id));
    }

    // Candidate mode with an explicit empty caller reference: known-empty
    // reference projects Some(empty set), distinct from None/unknown.
    let empty_reference = ExhaustiveRecallReference::for_prepared(
        &unknown.prepared,
        Vec::new(),
        "synthetic-empty-reference",
    );
    let empty_output =
        run_lexical_with_reference(&unknown.prepared, &unknown.manifest, &empty_reference);
    let mut resolver = unknown.resolver.clone();
    let empty_input = EvaluationInput::new(
        &unknown.prepared,
        &empty_output,
        &unknown.bundle,
        Split::Train,
        &mut resolver,
        Some(&empty_reference),
    )
    .expect("explicit empty recall reference projects as an empty known set");
    assert_eq!(
        empty_input.exhaustive_reference_ids,
        Some(BTreeSet::<&str>::new())
    );
    assert_eq!(empty_input.exhaustive_reference_pair_count, Some(0));
    assert_eq!(empty_input.exhaustive_reference_mapped_pair_count, Some(0));
    assert_eq!(
        empty_input.exhaustive_reference_unmapped_pair_count,
        Some(0)
    );
    assert_eq!(
        empty_input.candidate_evaluated_reference_pair_count,
        Some(0)
    );
    assert_eq!(empty_input.exhaustive_reference_positive_count, Some(0));
    assert_eq!(
        empty_input.candidate_evaluated_reference_positive_count,
        Some(0)
    );
    let empty_binding = empty_input
        .recall_reference_binding
        .expect("explicit empty reference remains bound");
    assert!(empty_binding.is_empty());
    assert!(empty_binding.verify_sha256());
    assert_eq!(empty_binding.binding_sha256, empty_binding.compute_sha256());
    assert_eq!(empty_binding.pair_count(), 0);
    assert_eq!(empty_binding.reference, "synthetic-empty-reference");
    assert_eq!(
        Some(empty_binding),
        empty_output.handoff.recall_reference_binding.as_ref()
    );
    assert!(matches!(
        empty_input.coverage.recall,
        CandidateRecall::Unknown { .. }
    ));

    // Candidate mode with a known full reference: exchange IDs are mapped while
    // total and unmapped reference pair counts are preserved, and recall uses
    // post-budget evaluated pairs.
    let known = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        true,
    );
    let input = project(&known);
    let ledger = &known.output.artifact.coverage;
    assert_eq!(input.coverage.recall, &ledger.recall);
    let CandidateRecall::Validated {
        estimate,
        reference,
        ..
    } = &ledger.recall
    else {
        panic!("known non-empty reference must validate candidate recall");
    };
    assert_eq!(
        reference.as_str(),
        "synthetic-exhaustive-development-reference"
    );
    assert_eq!(
        input.exhaustive_reference_ids,
        Some(
            known
                .example_ids
                .iter()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
        )
    );
    assert_eq!(input.exhaustive_reference_pair_count, Some(6));
    assert_eq!(input.exhaustive_reference_mapped_pair_count, Some(2));
    assert_eq!(input.exhaustive_reference_unmapped_pair_count, Some(4));
    assert_eq!(input.exhaustive_reference_positive_count, Some(2));
    let evaluated_pairs = input.coverage.evaluated_pairs as usize;
    assert_eq!(
        input.candidate_evaluated_reference_pair_count,
        Some(evaluated_pairs)
    );
    let evaluated_positive = input
        .examples
        .iter()
        .filter(|example| example.label == DatasetLabel::CopyingPositive)
        .filter(|example| {
            matches!(
                input.outcomes.get(example.example_id),
                Some(outcome) if outcome.status != PairStatus::NotEvaluated
            )
        })
        .count();
    assert_eq!(
        input.candidate_evaluated_reference_positive_count,
        Some(evaluated_positive)
    );
    let binding = input
        .recall_reference_binding
        .expect("caller reference is bound into the projected input");
    assert!(binding.verify_sha256());
    assert_eq!(binding.binding_sha256, binding.compute_sha256());
    assert_eq!(binding.pair_count(), 6);
    let mut expected_pair_ids = all_eligible_pair_ids(&known.prepared);
    expected_pair_ids.sort();
    assert_eq!(binding.pair_ids, expected_pair_ids);
    assert_eq!(
        Some(binding),
        known.output.handoff.recall_reference_binding.as_ref()
    );
    let expected_estimate = ledger.evaluated_pairs as f64 / 6.0;
    assert!(
        (*estimate - expected_estimate).abs() < 1e-12,
        "candidate recall estimate {estimate} must use post-budget evaluated pairs {} of 6",
        ledger.evaluated_pairs
    );
    let post_budget: BTreeSet<&str> = input
        .outcomes
        .iter()
        .filter(|(_, outcome)| post_budget_evaluated(outcome.status))
        .map(|(example_id, _)| *example_id)
        .collect();
    assert_eq!(input.candidate_evaluated_ids, post_budget);
    assert!(input.candidate_evaluated_ids.len() <= 1);
}

#[test]
fn partial_and_not_evaluated_pairs_are_projected_without_fabricated_scores() {
    // A real preparation exclusion on syn2-sub-001 yields a partial pair while
    // the valid syn2-file-001/syn2-file-002 content still projects evidence.
    let partial = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive().with_extra_file(
            "syn2-sub-001",
            mismatched_file(
                "syn2-excluded-001",
                b"hash-mismatched synthetic payload that preparation must isolate",
            ),
        ),
        false,
    );
    assert_eq!(partial.output.handoff.pairs.len(), 1);
    let pair = &partial.output.handoff.pairs[0];
    assert_eq!(pair.status, PairStatus::Partial);
    assert_eq!(
        partial.output.handoff.pair_handoffs[0].raw_score, None,
        "lexical-only run must not carry a raw score"
    );
    let input = project(&partial);
    let outcome = input
        .outcomes
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("partial outcome projected");
    assert_eq!(outcome.status, PairStatus::Partial);
    assert_eq!(outcome.reason_codes, pair.reason_codes.as_slice());
    assert_eq!(
        outcome.reason_codes,
        [CoverageReason::InvalidContent].as_slice()
    );
    assert_eq!(outcome.rank, pair.rank);
    assert_eq!(outcome.evidence_count, pair.evidence.len());
    assert_eq!(outcome.raw_score, None);
    assert!(input.raw_scores.is_empty());
    assert!(input.raw_scores.get(REVERSED_PAIR_EXAMPLE).is_none());
    assert!(input.not_evaluated_ids.contains(REVERSED_PAIR_EXAMPLE));
    assert!(
        input
            .candidate_evaluated_ids
            .contains(REVERSED_PAIR_EXAMPLE)
    );
    assert_eq!(
        input.coverage.partial_pairs,
        partial.output.artifact.coverage.partial_pairs
    );
    assert_eq!(input.coverage.partial_pairs, 1);
    assert_eq!(input.coverage.evaluated_pairs, 1);
    assert_eq!(input.coverage.eligible_pairs, 1);
    assert_eq!(input.coverage.not_evaluated_pairs, 0);
    assert!(!input.coverage.complete);
    assert_eq!(
        input.exclusions,
        partial.prepared.exclusions(),
        "real exclusions are preserved"
    );
    assert_eq!(input.exclusions.len(), 1);
    let exclusion = &input.exclusions[0];
    assert!(matches!(
        &exclusion.owner,
        ExclusionOwner::Submission(owner) if &**owner == "syn2-sub-001"
    ));
    assert_eq!(exclusion.file_id.as_deref(), Some("syn2-excluded-001"));
    assert_eq!(exclusion.reason, ExclusionReason::HashMismatch);
    assert!(
        !input
            .gold_spans
            .get(REVERSED_PAIR_EXAMPLE)
            .unwrap()
            .is_empty()
    );
    let predicted = input
        .predicted_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("partial pair still projects accepted evidence");
    assert_eq!(predicted.len(), 2 * pair.evidence.len());
    assert!(!predicted.is_empty());

    // A real post-budget not_evaluated pair carries no evidence, no outcome
    // score, and no raw score entry; the evaluator must skip it rather than
    // fabricate a zero score.
    let candidate = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        false,
    );
    let input = project(&candidate);
    let not_evaluated_example = input
        .outcomes
        .iter()
        .find(|(_, outcome)| outcome.status == PairStatus::NotEvaluated)
        .map(|(example_id, _)| *example_id)
        .expect("pair budget 1 leaves an exchange example not evaluated");
    let outcome = input
        .outcomes
        .get(not_evaluated_example)
        .expect("not-evaluated outcome projected");
    assert_eq!(outcome.status, PairStatus::NotEvaluated);
    assert_eq!(outcome.reason_codes.len(), 1);
    assert!(matches!(
        outcome.reason_codes[0],
        CoverageReason::Blocking | CoverageReason::Budget
    ));
    assert!(outcome.rank.is_none());
    assert!(outcome.raw_score.is_none());
    assert_eq!(outcome.evidence_count, 0);
    assert!(input.raw_scores.get(not_evaluated_example).is_none());
    assert!(input.not_evaluated_ids.contains(not_evaluated_example));
    assert!(
        !input
            .candidate_evaluated_ids
            .contains(not_evaluated_example)
    );
    assert!(
        input
            .predicted_spans
            .get(not_evaluated_example)
            .expect("predicted span key present")
            .is_empty()
    );
    assert!(
        !input
            .gold_spans
            .get(not_evaluated_example)
            .expect("gold span key present")
            .is_empty()
    );
}

#[test]
fn reference_identity_drift_and_duplicate_reference_ids_are_rejected() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    assert!(fixture.output.handoff.recall_reference_binding.is_none());
    let eligible = all_eligible_pair_ids(&fixture.prepared);
    assert_eq!(eligible.len(), 6);

    let first_ids: Vec<String> = eligible[0..3].to_vec();
    let first = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        first_ids.clone(),
        "synthetic-reference-drift",
    );
    let output = run_lexical_with_reference(&fixture.prepared, &fixture.manifest, &first);
    let binding = output
        .handoff
        .recall_reference_binding
        .as_ref()
        .expect("pipeline binds the caller reference");
    assert!(binding.verify_sha256());
    assert_eq!(binding.binding_sha256, binding.compute_sha256());
    let mut sorted_first = first_ids.clone();
    sorted_first.sort();
    assert_eq!(binding.pair_ids, sorted_first);
    assert_eq!(binding.pair_count(), 3);
    assert_eq!(binding.reference, "synthetic-reference-drift");
    assert!(matches!(
        &output.handoff.coverage.recall,
        CandidateRecall::Validated { estimate, reference, .. }
            if (*estimate - 1.0).abs() < 1e-12
                && reference.as_str() == "synthetic-reference-drift"
    ));

    let mut resolver = fixture.resolver.clone();
    let exact = EvaluationInput::new(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        Split::Train,
        &mut resolver,
        Some(&first),
    )
    .expect("exact bound reference projects");
    assert_eq!(exact.recall_reference_binding, Some(binding));
    assert_eq!(exact.exhaustive_reference_pair_count, Some(3));
    assert_eq!(
        exact.exhaustive_reference_mapped_pair_count.unwrap()
            + exact.exhaustive_reference_unmapped_pair_count.unwrap(),
        3
    );

    // Caller-provided pair order may differ; canonical set identity still matches.
    let mut reversed_ids = first_ids.clone();
    reversed_ids.reverse();
    let reordered = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        reversed_ids,
        "synthetic-reference-drift",
    );
    let mut resolver = fixture.resolver.clone();
    let reordered_input = EvaluationInput::new(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        Split::Train,
        &mut resolver,
        Some(&reordered),
    )
    .expect("same canonical reference set in different caller order projects");
    assert_eq!(reordered_input.recall_reference_binding, Some(binding));

    // Same label, snapshot, scope, and count with different membership must be
    // rejected even though exhaustive recall also reports 1.0 for the replacement.
    let replacement_ids = vec![
        eligible[0].clone(),
        eligible[1].clone(),
        eligible[3].clone(),
    ];
    let replacement = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        replacement_ids,
        "synthetic-reference-drift",
    );
    let mut resolver = fixture.resolver.clone();
    expect_error(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&replacement),
        "evaluation_reference_mismatch",
    );

    // Duplicate pair identifiers are rejected by pipeline binding and by
    // projection validation even when no reference was bound to the output.
    let mut duplicate_ids = eligible.clone();
    duplicate_ids.push(eligible[0].clone());
    let duplicate = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        duplicate_ids,
        "synthetic-reference-drift",
    );
    let pipeline_error =
        try_run_lexical_with_reference(&fixture.prepared, &fixture.manifest, &duplicate)
            .expect_err("duplicate reference pair identifiers must fail pipeline binding");
    assert_eq!(pipeline_error.code, "recall_reference_invalid");
    assert!(!pipeline_error.message.is_empty());

    let mut resolver = fixture.resolver.clone();
    expect_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&duplicate),
        "evaluation_reference_mismatch",
    );

    // A frozen binding whose canonical membership drifted from its digest is
    // rejected even when the caller supplies no reference.
    let mut drifted = output.clone();
    drifted
        .handoff
        .recall_reference_binding
        .as_mut()
        .expect("bound output has a frozen recall reference")
        .pair_ids
        .pop();
    let mut resolver = fixture.resolver.clone();
    expect_error(
        &fixture.prepared,
        &drifted,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_reference_mismatch",
    );

    // Duplicate exchange example identifiers fail bundle validation before
    // projection rather than silently collapsing rows in the join.
    let mut duplicate_bundle = fixture.bundle.clone();
    let duplicate_row = duplicate_bundle.exchange.examples[0].clone();
    duplicate_bundle.exchange.examples.push(duplicate_row);
    let mut resolver = fixture.resolver.clone();
    let bundle_error = expect_error(
        &fixture.prepared,
        &fixture.output,
        &duplicate_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );
    assert!(
        bundle_error.message.contains("duplicate_example_id"),
        "bundle rejection must name duplicate_example_id: {}",
        bundle_error.message
    );
}

#[test]
fn split_contamination_rejects_off_split_prepared_submissions() {
    let fixture = SyntheticFixture::load();
    let bundle = build_bundle_with_splits(
        &fixture,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );

    // Control: a prepared population restricted to the selected split is
    // isolated even though the bundle also contains an off-split row.
    let (train_prepared, train_manifest) = build_prepared(
        &fixture,
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    verify_evaluation_split_isolation(&train_prepared, &bundle, Split::Train)
        .expect("selected split without off-split submissions is isolated");
    let train_output = run_lexical(&train_prepared, &train_manifest);
    let mut resolver = build_resolver(&fixture, &bundle);
    EvaluationInput::new(
        &train_prepared,
        &train_output,
        &bundle,
        Split::Train,
        &mut resolver,
        None,
    )
    .expect("isolated selected split projects");

    // A prepared population that includes submissions assigned by the bundle
    // to Test must be rejected before analysis and by projection preflight.
    let (contaminated_prepared, contaminated_manifest) = build_prepared(
        &fixture,
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    let preflight =
        verify_evaluation_split_isolation(&contaminated_prepared, &bundle, Split::Train)
            .expect_err("prepared population with off-split submissions must be rejected");
    assert_eq!(preflight.code, "evaluation_off_split_submission");
    assert!(!preflight.message.is_empty());

    let contaminated_output = run_lexical(&contaminated_prepared, &contaminated_manifest);
    let mut resolver = build_resolver(&fixture, &bundle);
    let projection_error = expect_error(
        &contaminated_prepared,
        &contaminated_output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_off_split_submission",
    );
    assert_eq!(projection_error.code, "evaluation_off_split_submission");
}

#[test]
fn real_evaluator_reports_asymmetric_swapped_file_evidence_counts_and_iou() {
    let mut fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        true,
    );
    let adjudication_id = fixture
        .fixture
        .example(REVERSED_PAIR_EXAMPLE)
        .adjudication_id
        .clone();
    let file_002_bytes = fixture.fixture.submissions["syn2-sub-002"].files[0]
        .bytes
        .clone();
    {
        let adjudication = fixture
            .bundle
            .adjudications
            .get_mut(&adjudication_id)
            .expect("reversed fixture adjudication exists");
        adjudication
            .supporting_spans
            .retain(|span| span.side == ExchangeSide::Left);
        assert_eq!(adjudication.supporting_spans.len(), 1);
        let span = &mut adjudication.supporting_spans[0];
        assert_eq!(span.side, ExchangeSide::Left);
        assert_eq!(span.file_id, "syn2-file-002");
        let text = std::str::from_utf8(&file_002_bytes).expect("fixture content is UTF-8");
        let mut trimmed_end = span.end_byte - 48;
        while trimmed_end > span.start_byte && !text.is_char_boundary(trimmed_end as usize) {
            trimmed_end -= 1;
        }
        assert!(trimmed_end > span.start_byte);
        assert!(text.is_char_boundary(trimmed_end as usize));
        span.end_byte = trimmed_end;
    }
    fixture.bundle.bundle_version = "1.0.0+case-asymmetric-swapped-evidence".to_owned();
    let sealed = fixture
        .bundle
        .clone()
        .seal()
        .expect("asymmetric swapped fixture bundle seals");
    fixture.bundle = sealed;

    let input = project(&fixture);
    let join = input
        .joins
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("reversed join projected");
    assert_eq!(join.orientation, EvaluationOrientation::Swapped);
    let gold = input
        .gold_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("gold spans projected");
    assert_eq!(gold.len(), 1);
    assert_eq!(gold[0].side, ExchangeSide::Left);
    assert_eq!(gold[0].canonical_side, CanonicalSide::Right);
    assert_eq!(gold[0].submission_id, "syn2-sub-002");
    assert_eq!(gold[0].file_id, "syn2-file-002");
    let predicted = input
        .predicted_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("predicted spans projected");
    assert!(predicted.iter().any(|span| span.side == ExchangeSide::Left));
    assert!(
        predicted
            .iter()
            .any(|span| span.side == ExchangeSide::Right)
    );

    let expected = expected_evidence_metrics(&input, &input.candidate_evaluated_ids);
    assert_eq!(expected.gold_spans, 1);
    assert!(
        expected.predicted_spans > expected.gold_spans,
        "asymmetric swapped fixture must have more predicted than gold spans"
    );
    assert!(expected.matched_spans >= 1);
    assert!(
        expected.span_precision.expect("predicted spans exist") < 1.0,
        "one-sided gold leaves opposite-side predicted spans unmatched"
    );
    assert!(
        expected.mean_iou.expect("at least one match") < 1.0,
        "cropped swapped gold span must yield non-unit IoU"
    );

    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("real evaluator call must succeed for asymmetric swapped fixture");
    assert_ok_evidence(&view, &expected);
    assert_eq!(view.evidence.gold_spans, 1);
    assert_eq!(view.evidence.predicted_spans, expected.predicted_spans);
    assert_eq!(view.evidence.matched_spans, expected.matched_spans);
    assert_optional_f64_close(view.evidence.mean_iou, expected.mean_iou, "report mean IoU");
}

#[test]
fn real_evaluator_distinguishes_scoreless_retrieval_from_genuine_budget_omissions() {
    let exhaustive = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let exhaustive_input = project(&exhaustive);
    let exhaustive_examples: BTreeSet<&str> =
        exhaustive.example_ids.iter().map(String::as_str).collect();
    assert_eq!(exhaustive_input.not_evaluated_ids, exhaustive_examples);
    assert_eq!(
        exhaustive_input.candidate_evaluated_ids,
        exhaustive_examples
    );
    let expected_exhaustive =
        expected_evidence_metrics(&exhaustive_input, &exhaustive_input.candidate_evaluated_ids);
    assert!(expected_exhaustive.total_spans > 0);
    let exhaustive_view = evaluate_fixture_real(&exhaustive, Split::Train)
        .expect("real evaluator must accept scoreless exhaustive retrieval");
    assert_ok_evidence(&exhaustive_view, &expected_exhaustive);
    assert_eq!(exhaustive_view.n_usable, 0);
    assert_eq!(
        exhaustive_view.exclusions_not_evaluated,
        exhaustive_examples.len()
    );
    assert_eq!(
        exhaustive_view.average_precision,
        RealMetricView::new(None, 0, "insufficient_data")
    );

    let candidate = evaluation_fixture(
        &[EXACT_DUPLICATE_EXAMPLE, REVERSED_PAIR_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::candidate(Some(1)),
        true,
    );
    let candidate_input = project(&candidate);
    let all_examples: BTreeSet<&str> = candidate.example_ids.iter().map(String::as_str).collect();
    let retrieved = candidate_input.candidate_evaluated_ids.clone();
    let omitted: BTreeSet<&str> = all_examples
        .iter()
        .copied()
        .filter(|example_id| !retrieved.contains(example_id))
        .collect();
    assert_eq!(retrieved, BTreeSet::from([EXACT_DUPLICATE_EXAMPLE]));
    assert_eq!(omitted, BTreeSet::from([REVERSED_PAIR_EXAMPLE]));
    assert_eq!(candidate_input.not_evaluated_ids, all_examples);
    let omitted_outcome = candidate_input
        .outcomes
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("budget-omitted outcome projected");
    assert_eq!(omitted_outcome.status, PairStatus::NotEvaluated);
    assert_eq!(
        omitted_outcome.reason_codes,
        [CoverageReason::Budget].as_slice()
    );
    assert_eq!(omitted_outcome.raw_score, None);
    assert_eq!(omitted_outcome.evidence_count, 0);

    let expected_retrieved = expected_evidence_metrics(&candidate_input, &retrieved);
    let expected_all = expected_evidence_metrics(&candidate_input, &all_examples);
    assert!(
        expected_retrieved.gold_spans < expected_all.gold_spans,
        "budget-omitted gold spans must be excluded from retrieved evidence"
    );
    assert!(expected_retrieved.total_spans > 0);
    assert!(expected_retrieved.predicted_spans > 0);
    let candidate_view = evaluate_fixture_real(&candidate, Split::Train)
        .expect("real evaluator must accept scoreless retrieved evidence with budget misses");
    assert_ok_evidence(&candidate_view, &expected_retrieved);
    assert_eq!(
        candidate_view.evidence.gold_spans,
        expected_retrieved.gold_spans
    );
    assert_eq!(
        candidate_view.evidence.predicted_spans,
        expected_retrieved.predicted_spans
    );
    assert_eq!(candidate_view.n_usable, 0);
    assert_eq!(candidate_view.exclusions_not_evaluated, all_examples.len());
    assert_eq!(
        candidate_view.average_precision,
        RealMetricView::new(None, 0, "insufficient_data")
    );
    assert_eq!(candidate_view.coverage.mode, "candidate");
    assert_eq!(candidate_view.coverage.status, "incomplete_coverage");
    let evaluated_pairs = candidate_input.coverage.evaluated_pairs as usize;
    assert_eq!(evaluated_pairs, 1);
    assert_coverage_recall(
        &candidate_view.coverage.recall,
        Some(evaluated_pairs as f64 / 6.0),
        6,
        "ok",
    );
    assert_coverage_recall(
        &candidate_view.coverage.copying_positive_recall,
        Some(0.5),
        2,
        "ok",
    );
    assert_eq!(candidate_view.coverage.missed_positive_count, Some(1));
    assert_eq!(
        candidate_view.coverage.missed_positive_ids,
        Some(vec![REVERSED_PAIR_EXAMPLE.to_owned()])
    );
}

#[test]
fn real_evaluator_uses_full_pair_counts_and_split_positive_recall_with_baselines() {
    let known = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, HARD_NEGATIVE_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        true,
    );
    let known_input = project(&known);
    assert_eq!(known_input.exhaustive_reference_pair_count, Some(6));
    assert_eq!(known_input.exhaustive_reference_mapped_pair_count, Some(2));
    assert_eq!(
        known_input.exhaustive_reference_unmapped_pair_count,
        Some(4)
    );
    assert_eq!(known_input.exhaustive_reference_positive_count, Some(1));
    let evaluated_pairs = known_input.coverage.evaluated_pairs as usize;
    let evaluated_positive = if known_input
        .outcomes
        .get(REVERSED_PAIR_EXAMPLE)
        .is_some_and(|outcome| outcome.status != PairStatus::NotEvaluated)
    {
        1
    } else {
        0
    };
    assert_eq!(
        known_input.candidate_evaluated_reference_pair_count,
        Some(evaluated_pairs)
    );
    assert_eq!(
        known_input.candidate_evaluated_reference_positive_count,
        Some(evaluated_positive)
    );
    let known_view = evaluate_fixture_real(&known, Split::Train)
        .expect("real evaluator must succeed with a full reference");
    assert_eq!(known_view.coverage.mode, "candidate");
    assert_eq!(known_view.coverage.status, "incomplete_coverage");
    assert_coverage_recall(
        &known_view.coverage.recall,
        Some(evaluated_pairs as f64 / 6.0),
        6,
        "ok",
    );
    assert_coverage_recall(
        &known_view.coverage.copying_positive_recall,
        Some(evaluated_positive as f64),
        1,
        "ok",
    );
    assert_eq!(
        known_view.coverage.missed_positive_count,
        Some(1 - evaluated_positive)
    );
    let expected_missed = if evaluated_positive == 1 {
        Vec::new()
    } else {
        vec![REVERSED_PAIR_EXAMPLE.to_owned()]
    };
    assert_eq!(
        known_view.coverage.missed_positive_ids,
        Some(expected_missed)
    );
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("exhaustive_reference_pair_count"),
        Some(&6)
    );
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("candidate_evaluated_reference_pair_count"),
        Some(&(evaluated_pairs as i64))
    );
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("exhaustive_reference_positive_count"),
        Some(&1)
    );
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("candidate_evaluated_reference_positive_count"),
        Some(&(evaluated_positive as i64))
    );

    let unknown = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, HARD_NEGATIVE_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        false,
    );
    let unknown_input = project(&unknown);
    assert_eq!(unknown_input.exhaustive_reference_ids, None);
    assert_eq!(unknown_input.exhaustive_reference_pair_count, None);
    assert_eq!(unknown_input.candidate_evaluated_reference_pair_count, None);
    assert_eq!(unknown_input.exhaustive_reference_positive_count, None);
    assert_eq!(
        unknown_input.candidate_evaluated_reference_positive_count,
        None
    );
    let unknown_view = evaluate_fixture_real(&unknown, Split::Train)
        .expect("real evaluator must preserve unknown recall baseline");
    assert_eq!(unknown_view.coverage.mode, "candidate");
    assert_eq!(unknown_view.coverage.status, "incomplete_coverage");
    assert_coverage_recall(&unknown_view.coverage.recall, None, 0, "unknown");
    assert_coverage_recall(
        &unknown_view.coverage.copying_positive_recall,
        None,
        0,
        "unknown",
    );
    assert_eq!(unknown_view.coverage.missed_positive_count, None);
    assert_eq!(unknown_view.coverage.missed_positive_ids, None);
    for key in [
        "exhaustive_reference_pair_count",
        "candidate_evaluated_reference_pair_count",
        "exhaustive_reference_positive_count",
        "candidate_evaluated_reference_positive_count",
    ] {
        assert!(
            !unknown_view.coverage.ledger.contains_key(key),
            "unknown baseline must not fabricate ledger key `{key}`"
        );
    }

    let empty_reference = ExhaustiveRecallReference::for_prepared(
        &unknown.prepared,
        Vec::new(),
        "synthetic-empty-reference",
    );
    let mut resolver = unknown.resolver.clone();
    let empty_view = run_real_evaluation(
        &unknown.prepared,
        &unknown.manifest,
        &unknown.bundle,
        Split::Train,
        &mut resolver,
        Some(&empty_reference),
    )
    .expect("real evaluator must preserve an explicit empty recall baseline");
    assert_eq!(empty_view.coverage.mode, "candidate");
    assert_eq!(empty_view.coverage.status, "incomplete_coverage");
    assert_coverage_recall(&empty_view.coverage.recall, None, 0, "insufficient_data");
    assert_coverage_recall(
        &empty_view.coverage.copying_positive_recall,
        None,
        0,
        "insufficient_data",
    );
    assert_eq!(empty_view.coverage.missed_positive_count, Some(0));
    assert_eq!(
        empty_view.coverage.missed_positive_ids,
        Some(Vec::<String>::new())
    );
    for key in [
        "exhaustive_reference_pair_count",
        "candidate_evaluated_reference_pair_count",
        "exhaustive_reference_positive_count",
        "candidate_evaluated_reference_positive_count",
    ] {
        assert_eq!(
            empty_view.coverage.ledger.get(key),
            Some(&0),
            "explicit empty baseline must preserve zero ledger key `{key}`"
        );
    }
}

#[test]
fn real_evaluator_report_contains_no_raw_fixture_content() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, MULTIBYTE_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        true,
    );
    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("real evaluator run over real synthetic fixture must succeed");
    assert!(!view.evaluator_version.is_empty());
    let expected_snapshot = fixture
        .prepared
        .verify_input_snapshot_sha256()
        .expect("prepared fixture snapshot verifies");
    assert_eq!(
        view.content_snapshot_digest.as_str(),
        expected_snapshot.as_str()
    );
    assert!(!view.rendered_report.is_empty());
    assert!(!view.debug_report.is_empty());
    for forbidden in [
        "Synthetic long-form essay",
        "salt marsh",
        "café",
        "🧭",
        "courier left a note",
    ] {
        assert!(
            !view.rendered_report.contains(forbidden),
            "rendered evaluator report leaked raw content `{forbidden}`"
        );
        assert!(
            !view.debug_report.contains(forbidden),
            "Debug evaluator report leaked raw content `{forbidden}`"
        );
    }
    assert!(view.evidence.total_spans > 0);
}

#[test]
fn real_evaluator_fails_closed_on_scope_and_split_mismatch() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let bad_assignment = |bundle: &mut EvaluationBundle| {
        bundle.scope.assignment_id = "assignment-other".to_owned();
    };
    let bad_cohort = |bundle: &mut EvaluationBundle| {
        bundle.scope.cohort_ids.push("cohort-2".to_owned());
    };
    let bad_cross_cohort =
        |bundle: &mut EvaluationBundle| bundle.scope.cross_cohort_authorized = true;
    for mutate in [
        &bad_assignment as &dyn Fn(&mut EvaluationBundle),
        &bad_cohort as &dyn Fn(&mut EvaluationBundle),
        &bad_cross_cohort as &dyn Fn(&mut EvaluationBundle),
    ] {
        let mut bundle = fixture.bundle.clone();
        mutate(&mut bundle);
        let mut resolver = fixture.resolver.clone();
        expect_real_error(
            &fixture.prepared,
            &fixture.manifest,
            &bundle,
            &mut resolver,
            Split::Train,
            None,
            "evaluation_scope_mismatch",
        );
    }

    let synthetic = SyntheticFixture::load();
    let bundle = build_bundle_with_splits(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    let (prepared, manifest) = build_prepared(
        &synthetic,
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    let mut resolver = build_resolver(&synthetic, &bundle);
    expect_real_error(
        &prepared,
        &manifest,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_off_split_submission",
    );
    let mut resolver = build_resolver(&synthetic, &bundle);
    // The sealed full bundle carries a real calibration row, but the prepared
    // population's submissions are assigned to Train and Test, so selecting
    // Calibration rejects those off-split prepared submissions.
    expect_real_error(
        &prepared,
        &manifest,
        &bundle,
        &mut resolver,
        Split::Calibration,
        None,
        "evaluation_off_split_submission",
    );
}
