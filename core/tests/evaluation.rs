//! Integration tests for the validated evaluation-bundle projection and real
//! in-process evaluator.
//!
//! These tests use only the committed public synthetic development fixture
//! (`datasets/fixtures/m1-synthetic-v2`), canonical package files produced by
//! the real package writer and reader, the real Package-to-bundle projection,
//! a real prepared Core run, and the real lexical-only pipeline. No model,
//! scorer, or evaluator is mocked and no score is fabricated; these are
//! structural development fixtures, not real acceptance data.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::evaluation::{
    CALIBRATION_PACKAGE_ROWS, CODE_PAIR_EXAMPLE, CountingResolver, DEVELOPMENT_SUBSET_ID,
    DEVELOPMENT_SUBSET_SCHEMA_VERSION, DEVELOPMENT_SUBSET_VERSION, EXACT_DUPLICATE_EXAMPLE,
    EvaluationFixture, ExpectedEvidenceMetrics, FixtureRunOptions, HARD_NEGATIVE_EXAMPLE,
    MULTIBYTE_EXAMPLE, REVERSED_PAIR_EXAMPLE, RealEvaluationView, RealMetricView, SyntheticFixture,
    all_eligible_pair_ids, build_bundle_with_splits, build_package_parts, build_prepared,
    build_resolver_with, calibration_package_files, canonical_package_fixture,
    component_id_for, evaluate_fixture_real, evaluation_fixture, evaluation_fixture_with,
    evaluation_options, expected_evidence_metrics, fresh_package_projection,
    generate_calibration_files, historical_annotation_record, mismatched_file, package_build_parts,
    prepare_fixture_run, real_evaluation_view, reference_for, run_lexical,
    run_lexical_with_reference, run_real_evaluation, submissions_for,
    try_run_lexical_with_reference,
};
use common::{RUN_ASSIGNMENT, RUN_COHORT, encode, sha256_hex};
use homework_core::coverage::PairStatus;
use homework_core::evaluation::bridge::{
    CalibrationFileBinding, FrozenThresholdInput, run_package_evaluation,
};
use homework_core::evaluation::{
    EvaluationInput, EvaluationOrientation, EvaluationValue, verify_evaluation_preflight,
};
use homework_core::evidence::Side as CanonicalSide;
use homework_core::pipeline::PipelineOutput;
use homework_core::{
    CandidateRecall, ComparisonMode, CoverageReason, DetectionError, ExclusionOwner,
    ExclusionReason, ExhaustiveRecallReference, PreparedRun, RunManifest,
};
use homework_datasets::{
    AuthorizedContentResolver, ConflictResolutionRecord, DatasetError, EvaluationBundle,
    HeldOutUnitKind, Label as DatasetLabel, LeakageUnit, LeakageUnitKind,
    PACKAGE_PROJECTION_VERSION, PackageDigestManifest, PackageKind, PackageProjectionMode,
    ProjectedPackage, Side as ExchangeSide, Split, build_development_subset_files,
    build_full_package_files, decode_package_files, project_decoded_package,
    project_development_package_files, project_package_files,
};

fn project_with_resolver<'a, R: AuthorizedContentResolver>(
    fixture: &'a EvaluationFixture,
    output: &'a PipelineOutput,
    reference: Option<&'a ExhaustiveRecallReference>,
    resolver: &mut R,
) -> Result<EvaluationInput<'a>, DetectionError> {
    EvaluationInput::new(
        &fixture.prepared,
        output,
        &fixture.bundle,
        Split::Train,
        resolver,
        reference,
    )
}

fn project_fixture_with<'a>(
    fixture: &'a EvaluationFixture,
    output: &'a PipelineOutput,
    reference: Option<&'a ExhaustiveRecallReference>,
) -> Result<EvaluationInput<'a>, DetectionError> {
    let mut projected = fresh_package_projection(fixture);
    project_with_resolver(fixture, output, reference, projected.resolver_mut())
}

fn project<'a>(fixture: &'a EvaluationFixture) -> EvaluationInput<'a> {
    project_fixture_with(fixture, &fixture.output, fixture.recall_reference.as_ref())
        .expect("valid synthetic package-backed evaluation fixture must project")
}

fn assert_typed_error(error: &DetectionError, expected_code: &str) {
    assert_eq!(error.code, expected_code, "unexpected rejection: {error:?}");
    assert!(!error.message.is_empty());
    assert!(!error.message.contains("Traceback"));
    assert!(!error.message.contains("File \""));
}

fn expect_projection_error_for<R: AuthorizedContentResolver>(
    prepared: &PreparedRun,
    output: &PipelineOutput,
    bundle: &EvaluationBundle,
    resolver: &mut R,
    split: Split,
    reference: Option<&ExhaustiveRecallReference>,
    expected_code: &str,
) -> DetectionError {
    let error = match EvaluationInput::new(prepared, output, bundle, split, resolver, reference) {
        Ok(_) => panic!("expected evaluation projection rejection with `{expected_code}`"),
        Err(error) => error,
    };
    assert_typed_error(&error, expected_code);
    error
}

fn expect_preflight_projection_error<R: AuthorizedContentResolver>(
    prepared: &PreparedRun,
    output: &PipelineOutput,
    bundle: &EvaluationBundle,
    resolver: &mut CountingResolver<R>,
    split: Split,
    reference: Option<&ExhaustiveRecallReference>,
    expected_code: &str,
) -> DetectionError {
    let error = expect_projection_error_for(
        prepared,
        output,
        bundle,
        resolver,
        split,
        reference,
        expected_code,
    );
    assert_eq!(
        resolver.calls(),
        0,
        "preflight rejection `{expected_code}` must occur before any resolver call"
    );
    error
}

fn expect_real_preflight_error<R: AuthorizedContentResolver>(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    bundle: &EvaluationBundle,
    resolver: &mut CountingResolver<R>,
    split: Split,
    reference: Option<&ExhaustiveRecallReference>,
    expected_code: &str,
) -> DetectionError {
    let error = run_real_evaluation(prepared, manifest, bundle, split, resolver, reference)
        .expect_err("expected real evaluator preflight rejection");
    assert_typed_error(&error, expected_code);
    assert_eq!(
        resolver.calls(),
        0,
        "preflight rejection `{expected_code}` must occur before any resolver call"
    );
    error
}

fn expect_package_preflight_error(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    projected: &mut ProjectedPackage,
    split: Split,
    expected_code: &str,
) -> DetectionError {
    let options = evaluation_options(manifest, None);
    let error = run_package_evaluation(prepared, options, projected, split, None, None)
        .expect_err("expected package-based evaluator preflight rejection");
    assert_typed_error(&error, expected_code);
    assert!(
        projected.resolver().access_log().is_empty(),
        "preflight rejection `{expected_code}` must not resolve package content"
    );
    error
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

fn assert_ok_evidence(view: &RealEvaluationView, expected: &ExpectedEvidenceMetrics) {
    assert_eq!(view.evidence_status, "ok");
    assert_eq!(view.evidence.offset_validity, 1.0);
    assert_eq!(view.evidence.hash_validity, Some(1.0));
    assert_evidence_matches(&view.evidence, expected);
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

fn evaluation_map(value: &EvaluationValue) -> &BTreeMap<String, EvaluationValue> {
    match value {
        EvaluationValue::Map(map) => map,
        other => panic!("expected evaluator map value, got {other:?}"),
    }
}

fn evaluation_map_string<'a>(value: &'a EvaluationValue, key: &str) -> &'a str {
    match evaluation_map(value).get(key) {
        Some(EvaluationValue::String(text)) => text.as_str(),
        Some(other) => panic!("expected string at `{key}`, got {other:?}"),
        None => panic!("missing evaluator map key `{key}`"),
    }
}

fn evaluation_map_integer(value: &EvaluationValue, key: &str) -> i64 {
    match evaluation_map(value).get(key) {
        Some(EvaluationValue::Integer(number)) => *number,
        Some(other) => panic!("expected integer at `{key}`, got {other:?}"),
        None => panic!("missing evaluator map key `{key}`"),
    }
}

fn assert_full_coverage_ledger(view: &RealEvaluationView, complete: bool) {
    let ledger = &view.coverage.ledger;
    for key in [
        "eligible_pairs",
        "candidate_pairs",
        "evaluated_pairs",
        "partial_pairs",
        "not_evaluated_pairs",
        "complete",
    ] {
        assert!(ledger.contains_key(key), "ledger is missing `{key}`");
    }
    let mut reason_sum = 0i64;
    for reason in CoverageReason::ALL {
        let key = format!("not_evaluated_reason_{}", reason.as_str());
        let count = *ledger
            .get(&key)
            .unwrap_or_else(|| panic!("ledger is missing reason key `{key}`"));
        assert!(count >= 0, "reason count `{key}` must be non-negative");
        reason_sum += count;
    }
    assert_eq!(
        reason_sum,
        *ledger
            .get("not_evaluated_pairs")
            .expect("not_evaluated_pairs"),
        "all closed not-evaluated reason counts must be preserved and sum to not_evaluated_pairs"
    );
    assert_eq!(
        ledger.get("complete"),
        Some(&if complete { 1 } else { 0 }),
        "coverage completeness must be preserved verbatim"
    );
    let eligible = *ledger.get("eligible_pairs").expect("eligible_pairs");
    let evaluated = *ledger.get("evaluated_pairs").expect("evaluated_pairs");
    let not_evaluated = *ledger
        .get("not_evaluated_pairs")
        .expect("not_evaluated_pairs");
    assert_eq!(
        eligible,
        evaluated + not_evaluated,
        "coverage ledger counts must remain internally consistent"
    );
}

fn assert_uncalibrated_precision_unavailable(view: &RealEvaluationView) {
    assert_ne!(view.precision_target.status, "ok");
    assert!(view.precision_target.reason.is_some());
    assert!(view.precision_target.recall_at_target_precision.is_none());
    assert!(view.precision_target.raw_score_threshold.is_none());
    assert!(view.precision_target.calibration_artifact_id.is_none());
    assert!(view.precision_target.calibration_artifact_sha256.is_none());
    for key in [
        "recall_at_fixed_precision",
        "recall_at_target_precision",
        "precision_at_target_precision",
    ] {
        if let Some(metric) = view.metrics.get(key) {
            assert!(
                metric.value.is_none(),
                "unavailable precision metric `{key}` must not fabricate a value"
            );
            assert_ne!(metric.status, "ok");
        }
    }
}

fn assert_no_scoreless_metric_fabrication(view: &RealEvaluationView) {
    assert_eq!(
        view.average_precision,
        RealMetricView::new(None, 0, "insufficient_data")
    );
    assert_uncalibrated_precision_unavailable(view);
    assert_eq!(
        evaluation_map_string(&view.calibration, "status"),
        "not_configured"
    );
}

#[test]
fn canonical_package_projection_preserves_identity_and_runs_real_evaluator() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, EXACT_DUPLICATE_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        false,
    );

    let decoded_full = decode_package_files(&fixture.full_package_files)
        .expect("canonical full package must decode and verify");
    assert_eq!(decoded_full.manifest.package_kind, PackageKind::Full);
    assert_eq!(
        decoded_full.manifest.schema_version,
        homework_datasets::PACKAGE_SCHEMA_VERSION
    );
    assert_eq!(decoded_full.split_proof.held_out_unit_kind, None);
    assert_eq!(decoded_full.split_proof.held_out_example_ids, None);
    assert!(
        decoded_full
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    );
    assert_eq!(
        fixture.decoded_package.manifest.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(
        fixture.decoded_package.manifest.schema_version,
        DEVELOPMENT_SUBSET_SCHEMA_VERSION
    );
    assert_eq!(fixture.decoded_package.split_proof.held_out_unit_kind, None);
    assert_eq!(fixture.decoded_package.split_proof.held_out_example_ids, None);
    assert!(
        fixture
            .decoded_package
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    assert_eq!(
        fixture
            .decoded_package
            .split_proof
            .source_package_sha256
            .as_deref(),
        Some(decoded_full.digests.package_sha256.as_str())
    );
    let expected_source_proof_sha256 =
        sha256_hex(&fixture.full_package_files["split_proof.json"]);
    assert_eq!(
        fixture
            .decoded_package
            .split_proof
            .source_split_proof_sha256
            .as_deref(),
        Some(expected_source_proof_sha256.as_str())
    );

    let full_text = |name: &str| -> &str {
        std::str::from_utf8(&fixture.full_package_files[name]).expect("canonical UTF-8 artifact")
    };
    let subset_text = |name: &str| -> &str {
        std::str::from_utf8(&fixture.package_files[name]).expect("canonical UTF-8 artifact")
    };
    let full_manifest = full_text("manifest.json");
    let subset_manifest = subset_text("manifest.json");
    assert!(full_manifest.contains("\"schema_version\":\"3\""));
    assert!(subset_manifest.contains("\"schema_version\":\"2\""));
    for manifest_text in [full_manifest, subset_manifest] {
        assert!(!manifest_text.contains("scope_id"));
        assert!(!manifest_text.contains("cross_cohort_authorized"));
    }
    for annotations_text in [full_text("annotations.json"), subset_text("annotations.json")] {
        for removed in [
            "\"adjudicator\":",
            "\"adjudicated_on\":",
            "\"resolving_adjudicator\":",
            "\"resolved_on\":",
        ] {
            assert!(
                !annotations_text.contains(removed),
                "annotations must not persist removed field `{removed}`"
            );
        }
    }
    let full_companion = full_text("companion_metadata.json");
    assert!(!full_companion.contains("generation_provenance"));
    assert!(full_companion.contains("\"leakage_units\":[]"));
    assert!(!subset_text("companion_metadata.json").contains("generation_provenance"));
    let full_proof = full_text("split_proof.json");
    let subset_proof = subset_text("split_proof.json");
    assert!(full_proof.contains("\"held_out_unit_kind\":null"));
    assert!(full_proof.contains("\"held_out_example_ids\":null"));
    assert!(subset_proof.contains("\"held_out_unit_kind\":null"));
    assert!(!subset_proof.contains("held_out_example_ids"));
    for removed in [
        "counts_by_split",
        "unit_assignments",
        "target_group_counts",
        "actual_group_counts",
        "target_example_counts",
        "group_count_deviations",
        "forced_constraints",
        "hard_negative_class_counts",
        "calibration_fit_component_ids",
        "calibration_check_component_ids",
        "blocked_or_unsupported_strata",
        "zero_crossing_verified",
        "near_duplicate_edges_crossing_splits",
        "synthetic_train_only_verified",
    ] {
        assert!(
            !full_proof.contains(removed),
            "full proof must not persist removed field `{removed}`"
        );
        assert!(
            !subset_proof.contains(removed),
            "subset proof must not persist removed field `{removed}`"
        );
    }

    let explicit = project_decoded_package(
        &fixture.package_files,
        &fixture.decoded_package,
        PackageProjectionMode::DevelopmentOnly,
    )
    .expect("decoded development package must project");
    let projection = fixture
        .bundle
        .package_projection
        .as_ref()
        .expect("package projection must carry linked provenance");
    let explicit_projection = explicit
        .bundle()
        .package_projection
        .as_ref()
        .expect("decoded package projection must carry linked provenance");
    assert_eq!(projection.projection_version, PACKAGE_PROJECTION_VERSION);
    assert_eq!(
        explicit_projection.projection_sha256,
        projection.projection_sha256
    );
    assert_eq!(projection.package_binding.package_id, DEVELOPMENT_SUBSET_ID);
    assert_eq!(
        projection.package_binding.package_version,
        DEVELOPMENT_SUBSET_VERSION
    );
    assert_eq!(
        projection.package_binding.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(
        projection.package_binding.package_sha256,
        fixture.decoded_package.digests.package_sha256
    );
    assert_eq!(
        projection.package_binding.split_proof_sha256,
        sha256_hex(
            fixture
                .decoded_package
                .split_proof
                .to_json_string()
                .as_bytes()
        )
    );
    assert_eq!(
        projection.package_binding.source_package_sha256,
        fixture.decoded_package.split_proof.source_package_sha256
    );
    assert_eq!(
        projection.package_binding.source_split_proof_sha256,
        fixture
            .decoded_package
            .split_proof
            .source_split_proof_sha256
    );
    assert_eq!(
        fixture.bundle.split_proof, fixture.decoded_package.split_proof,
        "original package proof must be preserved unchanged"
    );
    assert_eq!(
        fixture.bundle.exchange, fixture.decoded_package.exchange,
        "six-field exchange rows must be preserved unchanged"
    );
    fixture
        .bundle
        .verify_linked_projection()
        .expect("linked projection must verify");
    assert!(
        fixture.bundle.clone().seal().is_err(),
        "linked package projection must never be resealed"
    );

    let input = project(&fixture);
    assert_eq!(input.package_projection, Some(projection));
    let expected = expected_evidence_metrics(&input, &input.candidate_evaluated_ids);
    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("real package-based evaluator must succeed");
    assert_ok_evidence(&view, &expected);
    assert_full_coverage_ledger(&view, true);
    assert_eq!(view.coverage.mode, "exhaustive");
    assert_eq!(view.coverage.status, "exhaustive");
    let scoring = evaluation_map(&view.coverage.scoring_coverage);
    for key in [
        "eligible_examples",
        "evaluated_examples",
        "excluded_examples",
        "status",
    ] {
        assert!(
            scoring.contains_key(key),
            "scoring coverage missing `{key}`"
        );
    }
    assert_eq!(
        evaluation_map_string(&view.coverage.retrieval_coverage, "status"),
        "not_applicable"
    );
    assert_no_scoreless_metric_fabrication(&view);

    let provenance = &view.provenance;
    assert_eq!(
        provenance.get("evaluation_scope").map(String::as_str),
        Some("development_only")
    );
    assert_eq!(
        provenance.get("locked_test").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        provenance
            .get("package_projection_version")
            .map(String::as_str),
        Some(PACKAGE_PROJECTION_VERSION)
    );
    assert_eq!(
        provenance
            .get("package_projection_sha256")
            .map(String::as_str),
        Some(projection.projection_sha256.as_str())
    );
    assert_eq!(
        provenance.get("package_id").map(String::as_str),
        Some(DEVELOPMENT_SUBSET_ID)
    );
    assert_eq!(
        provenance.get("package_version").map(String::as_str),
        Some(DEVELOPMENT_SUBSET_VERSION)
    );
    assert_eq!(
        provenance.get("package_kind").map(String::as_str),
        Some("development_subset")
    );
    assert_eq!(
        provenance.get("package_sha256").map(String::as_str),
        Some(projection.package_binding.package_sha256.as_str())
    );
    assert_eq!(
        provenance.get("split_proof_sha256").map(String::as_str),
        Some(projection.package_binding.split_proof_sha256.as_str())
    );
    assert_eq!(
        provenance.get("source_package_sha256").map(String::as_str),
        projection.package_binding.source_package_sha256.as_deref()
    );
    assert_eq!(
        provenance
            .get("source_split_proof_sha256")
            .map(String::as_str),
        projection
            .package_binding
            .source_split_proof_sha256
            .as_deref()
    );
    assert_eq!(
        provenance
            .get("preserved_exchange_sha256")
            .map(String::as_str),
        Some(
            projection
                .package_binding
                .artifact_digests
                .exchange_sha256
                .as_str()
        )
    );
    assert_eq!(
        provenance
            .get("preserved_metadata_sha256")
            .map(String::as_str),
        Some(
            projection
                .package_binding
                .artifact_digests
                .metadata_sha256
                .as_str()
        )
    );
    assert_eq!(
        provenance
            .get("preserved_adjudication_sha256")
            .map(String::as_str),
        Some(
            projection
                .package_binding
                .artifact_digests
                .adjudication_sha256
                .as_str()
        )
    );
    assert_eq!(
        provenance
            .get("preserved_content_manifest_sha256")
            .map(String::as_str),
        Some(
            projection
                .package_binding
                .artifact_digests
                .content_manifest_sha256
                .as_str()
        )
    );
    assert_eq!(
        provenance.get("coverage_complete").map(String::as_str),
        Some("true")
    );
}

#[test]
fn development_subset_retains_conflict_history_and_core_evaluates_final_decisions_only() {
    const CONFLICT_GROUP: &str = "group-retained-conflict-history";
    const PRIOR_CALIBRATION: &str = "syn2-adj-history-calibration";
    const PRIOR_PAIR_LEFT: &str = "syn2-adj-history-pair-left";
    const PRIOR_PAIR_RIGHT: &str = "syn2-adj-history-pair-right";

    let fixture = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
        |parts| {
            let final_annotation_id = parts
                .companion
                .get(REVERSED_PAIR_EXAMPLE)
                .expect("selected fixture example has companion metadata")
                .adjudication_id
                .clone();
            let final_annotation = {
                let annotation = parts
                    .annotations
                    .get_mut(&final_annotation_id)
                    .expect("selected fixture example has an adjudication");
                annotation.group_id = Some(CONFLICT_GROUP.to_owned());
                annotation.clone()
            };
            let left_span = final_annotation
                .supporting_spans
                .iter()
                .find(|span| span.side == ExchangeSide::Left)
                .expect("final adjudication has a left gold span")
                .clone();
            let right_span = final_annotation
                .supporting_spans
                .iter()
                .find(|span| span.side == ExchangeSide::Right)
                .expect("final adjudication has a right gold span")
                .clone();
            parts.annotations.insert(
                PRIOR_PAIR_LEFT.to_owned(),
                historical_annotation_record(
                    &final_annotation,
                    PRIOR_PAIR_LEFT,
                    DatasetLabel::UnrelatedNegative,
                    Some(CONFLICT_GROUP),
                    vec![left_span],
                ),
            );
            parts.annotations.insert(
                PRIOR_PAIR_RIGHT.to_owned(),
                historical_annotation_record(
                    &final_annotation,
                    PRIOR_PAIR_RIGHT,
                    DatasetLabel::SharedSourceNegative,
                    Some(CONFLICT_GROUP),
                    vec![right_span],
                ),
            );

            let calibration_example_id = parts
                .exchange
                .examples
                .iter()
                .find(|row| row.split == Split::Calibration)
                .expect("canonical package fixture has a calibration row")
                .example_id
                .clone();
            let calibration_annotation_id = parts
                .companion
                .get(&calibration_example_id)
                .expect("calibration row has companion metadata")
                .adjudication_id
                .clone();
            let calibration_annotation = parts
                .annotations
                .get(&calibration_annotation_id)
                .expect("calibration row has an adjudication")
                .clone();
            parts.annotations.insert(
                PRIOR_CALIBRATION.to_owned(),
                historical_annotation_record(
                    &calibration_annotation,
                    PRIOR_CALIBRATION,
                    DatasetLabel::PermittedCollaborationNegative,
                    Some(CONFLICT_GROUP),
                    calibration_annotation.supporting_spans.clone(),
                ),
            );

            let mut prior_adjudication_ids = vec![
                PRIOR_CALIBRATION.to_owned(),
                PRIOR_PAIR_LEFT.to_owned(),
                PRIOR_PAIR_RIGHT.to_owned(),
            ];
            prior_adjudication_ids.sort();
            parts.conflict_resolutions.push(ConflictResolutionRecord {
                conflict_key: format!("group:{CONFLICT_GROUP}"),
                prior_adjudication_ids,
                resolved_adjudication_id: final_annotation_id,
                resolved_label: final_annotation.label,
                definition_version: final_annotation.definition_version.clone(),
                rationale: final_annotation.rationale.clone(),
            });
        },
    );

    let decoded_full = decode_package_files(&fixture.full_package_files)
        .expect("canonical full package with conflict history must decode");
    assert_eq!(decoded_full.manifest.package_kind, PackageKind::Full);
    assert_eq!(decoded_full.conflict_resolutions.len(), 1);
    assert_eq!(
        decoded_full.conflict_resolutions[0].conflict_key,
        format!("group:{CONFLICT_GROUP}")
    );

    let decoded_subset = &fixture.decoded_package;
    assert_eq!(
        decoded_subset.manifest.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(decoded_subset.conflict_resolutions.len(), 1);
    let retained_resolution = &decoded_subset.conflict_resolutions[0];
    assert_eq!(
        retained_resolution.conflict_key,
        format!("group:{CONFLICT_GROUP}")
    );
    assert_eq!(
        retained_resolution.prior_adjudication_ids,
        vec![
            PRIOR_CALIBRATION.to_owned(),
            PRIOR_PAIR_LEFT.to_owned(),
            PRIOR_PAIR_RIGHT.to_owned(),
        ]
    );

    let final_adjudication_id = decoded_subset
        .companion
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("selected example retained in subset companion")
        .adjudication_id
        .clone();
    assert_eq!(
        retained_resolution.resolved_adjudication_id,
        final_adjudication_id
    );
    assert_eq!(
        retained_resolution.resolved_label,
        DatasetLabel::CopyingPositive
    );
    let final_annotation = decoded_subset
        .annotations
        .get(&final_adjudication_id)
        .expect("final adjudication retained in subset annotations")
        .clone();
    assert_eq!(final_annotation.label, DatasetLabel::CopyingPositive);
    assert_eq!(final_annotation.group_id.as_deref(), Some(CONFLICT_GROUP));
    assert_eq!(final_annotation.supporting_spans.len(), 2);
    assert_eq!(
        retained_resolution.definition_version,
        final_annotation.definition_version
    );
    assert_eq!(retained_resolution.rationale, final_annotation.rationale);

    let final_left_span = final_annotation
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Left)
        .expect("final annotation has a left gold span")
        .clone();
    let final_right_span = final_annotation
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Right)
        .expect("final annotation has a right gold span")
        .clone();
    let left_prior = decoded_subset
        .annotations
        .get(PRIOR_PAIR_LEFT)
        .expect("left conflicting pair prior must be retained in subset history");
    assert_eq!(left_prior.label, DatasetLabel::UnrelatedNegative);
    assert_eq!(left_prior.group_id.as_deref(), Some(CONFLICT_GROUP));
    assert_eq!(left_prior.supporting_spans, vec![final_left_span]);
    let right_prior = decoded_subset
        .annotations
        .get(PRIOR_PAIR_RIGHT)
        .expect("right conflicting pair prior must be retained in subset history");
    assert_eq!(right_prior.label, DatasetLabel::SharedSourceNegative);
    assert_eq!(right_prior.group_id.as_deref(), Some(CONFLICT_GROUP));
    assert_eq!(right_prior.supporting_spans, vec![final_right_span]);

    let calibration_annotation_id = decoded_subset
        .exchange
        .examples
        .iter()
        .find(|row| row.split == Split::Calibration)
        .and_then(|row| decoded_subset.companion.get(&row.example_id))
        .expect("calibration example retained in subset companion")
        .adjudication_id
        .clone();
    let calibration_annotation = decoded_subset
        .annotations
        .get(&calibration_annotation_id)
        .expect("calibration adjudication retained in subset annotations");
    let calibration_prior = decoded_subset
        .annotations
        .get(PRIOR_CALIBRATION)
        .expect("calibration conflicting prior must be retained in subset history");
    assert_eq!(
        calibration_prior.label,
        DatasetLabel::PermittedCollaborationNegative
    );
    assert_eq!(calibration_prior.group_id.as_deref(), Some(CONFLICT_GROUP));
    assert_eq!(calibration_prior.left_id, calibration_annotation.left_id);
    assert_eq!(calibration_prior.right_id, calibration_annotation.right_id);
    assert_eq!(
        calibration_prior.supporting_spans,
        calibration_annotation.supporting_spans
    );

    let full_test_rows: Vec<_> = decoded_full
        .exchange
        .examples
        .iter()
        .filter(|row| row.split == Split::Test)
        .collect();
    assert!(!full_test_rows.is_empty());
    let subset_example_ids: BTreeSet<&str> = decoded_subset
        .exchange
        .examples
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    let subset_submission_ids: BTreeSet<&str> = decoded_subset
        .manifest
        .submissions
        .iter()
        .map(|submission| submission.submission_id.as_str())
        .collect();
    for test_row in full_test_rows.iter().copied() {
        assert!(!subset_example_ids.contains(test_row.example_id.as_str()));
        assert!(!decoded_subset.companion.contains_key(&test_row.example_id));
        let test_adjudication_id = &decoded_full
            .companion
            .get(&test_row.example_id)
            .expect("test row has companion metadata")
            .adjudication_id;
        assert!(!decoded_subset.annotations.contains_key(test_adjudication_id));
        assert!(!subset_submission_ids.contains(test_row.left_id.as_str()));
        assert!(!subset_submission_ids.contains(test_row.right_id.as_str()));
    }
    assert!(decoded_subset.content_manifest.entries.iter().all(|entry| {
        !full_test_rows
            .iter()
            .any(|row| row.example_id.as_str() == entry.example_id.as_str())
    }));
    assert_eq!(
        decoded_subset.manifest.schema_version,
        DEVELOPMENT_SUBSET_SCHEMA_VERSION
    );
    assert_eq!(
        decoded_subset.split_proof.held_out_example_ids,
        None
    );
    assert_eq!(decoded_subset.split_proof.held_out_unit_kind, None);
    let subset_proof_text = std::str::from_utf8(&fixture.package_files["split_proof.json"])
        .expect("canonical subset proof UTF-8");
    assert!(!subset_proof_text.contains("held_out_example_ids"));
    assert!(!subset_proof_text.contains("unit_assignments"));
    assert!(!subset_proof_text.contains("counts_by_split"));
    let subset_annotations_text =
        std::str::from_utf8(&fixture.package_files["annotations.json"]).expect("annotations UTF-8");
    assert!(!subset_annotations_text.contains("\"adjudicator\":"));
    assert!(!subset_annotations_text.contains("\"adjudicated_on\":"));
    assert!(!subset_annotations_text.contains("\"resolving_adjudicator\":"));
    assert!(!subset_annotations_text.contains("\"resolved_on\":"));

    let bundle = &fixture.bundle;
    let projected_final = bundle
        .adjudications
        .get(&final_adjudication_id)
        .expect("projected bundle carries the final adjudication");
    assert_eq!(
        projected_final.supporting_spans,
        final_annotation.supporting_spans
    );
    assert_eq!(projected_final.group_id.as_deref(), Some(CONFLICT_GROUP));
    for prior_id in [PRIOR_PAIR_LEFT, PRIOR_PAIR_RIGHT, PRIOR_CALIBRATION] {
        assert!(
            !bundle.adjudications.contains_key(prior_id),
            "historical prior `{prior_id}` must not be projected as an active decision"
        );
    }
    assert_eq!(
        bundle.metadata[REVERSED_PAIR_EXAMPLE].adjudication_id,
        final_adjudication_id
    );
    assert_eq!(
        bundle
            .exchange
            .examples
            .iter()
            .find(|row| row.example_id.as_str() == REVERSED_PAIR_EXAMPLE)
            .expect("selected example retained in bundle exchange")
            .label,
        DatasetLabel::CopyingPositive
    );
    let projection = bundle
        .package_projection
        .as_ref()
        .expect("development package projection carries linked provenance");
    assert_eq!(
        projection.package_binding.artifact_digests.adjudication_sha256,
        decoded_subset.split_proof.adjudication_sha256,
        "package binding must retain the historical annotations digest"
    );

    let input = project(&fixture);
    assert_eq!(input.examples.len(), 1);
    assert_eq!(input.examples[0].example_id, REVERSED_PAIR_EXAMPLE);
    assert_eq!(input.examples[0].label, DatasetLabel::CopyingPositive);
    let gold = input
        .gold_spans
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("final gold spans projected for the selected example");
    assert_eq!(gold.len(), final_annotation.supporting_spans.len());
    for (projected_span, expected_span) in gold.iter().zip(&final_annotation.supporting_spans) {
        assert_eq!(projected_span.side, expected_span.side);
        assert_eq!(projected_span.file_id, expected_span.file_id);
        assert_eq!(
            projected_span.content_sha256,
            expected_span.content_sha256
        );
        assert_eq!(projected_span.start_byte, expected_span.start_byte);
        assert_eq!(projected_span.end_byte, expected_span.end_byte);
    }
    let expected = expected_evidence_metrics(&input, &input.candidate_evaluated_ids);
    assert_eq!(
        expected.gold_spans,
        final_annotation.supporting_spans.len(),
        "only the final adjudication gold spans are evaluated, not retained history"
    );
    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("real evaluator must succeed with retained conflict history");
    assert_ok_evidence(&view, &expected);
    assert_full_coverage_ledger(&view, true);
    assert_no_scoreless_metric_fabrication(&view);
    assert_eq!(
        view.provenance
            .get("preserved_adjudication_sha256")
            .map(String::as_str),
        Some(decoded_subset.split_proof.adjudication_sha256.as_str())
    );
    assert_eq!(
        view.provenance.get("package_kind").map(String::as_str),
        Some("development_subset")
    );
}

#[test]
fn development_subset_fails_closed_when_conflict_history_requires_withheld_test_adjudication() {
    const CONFLICT_GROUP: &str = "group-withheld-test-history";
    const PRIOR_WITHHELD_LEFT: &str = "syn2-adj-history-withheld-left";
    const PRIOR_WITHHELD_RIGHT: &str = "syn2-adj-history-withheld-right";
    let synthetic = SyntheticFixture::load();
    let mut parts = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    let final_annotation_id = parts
        .companion
        .get(REVERSED_PAIR_EXAMPLE)
        .expect("train example has companion metadata")
        .adjudication_id
        .clone();
    let final_annotation = {
        let annotation = parts
            .annotations
            .get_mut(&final_annotation_id)
            .expect("train example has an adjudication");
        annotation.group_id = Some(CONFLICT_GROUP.to_owned());
        annotation.clone()
    };
    let test_annotation_id = parts
        .companion
        .get(CODE_PAIR_EXAMPLE)
        .expect("test example has companion metadata")
        .adjudication_id
        .clone();
    let test_annotation = parts
        .annotations
        .get(&test_annotation_id)
        .expect("test example has an adjudication")
        .clone();
    assert_eq!(
        test_annotation.label,
        DatasetLabel::CopyingPositive,
        "withheld test prior must use the fixture's test-row label"
    );
    parts.annotations.insert(
        PRIOR_WITHHELD_LEFT.to_owned(),
        historical_annotation_record(
            &test_annotation,
            PRIOR_WITHHELD_LEFT,
            DatasetLabel::UnrelatedNegative,
            Some(CONFLICT_GROUP),
            test_annotation.supporting_spans.clone(),
        ),
    );
    parts.annotations.insert(
        PRIOR_WITHHELD_RIGHT.to_owned(),
        historical_annotation_record(
            &test_annotation,
            PRIOR_WITHHELD_RIGHT,
            DatasetLabel::SharedSourceNegative,
            Some(CONFLICT_GROUP),
            test_annotation.supporting_spans.clone(),
        ),
    );
    let mut prior_adjudication_ids = vec![
        PRIOR_WITHHELD_LEFT.to_owned(),
        PRIOR_WITHHELD_RIGHT.to_owned(),
    ];
    prior_adjudication_ids.sort();
    parts.conflict_resolutions.push(ConflictResolutionRecord {
        conflict_key: format!("group:{CONFLICT_GROUP}"),
        prior_adjudication_ids,
        resolved_adjudication_id: final_annotation_id.clone(),
        resolved_label: final_annotation.label,
        definition_version: final_annotation.definition_version.clone(),
        rationale: final_annotation.rationale.clone(),
    });

    let full_files = build_package_parts(&parts)
        .expect("full package with withheld test conflict history must seal and decode");
    let decoded_full = decode_package_files(&full_files)
        .expect("full package with withheld test conflict history must decode");
    assert!(
        decoded_full.exchange.examples.iter().any(|row| {
            row.example_id.as_str() == CODE_PAIR_EXAMPLE && row.split == Split::Test
        }),
        "full package must contain the withheld test row"
    );
    assert_eq!(decoded_full.conflict_resolutions.len(), 1);
    assert!(
        decoded_full
            .annotations
            .contains_key(PRIOR_WITHHELD_LEFT),
        "withheld test adjudication is required history in the full package"
    );
    assert!(
        decoded_full
            .annotations
            .contains_key(PRIOR_WITHHELD_RIGHT),
        "withheld test adjudication is required history in the full package"
    );

    let error = build_development_subset_files(
        &full_files,
        DEVELOPMENT_SUBSET_ID,
        DEVELOPMENT_SUBSET_VERSION,
    )
    .expect_err("subset export must fail closed when history requires withheld test data");
    assert_eq!(
        error,
        DatasetError::InvalidInput("conflict_history_requires_excluded_adjudication")
    );
    let rendered = format!("{error:?}");
    assert_eq!(
        rendered,
        "InvalidInput(\"conflict_history_requires_excluded_adjudication\")",
        "failure must carry the exact typed reason"
    );
    let test_example = synthetic.example(CODE_PAIR_EXAMPLE);
    let withheld_values = [
        test_annotation_id.as_str(),
        PRIOR_WITHHELD_LEFT,
        PRIOR_WITHHELD_RIGHT,
        test_example.left_id.as_str(),
        test_example.right_id.as_str(),
    ];
    for withheld in withheld_values {
        assert!(
            !rendered.contains(withheld),
            "typed failure must not leak withheld test identifier `{withheld}`"
        );
    }
    for file in test_example
        .left_files
        .iter()
        .chain(test_example.right_files.iter())
    {
        for withheld in [&file.file_id, &file.package_path, &file.content_sha256] {
            assert!(
                !rendered.contains(withheld.as_str()),
                "typed failure must not leak withheld test data `{withheld}`"
            );
        }
    }
}

#[test]
fn development_package_isolation_rejects_test_rows_before_resolver() {
    let synthetic = SyntheticFixture::load();
    let package = canonical_package_fixture(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    let full_files = &package.full_files;
    let subset_files = &package.subset_files;
    assert!(
        package
            .decoded_full
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    );

    let included = project_package_files(full_files)
        .expect("included-splits projection must preserve a valid full package");
    assert!(
        included
            .bundle()
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    );
    assert_eq!(
        included
            .bundle()
            .package_projection
            .as_ref()
            .expect("included projection provenance")
            .package_binding
            .package_kind,
        PackageKind::Full
    );
    included
        .bundle()
        .verify_linked_projection()
        .expect("full linked projection must verify");

    assert!(
        project_development_package_files(full_files).is_err(),
        "development-only projection must reject full packages and test rows"
    );
    assert!(
        project_decoded_package(
            full_files,
            &package.decoded_full,
            PackageProjectionMode::DevelopmentOnly
        )
        .is_err(),
        "decoded development-only projection must reject full packages and test rows"
    );
    let development = project_development_package_files(subset_files)
        .expect("development_subset package must project in development-only mode");
    assert!(
        development
            .bundle()
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );

    let (prepared, manifest) = build_prepared(
        &synthetic,
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );

    let mut included = included;
    expect_package_preflight_error(
        &prepared,
        &manifest,
        &mut included,
        Split::Train,
        "evaluation_full_package_rejected",
    );

    let mut development = development;
    expect_package_preflight_error(
        &prepared,
        &manifest,
        &mut development,
        Split::Test,
        "evaluation_test_split_rejected",
    );

    let content_path = subset_files
        .keys()
        .find(|path| path.starts_with("content/"))
        .expect("canonical package contains content files")
        .clone();
    let mut tampered = subset_files.clone();
    tampered
        .get_mut(&content_path)
        .expect("content file exists")
        .push(b'x');
    assert!(
        decode_package_files(&tampered).is_err(),
        "tampered canonical package content must fail package digest verification"
    );
    assert!(
        project_development_package_files(&tampered).is_err(),
        "tampered canonical package must never project"
    );
}

#[test]
fn preflight_rejections_do_not_call_resolver() {
    let synthetic = SyntheticFixture::load();
    let base = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let eligible = all_eligible_pair_ids(&base.prepared);

    let assignment_mismatch = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
        |parts| {
            parts.manifest.scope.assignment_id = "assignment-other".to_owned();
            for submission in &mut parts.manifest.submissions {
                submission.assignment_id = "assignment-other".to_owned();
            }
        },
    );
    let mut resolver = CountingResolver::new(
        fresh_package_projection(&assignment_mismatch)
            .into_parts()
            .1,
    );
    expect_preflight_projection_error(
        &assignment_mismatch.prepared,
        &assignment_mismatch.output,
        &assignment_mismatch.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_scope_mismatch",
    );

    let cohort_mismatch = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
        |parts| {
            parts.manifest.scope.cohort_ids = vec!["cohort-2".to_owned()];
            for submission in &mut parts.manifest.submissions {
                submission.cohort_id = "cohort-2".to_owned();
            }
            for entry in &mut parts.content_manifest.entries {
                entry.cohort_id = "cohort-2".to_owned();
            }
        },
    );
    let mut resolver =
        CountingResolver::new(fresh_package_projection(&cohort_mismatch).into_parts().1);
    expect_preflight_projection_error(
        &cohort_mismatch.prepared,
        &cohort_mismatch.output,
        &cohort_mismatch.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_scope_mismatch",
    );

    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &base.bundle,
        &mut resolver,
        Split::Calibration,
        None,
        "evaluation_off_split_submission",
    );

    let unassigned_package =
        canonical_package_fixture(&synthetic, &[(CODE_PAIR_EXAMPLE, Split::Train)], &[]);
    let unassigned_projected = project_development_package_files(&unassigned_package.subset_files)
        .expect("unassigned package must project");
    let (unassigned_bundle, unassigned_resolver) = unassigned_projected.into_parts();
    let mut resolver = CountingResolver::new(unassigned_resolver);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &unassigned_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_unassigned_submission",
    );

    let off_split_package = canonical_package_fixture(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Calibration),
        ],
        &[],
    );
    let off_split_projected = project_development_package_files(&off_split_package.subset_files)
        .expect("mixed train/calibration package must project");
    let (off_split_prepared, off_split_manifest) = build_prepared(
        &synthetic,
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    let off_split_output = run_lexical(&off_split_prepared, &off_split_manifest);
    let (off_split_bundle, off_split_resolver) = off_split_projected.into_parts();
    let mut resolver = CountingResolver::new(off_split_resolver);
    expect_preflight_projection_error(
        &off_split_prepared,
        &off_split_output,
        &off_split_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_off_split_submission",
    );
    let mut off_split_projected =
        project_development_package_files(&off_split_package.subset_files)
            .expect("mixed train/calibration package must project again");
    expect_package_preflight_error(
        &off_split_prepared,
        &off_split_manifest,
        &mut off_split_projected,
        Split::Train,
        "evaluation_off_split_submission",
    );

    let mut bad_reference = reference_for(&base.prepared, "synthetic-reference");
    bad_reference.input_snapshot_sha256 = sha256_hex(b"mismatched snapshot");
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &base.bundle,
        &mut resolver,
        Split::Train,
        Some(&bad_reference),
        "evaluation_reference_mismatch",
    );

    let mut unknown_pair_reference =
        ExhaustiveRecallReference::for_prepared(&base.prepared, Vec::new(), "synthetic-unknown");
    unknown_pair_reference
        .reference_pair_ids
        .push("pair-outside-prepared-run".to_owned());
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &base.bundle,
        &mut resolver,
        Split::Train,
        Some(&unknown_pair_reference),
        "evaluation_reference_mismatch",
    );

    let mut duplicate_ids = eligible.clone();
    duplicate_ids.push(eligible[0].clone());
    let duplicate_reference = ExhaustiveRecallReference::for_prepared(
        &base.prepared,
        duplicate_ids,
        "synthetic-duplicate-reference",
    );
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &base.bundle,
        &mut resolver,
        Split::Train,
        Some(&duplicate_reference),
        "evaluation_reference_mismatch",
    );

    let mut changed_submissions = submissions_for(&synthetic, &[REVERSED_PAIR_EXAMPLE]);
    let changed_file = changed_submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "syn2-sub-001")
        .expect("left submission exists")
        .files
        .iter_mut()
        .find(|file| file.file_id == "syn2-file-001")
        .expect("left file exists");
    let changed_bytes = b"synthetic changed preparation content";
    changed_file.content_base64 = encode(changed_bytes);
    changed_file.content_sha256 = sha256_hex(changed_bytes);
    let (changed_prepared, changed_manifest) = prepare_fixture_run(changed_submissions, |_| {});
    let changed_output = run_lexical(&changed_prepared, &changed_manifest);
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &changed_prepared,
        &changed_output,
        &base.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_content_manifest_mismatch",
    );

    let mut renamed_submissions = submissions_for(&synthetic, &[REVERSED_PAIR_EXAMPLE]);
    let renamed_file = renamed_submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "syn2-sub-001")
        .expect("left submission exists")
        .files
        .iter_mut()
        .find(|file| file.file_id == "syn2-file-001")
        .expect("left file exists");
    renamed_file.file_id = "syn2-file-999".to_owned();
    let (renamed_prepared, renamed_manifest) = prepare_fixture_run(renamed_submissions, |_| {});
    let renamed_output = run_lexical(&renamed_prepared, &renamed_manifest);
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &renamed_prepared,
        &renamed_output,
        &base.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_content_manifest_mismatch",
    );

    let mut duplicate_bundle = base.bundle.clone();
    let duplicate_row = duplicate_bundle.exchange.examples[0].clone();
    duplicate_bundle.exchange.examples.push(duplicate_row);
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &duplicate_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );

    let mut metadata_bundle = base.bundle.clone();
    metadata_bundle.metadata.remove(REVERSED_PAIR_EXAMPLE);
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &metadata_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );

    let mut scope_bundle = base.bundle.clone();
    scope_bundle.scope.assignment_id = "assignment-other".to_owned();
    let mut resolver = CountingResolver::new(fresh_package_projection(&base).into_parts().1);
    expect_preflight_projection_error(
        &base.prepared,
        &base.output,
        &scope_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );
}

#[test]
fn projection_rejects_output_hash_offset_and_resolver_mismatches() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let other_digest = sha256_hex(b"synthetic mismatched snapshot");

    let mut output = fixture.output.clone();
    output.handoff.input_snapshot_sha256 = other_digest.clone();
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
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
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );

    let mut output = fixture.output.clone();
    output.handoff.manifest.versions.input_snapshot_sha256 = other_digest;
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );

    let mut output = fixture.output.clone();
    output.handoff.scope.assignment_id = "assignment-other".to_owned();
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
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
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_handoff_inconsistent",
    );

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
    expect_projection_error_for(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut tampered,
        Split::Train,
        None,
        "evaluation_resolver_rejected",
    );

    // The development adapter rejects selecting the locked test split at
    // preflight, before any content resolution.
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_preflight_projection_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Test,
        None,
        "evaluation_test_split_rejected",
    );

    let synthetic = SyntheticFixture::load();
    let example = synthetic.example(MULTIBYTE_EXAMPLE);
    let left_file = &example.left_files[0];
    let text = std::str::from_utf8(&left_file.bytes).expect("fixture content is valid UTF-8");
    let adjudication_id = example.adjudication_id.clone();
    let left_file_id = left_file.file_id.clone();
    let left_span = example
        .adjudication
        .supporting_spans
        .iter()
        .find(|span| span.side == ExchangeSide::Left && span.file_id == left_file_id)
        .expect("multibyte left gold span");
    let start = left_span.start_byte as usize;
    let end = left_span.end_byte as usize;
    let interior = (start..end)
        .find(|&index| !text.is_char_boundary(index))
        .expect("fixture gold span contains a multibyte character");
    for mutate_end in [false, true] {
        let annotation_id = adjudication_id.clone();
        let file_id = left_file_id.clone();
        let multibyte = evaluation_fixture_with(
            &[MULTIBYTE_EXAMPLE],
            &[],
            &FixtureRunOptions::exhaustive(),
            false,
            move |parts| {
                let annotation = parts
                    .annotations
                    .get_mut(&annotation_id)
                    .expect("multibyte adjudication exists");
                let span = annotation
                    .supporting_spans
                    .iter_mut()
                    .find(|span| span.side == ExchangeSide::Left && span.file_id == file_id)
                    .expect("multibyte left span exists");
                if mutate_end {
                    span.end_byte = interior as u64;
                } else {
                    span.start_byte = interior as u64;
                }
            },
        );
        let mut projected = fresh_package_projection(&multibyte);
        let error = match EvaluationInput::new(
            &multibyte.prepared,
            &multibyte.output,
            &multibyte.bundle,
            Split::Train,
            projected.resolver_mut(),
            None,
        ) {
            Ok(_) => panic!("interior UTF-8 offset must be rejected"),
            Err(error) => error,
        };
        assert_typed_error(&error, "evaluation_span_utf8_boundary");
        assert!(error.message.contains("UTF-8"));
        assert!(
            !projected.resolver().access_log().is_empty(),
            "UTF-8 boundary validation needs resolved content after preflight"
        );
    }

    let out_of_bounds_id = adjudication_id.clone();
    let out_of_bounds_file = left_file_id.clone();
    let left_length = left_file.byte_length;
    let mut parts = package_build_parts(&synthetic, &[(MULTIBYTE_EXAMPLE, Split::Train)], &[]);
    let annotation = parts
        .annotations
        .get_mut(&out_of_bounds_id)
        .expect("multibyte adjudication exists");
    let span = annotation
        .supporting_spans
        .iter_mut()
        .find(|span| span.side == ExchangeSide::Left && span.file_id == out_of_bounds_file)
        .expect("multibyte left span exists");
    span.end_byte = left_length + 1;
    let error = build_package_parts(&parts)
        .expect_err("gold span beyond file length must fail canonical package validation");
    assert_eq!(error, DatasetError::InvalidInput("gold_span_out_of_bounds"));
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

    let empty_reference = ExhaustiveRecallReference::for_prepared(
        &unknown.prepared,
        Vec::new(),
        "synthetic-empty-reference",
    );
    let empty_output =
        run_lexical_with_reference(&unknown.prepared, &unknown.manifest, &empty_reference);
    let empty_input = project_fixture_with(&unknown, &empty_output, Some(&empty_reference))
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

    let partial_view = evaluate_fixture_real(&partial, Split::Train)
        .expect("real evaluator must preserve partial pair status");
    assert_full_coverage_ledger(&partial_view, false);
    assert_eq!(partial_view.coverage.ledger.get("partial_pairs"), Some(&1));
    assert_eq!(
        partial_view.coverage.ledger.get("not_evaluated_pairs"),
        Some(&0)
    );
    assert_no_scoreless_metric_fabrication(&partial_view);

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

    let exact = project_fixture_with(&fixture, &output, Some(&first))
        .expect("exact bound reference projects");
    assert_eq!(exact.recall_reference_binding, Some(binding));
    assert_eq!(exact.exhaustive_reference_pair_count, Some(3));
    assert_eq!(exact.exhaustive_reference_complete, Some(false));
    assert_eq!(
        exact.exhaustive_reference_mapped_pair_count.unwrap()
            + exact.exhaustive_reference_unmapped_pair_count.unwrap(),
        3
    );

    let mut reversed_ids = first_ids.clone();
    reversed_ids.reverse();
    let reordered = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        reversed_ids,
        "synthetic-reference-drift",
    );
    let reordered_input = project_fixture_with(&fixture, &output, Some(&reordered))
        .expect("same canonical reference set in different caller order projects");
    assert_eq!(reordered_input.recall_reference_binding, Some(binding));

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
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&replacement),
        "evaluation_reference_mismatch",
    );

    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_reference_mismatch",
    );

    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&first),
        "evaluation_reference_mismatch",
    );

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

    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_preflight_projection_error(
        &fixture.prepared,
        &fixture.output,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        Some(&duplicate),
        "evaluation_reference_mismatch",
    );

    let mut drifted = output.clone();
    drifted
        .handoff
        .recall_reference_binding
        .as_mut()
        .expect("bound output has a frozen recall reference")
        .pair_ids
        .pop();
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_projection_error_for(
        &fixture.prepared,
        &drifted,
        &fixture.bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_reference_mismatch",
    );

    let mut duplicate_bundle = fixture.bundle.clone();
    let duplicate_row = duplicate_bundle.exchange.examples[0].clone();
    duplicate_bundle.exchange.examples.push(duplicate_row);
    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_preflight_projection_error(
        &fixture.prepared,
        &fixture.output,
        &duplicate_bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_bundle_invalid",
    );
}

#[test]
fn split_contamination_rejects_off_split_and_test_submissions_before_resolver() {
    let synthetic = SyntheticFixture::load();
    let mixed_package = canonical_package_fixture(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Calibration),
        ],
        &[],
    );
    let projected = project_development_package_files(&mixed_package.subset_files)
        .expect("train/calibration development package must project");
    let bundle = projected.into_parts().0;

    let (train_prepared, train_manifest) = build_prepared(
        &synthetic,
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    verify_evaluation_preflight(&train_prepared, &bundle, Split::Train, None)
        .expect("selected split without off-split submissions is isolated");
    let train_output = run_lexical(&train_prepared, &train_manifest);
    let mut resolver = CountingResolver::new(
        project_development_package_files(&mixed_package.subset_files)
            .expect("fresh mixed package projection")
            .into_parts()
            .1,
    );
    EvaluationInput::new(
        &train_prepared,
        &train_output,
        &bundle,
        Split::Train,
        &mut resolver,
        None,
    )
    .expect("isolated selected split projects");

    let (contaminated_prepared, contaminated_manifest) = build_prepared(
        &synthetic,
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
    );
    let preflight =
        verify_evaluation_preflight(&contaminated_prepared, &bundle, Split::Train, None)
            .expect_err("prepared population with off-split submissions must be rejected");
    assert_typed_error(&preflight, "evaluation_off_split_submission");

    let contaminated_output = run_lexical(&contaminated_prepared, &contaminated_manifest);
    let mut resolver = CountingResolver::new(
        project_development_package_files(&mixed_package.subset_files)
            .expect("fresh mixed package projection")
            .into_parts()
            .1,
    );
    expect_preflight_projection_error(
        &contaminated_prepared,
        &contaminated_output,
        &bundle,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_off_split_submission",
    );

    let test_package = canonical_package_fixture(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    let mut included = project_package_files(&test_package.full_files)
        .expect("included-splits projection preserves test rows");
    expect_package_preflight_error(
        &train_prepared,
        &train_manifest,
        &mut included,
        Split::Train,
        "evaluation_full_package_rejected",
    );

    let mut development = project_development_package_files(&test_package.subset_files)
        .expect("development subset omits test rows");
    expect_package_preflight_error(
        &train_prepared,
        &train_manifest,
        &mut development,
        Split::Test,
        "evaluation_test_split_rejected",
    );
    let mut development = project_development_package_files(&test_package.subset_files)
        .expect("fresh development subset projection");
    expect_package_preflight_error(
        &train_prepared,
        &train_manifest,
        &mut development,
        Split::Calibration,
        "evaluation_off_split_submission",
    );

    let bundle_with_test = build_bundle_with_splits(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    assert!(
        bundle_with_test
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    );
    let mut resolver = CountingResolver::new(
        project_package_files(&test_package.full_files)
            .expect("fresh included package projection")
            .into_parts()
            .1,
    );
    expect_real_preflight_error(
        &train_prepared,
        &train_manifest,
        &bundle_with_test,
        &mut resolver,
        Split::Train,
        None,
        "evaluation_full_package_rejected",
    );
}

#[test]
fn real_evaluator_reports_asymmetric_swapped_file_evidence_counts_and_iou() {
    let synthetic = SyntheticFixture::load();
    let example = synthetic.example(REVERSED_PAIR_EXAMPLE);
    let adjudication_id = example.adjudication_id.clone();
    let right_file_bytes = synthetic.submissions["syn2-sub-002"].files[0].bytes.clone();
    let fixture = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[REVERSED_PAIR_EXAMPLE],
        &FixtureRunOptions::exhaustive(),
        true,
        move |parts| {
            let annotation = parts
                .annotations
                .get_mut(&adjudication_id)
                .expect("reversed adjudication exists");
            annotation
                .supporting_spans
                .retain(|span| span.side == ExchangeSide::Left);
            assert_eq!(annotation.supporting_spans.len(), 1);
            let span = &mut annotation.supporting_spans[0];
            assert_eq!(span.side, ExchangeSide::Left);
            assert_eq!(span.file_id, "syn2-file-002");
            let text = std::str::from_utf8(&right_file_bytes).expect("fixture content is UTF-8");
            let mut trimmed_end = span.end_byte - 48;
            while trimmed_end > span.start_byte && !text.is_char_boundary(trimmed_end as usize) {
                trimmed_end -= 1;
            }
            assert!(trimmed_end > span.start_byte);
            assert!(text.is_char_boundary(trimmed_end as usize));
            span.end_byte = trimmed_end;
        },
    );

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
fn real_evaluator_distinguishes_scoreless_retrieval_from_budget_omissions() {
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
    assert_full_coverage_ledger(&exhaustive_view, true);
    assert_eq!(
        evaluation_map_string(&exhaustive_view.coverage.retrieval_coverage, "status"),
        "not_applicable"
    );
    assert_eq!(exhaustive_view.coverage.mode, "exhaustive");
    assert_no_scoreless_metric_fabrication(&exhaustive_view);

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
    assert_full_coverage_ledger(&candidate_view, false);
    assert!(
        candidate_view
            .coverage
            .ledger
            .get("not_evaluated_reason_budget")
            .copied()
            .unwrap_or(0)
            > 0,
        "budget omissions must preserve their reason count"
    );
    assert_eq!(
        candidate_view.coverage.ledger.get("not_evaluated_pairs"),
        candidate_view
            .coverage
            .ledger
            .get("not_evaluated_reason_budget")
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
        None,
        2,
        "unknown",
    );
    assert_eq!(candidate_view.coverage.missed_positive_count, None);
    assert_eq!(candidate_view.coverage.missed_positive_ids, None);
    let retrieval = evaluation_map(&candidate_view.coverage.retrieval_coverage);
    assert_eq!(
        evaluation_map_integer(
            &candidate_view.coverage.retrieval_coverage,
            "reference_pairs"
        ),
        6
    );
    assert_eq!(
        evaluation_map_integer(
            &candidate_view.coverage.retrieval_coverage,
            "evaluated_reference_pairs"
        ),
        evaluated_pairs as i64
    );
    assert!(retrieval.contains_key("retrieved_examples"));
    assert_no_scoreless_metric_fabrication(&candidate_view);
}

#[test]
fn real_evaluator_preserves_true_zero_predictions_and_reason_counts() {
    let unrelated_example = "syn2-ex-013";
    let fixture = evaluation_fixture(
        &[unrelated_example],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let input = project(&fixture);
    assert!(input.candidate_evaluated_ids.contains(unrelated_example));
    assert!(
        input
            .predicted_spans
            .get(unrelated_example)
            .expect("evaluated predicted span key present")
            .is_empty()
    );
    assert!(
        !input
            .gold_spans
            .get(unrelated_example)
            .expect("gold span key present")
            .is_empty()
    );
    let expected = expected_evidence_metrics(&input, &input.candidate_evaluated_ids);
    assert_eq!(expected.predicted_spans, 0);
    assert_eq!(expected.span_recall, Some(0.0));
    assert_eq!(expected.span_precision, None);

    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("true-zero predictions must remain evaluable");
    assert_eq!(view.evidence_status, "ok");
    assert_eq!(view.evidence.predicted_spans, 0);
    assert_eq!(view.evidence.span_recall, Some(0.0));
    assert_eq!(
        view.evidence_excluded_missing_prediction_examples,
        Some(0),
        "an explicit empty prediction is not a missing-output exclusion"
    );
    assert_eq!(view.evidence_excluded_skipped_gold_examples, Some(0));
    assert!(view.evidence_exclusion_reason_counts.is_empty());
    assert_evidence_matches(&view.evidence, &expected);
    assert_full_coverage_ledger(&view, true);
    for reason in CoverageReason::ALL {
        assert_eq!(
            view.coverage
                .ledger
                .get(&format!("not_evaluated_reason_{}", reason.as_str())),
            Some(&0),
            "zero reason count `{}` must be preserved explicitly",
            reason.as_str()
        );
    }
}

#[test]
fn real_evaluator_preserves_evidence_exclusion_counts() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        false,
    );
    let input = project(&fixture);
    assert_eq!(input.candidate_evaluated_ids.len(), 1);
    let skipped = input
        .outcomes
        .iter()
        .find(|(_, outcome)| outcome.status == PairStatus::NotEvaluated)
        .map(|(example_id, _)| *example_id)
        .expect("pair budget 1 leaves one exchange example without predictions");
    assert!(
        !input
            .gold_spans
            .get(skipped)
            .expect("skipped gold span key present")
            .is_empty(),
        "skipped example must carry real gold evidence"
    );
    let evaluated_gold: usize = input
        .candidate_evaluated_ids
        .iter()
        .map(|example_id| input.gold_spans.get(example_id).map_or(0, Vec::len))
        .sum();
    let evaluated_predicted: usize = input
        .candidate_evaluated_ids
        .iter()
        .map(|example_id| input.predicted_spans.get(example_id).map_or(0, Vec::len))
        .sum();

    let view = evaluate_fixture_real(&fixture, Split::Train)
        .expect("real evaluator must preserve typed evidence exclusions");
    assert_eq!(view.evidence_status, "ok");
    assert_eq!(view.evidence.gold_spans, evaluated_gold);
    assert_eq!(view.evidence.predicted_spans, evaluated_predicted);
    assert_eq!(
        view.evidence_excluded_skipped_gold_examples,
        Some(1),
        "skipped gold example must be counted, not silently dropped"
    );
    assert_eq!(view.evidence_excluded_missing_prediction_examples, Some(0));
    assert_eq!(
        view.evidence_exclusion_reason_counts,
        BTreeMap::from([("skipped_gold".to_owned(), 1u64)])
    );
    assert_no_scoreless_metric_fabrication(&view);
}

#[test]
fn real_evaluator_requires_complete_references_and_determinate_labels() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        false,
    );
    let eligible = all_eligible_pair_ids(&fixture.prepared);
    assert_eq!(eligible.len(), 6);
    let subset_ids: Vec<String> = eligible.iter().take(3).cloned().collect();
    let incomplete = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        subset_ids,
        "synthetic-incomplete-reference",
    );
    let output = run_lexical_with_reference(&fixture.prepared, &fixture.manifest, &incomplete);
    let input = project_fixture_with(&fixture, &output, Some(&incomplete))
        .expect("exact incomplete reference projection must succeed");
    assert_eq!(input.exhaustive_reference_pair_count, Some(3));
    assert_eq!(input.exhaustive_reference_complete, Some(false));
    let mut projected = fresh_package_projection(&fixture);
    let options = evaluation_options(&fixture.manifest, Some(&incomplete));
    let report = run_package_evaluation(
        &fixture.prepared,
        options,
        &mut projected,
        Split::Train,
        None,
        None,
    )
    .expect("real evaluator must disclose incomplete reference coverage");
    let view = real_evaluation_view(report);
    assert_eq!(view.coverage.recall.value, None);
    assert_eq!(view.coverage.recall.status, "unknown");
    assert_eq!(view.coverage.copying_positive_recall.value, None);
    assert_eq!(view.coverage.copying_positive_recall.status, "unknown");
    assert_eq!(view.coverage.missed_positive_count, None);
    assert_eq!(view.coverage.missed_positive_ids, None);
    assert_no_scoreless_metric_fabrication(&view);

    let empty = ExhaustiveRecallReference::for_prepared(
        &fixture.prepared,
        Vec::new(),
        "synthetic-empty-reference",
    );
    let empty_output = run_lexical_with_reference(&fixture.prepared, &fixture.manifest, &empty);
    let empty_input = project_fixture_with(&fixture, &empty_output, Some(&empty))
        .expect("exact empty reference projection must succeed");
    assert_eq!(empty_input.exhaustive_reference_pair_count, Some(0));
    assert_eq!(empty_input.exhaustive_reference_complete, Some(false));
    assert_eq!(empty_input.exhaustive_reference_mapped_complete, Some(true));
    assert_eq!(
        empty_input.exhaustive_reference_labels_determinate,
        Some(true)
    );
    assert_eq!(
        empty_input.exhaustive_reference_indeterminate_label_pair_count,
        Some(0)
    );

    let uncertain = evaluation_fixture(
        &["syn2-ex-017"],
        &[],
        &FixtureRunOptions::candidate(Some(1)),
        true,
    );
    let uncertain_input = project(&uncertain);
    assert_eq!(
        uncertain_input.exhaustive_reference_labels_determinate,
        Some(false)
    );
    assert!(
        uncertain_input
            .exhaustive_reference_indeterminate_label_pair_count
            .is_some_and(|count| count >= 1)
    );
    assert_eq!(uncertain_input.exhaustive_reference_positive_count, Some(0));
    let uncertain_view = evaluate_fixture_real(&uncertain, Split::Train)
        .expect("real evaluator must report indeterminate labels as unknown");
    assert_eq!(uncertain_view.coverage.copying_positive_recall.value, None);
    assert_eq!(
        uncertain_view.coverage.copying_positive_recall.status,
        "unknown"
    );
    assert_eq!(uncertain_view.coverage.missed_positive_count, None);
    assert_eq!(uncertain_view.coverage.missed_positive_ids, None);
    assert_no_scoreless_metric_fabrication(&uncertain_view);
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
    assert_eq!(known_input.exhaustive_reference_complete, Some(true));
    assert_eq!(
        known_input.exhaustive_reference_mapped_complete,
        Some(false)
    );
    assert_eq!(
        known_input.exhaustive_reference_labels_determinate,
        Some(false)
    );
    assert_eq!(
        known_input.exhaustive_reference_indeterminate_label_pair_count,
        Some(0)
    );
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
    assert_full_coverage_ledger(&known_view, false);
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
        None,
        1,
        "unknown",
    );
    assert_eq!(known_view.coverage.missed_positive_count, None);
    assert_eq!(known_view.coverage.missed_positive_ids, None);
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
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("exhaustive_reference_mapped_pair_count"),
        Some(&2)
    );
    assert_eq!(
        known_view
            .coverage
            .ledger
            .get("exhaustive_reference_unmapped_pair_count"),
        Some(&4)
    );
    assert_eq!(
        evaluation_map_string(&known_view.coverage.retrieval_coverage, "status"),
        "ok"
    );
    assert_no_scoreless_metric_fabrication(&known_view);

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
    assert_eq!(unknown_input.exhaustive_reference_complete, None);
    assert_eq!(unknown_input.exhaustive_reference_mapped_complete, None);
    assert_eq!(unknown_input.exhaustive_reference_labels_determinate, None);
    assert_eq!(
        unknown_input.exhaustive_reference_indeterminate_label_pair_count,
        None
    );
    let unknown_view = evaluate_fixture_real(&unknown, Split::Train)
        .expect("real evaluator must preserve unknown recall baseline");
    assert_full_coverage_ledger(&unknown_view, false);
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
        "exhaustive_reference_mapped_pair_count",
        "exhaustive_reference_unmapped_pair_count",
    ] {
        assert!(
            !unknown_view.coverage.ledger.contains_key(key),
            "unknown baseline must not fabricate ledger key `{key}`"
        );
    }
    assert_eq!(
        evaluation_map_string(&unknown_view.coverage.retrieval_coverage, "status"),
        "unknown"
    );
    assert_no_scoreless_metric_fabrication(&unknown_view);

    let empty_reference = ExhaustiveRecallReference::for_prepared(
        &unknown.prepared,
        Vec::new(),
        "synthetic-empty-reference",
    );
    let mut projected = fresh_package_projection(&unknown);
    let options = evaluation_options(&unknown.manifest, Some(&empty_reference));
    let empty_report = run_package_evaluation(
        &unknown.prepared,
        options,
        &mut projected,
        Split::Train,
        None,
        None,
    )
    .expect("real evaluator must preserve an explicit empty recall baseline");
    let empty_view = real_evaluation_view(empty_report);
    assert_full_coverage_ledger(&empty_view, false);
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
        "exhaustive_reference_mapped_pair_count",
        "exhaustive_reference_unmapped_pair_count",
    ] {
        assert_eq!(
            empty_view.coverage.ledger.get(key),
            Some(&0),
            "explicit empty baseline must preserve zero ledger key `{key}`"
        );
    }
    assert_no_scoreless_metric_fabrication(&empty_view);
}

#[test]
fn real_evaluator_uses_verified_calibration_files_and_never_fabricates_quality() {
    let synthetic = SyntheticFixture::load();
    let package_files = calibration_package_files(&synthetic);
    let generated = generate_calibration_files(&package_files);
    assert!(generated.artifact_path.exists());
    assert!(generated.quality_report_path.exists());
    assert_eq!(
        sha256_hex(&std::fs::read(&generated.artifact_path).unwrap()),
        generated.artifact_sha256
    );
    assert_eq!(
        sha256_hex(&std::fs::read(&generated.quality_report_path).unwrap()),
        generated.quality_report_sha256
    );
    assert_eq!(
        sha256_hex(&std::fs::read(&generated.scorer_path).unwrap()),
        generated.scorer_sha256
    );
    assert!(!generated.artifact_id.is_empty());
    assert_eq!(generated.version, "1.1.0");

    let train_ids: Vec<&str> = CALIBRATION_PACKAGE_ROWS
        .iter()
        .filter(|(_, split)| *split == Split::Train)
        .map(|(example_id, _)| *example_id)
        .collect();
    let calibration_version = generated.version.clone();
    let (prepared, manifest) =
        prepare_fixture_run(submissions_for(&synthetic, &train_ids), move |manifest| {
            manifest.versions.calibration_version = Some(calibration_version);
        });

    let mut projected = project_development_package_files(&package_files)
        .expect("calibration development package must project");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let report = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&generated.binding()),
        None,
    )
    .expect("verified calibration files must load through A's validator");
    let view = real_evaluation_view(report);
    assert_full_coverage_ledger(&view, true);
    let provenance = &view.provenance;
    assert_eq!(
        provenance
            .get("calibration_artifact_id")
            .map(String::as_str),
        Some(generated.artifact_id.as_str())
    );
    assert_eq!(
        provenance
            .get("calibration_artifact_sha256")
            .map(String::as_str),
        Some(generated.artifact_sha256.as_str())
    );
    assert_eq!(
        provenance
            .get("calibration_quality_status")
            .map(String::as_str),
        Some("unavailable")
    );
    assert_eq!(
        provenance.get("quality_status").map(String::as_str),
        Some("unavailable")
    );
    assert_eq!(
        provenance
            .get("calibration_quality_report_sha256")
            .map(String::as_str),
        Some(generated.quality_report_sha256.as_str())
    );
    assert_eq!(
        provenance
            .get("calibration_threshold_status")
            .map(String::as_str),
        Some("unavailable")
    );
    assert_eq!(evaluation_map_string(&view.calibration, "status"), "ok");
    assert_eq!(
        evaluation_map_string(&view.calibration, "artifact_id"),
        generated.artifact_id.as_str()
    );
    assert_eq!(
        evaluation_map_string(&view.calibration, "artifact_sha256"),
        generated.artifact_sha256.as_str()
    );
    let outcome_counts = evaluation_map(&view.calibration)
        .get("outcome_status_counts")
        .expect("outcome counts");
    assert_eq!(evaluation_map_integer(outcome_counts, "calibrated"), 0);
    assert_ne!(view.precision_target.status, "ok");
    assert!(view.precision_target.reason.is_some());
    assert!(view.precision_target.recall_at_target_precision.is_none());
    assert!(view.precision_target.raw_score_threshold.is_none());
    for key in [
        "recall_at_fixed_precision",
        "recall_at_target_precision",
        "precision_at_target_precision",
    ] {
        if let Some(metric) = view.metrics.get(key) {
            assert!(
                metric.value.is_none(),
                "metric `{key}` must stay unavailable"
            );
        }
    }

    let no_report_binding = CalibrationFileBinding {
        artifact_path: generated.artifact_path.clone(),
        expected_artifact_sha256: generated.artifact_sha256.clone(),
        quality_report_path: None,
        expected_quality_report_sha256: None,
        scorer_path: None,
        expected_scorer_sha256: None,
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let report = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&no_report_binding),
        None,
    )
    .expect("artifact-only verified calibration must load with unavailable quality");
    let no_report_view = real_evaluation_view(report);
    assert_eq!(
        no_report_view
            .provenance
            .get("calibration_quality_status")
            .map(String::as_str),
        Some("unavailable")
    );
    assert!(
        !no_report_view
            .provenance
            .contains_key("calibration_quality_report_sha256"),
        "missing report must not fabricate a report hash"
    );
    let calibration_quality_verified =
        evaluation_map(&no_report_view.calibration).get("quality_verified");
    assert_eq!(
        calibration_quality_verified,
        Some(&EvaluationValue::Bool(false))
    );
    assert_ne!(no_report_view.precision_target.status, "ok");
    assert!(
        no_report_view
            .precision_target
            .raw_score_threshold
            .is_none()
    );
    assert!(
        no_report_view
            .precision_target
            .recall_at_target_precision
            .is_none()
    );

    let unavailable_threshold = FrozenThresholdInput {
        raw_score_threshold: 0.5,
        target_precision: 0.8,
        calibration_artifact_id: generated.artifact_id.clone(),
        calibration_artifact_sha256: generated.artifact_sha256.clone(),
        provenance: BTreeMap::from([
            (
                "quality_report_sha256".to_owned(),
                generated.quality_report_sha256.clone(),
            ),
            ("calibration_part".to_owned(), "check".to_owned()),
        ]),
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let report = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&generated.binding()),
        Some(&unavailable_threshold),
    )
    .expect("unverified quality must leave a requested threshold unavailable, not fabricated");
    let threshold_view = real_evaluation_view(report);
    assert_eq!(
        threshold_view
            .provenance
            .get("calibration_threshold_status")
            .map(String::as_str),
        Some("unavailable")
    );
    assert_eq!(threshold_view.precision_target.status, "unavailable");
    assert_eq!(
        threshold_view.precision_target.reason.as_deref(),
        Some("calibration_quality_unavailable")
    );
    assert_eq!(
        threshold_view.precision_target.fallback_output.as_deref(),
        Some("ordinal_uncalibrated_only")
    );
    assert_ne!(threshold_view.precision_target.status, "ok");
    assert!(
        threshold_view
            .precision_target
            .recall_at_target_precision
            .is_none()
    );
    assert!(
        threshold_view
            .precision_target
            .precision_at_target_precision
            .is_none()
    );

    let mut wrong_binding = generated.binding();
    wrong_binding.expected_artifact_sha256 = "0".repeat(64);
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let error = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&wrong_binding),
        None,
    )
    .expect_err("mismatched trusted artifact hash must be rejected");
    assert_typed_error(&error, "calibration_provenance_mismatch");
    assert!(
        projected.resolver().access_log().is_empty(),
        "calibration binding rejection must happen before resolver use"
    );

    let wrong_threshold = FrozenThresholdInput {
        raw_score_threshold: 0.5,
        target_precision: 0.8,
        calibration_artifact_id: "other-calibration".to_owned(),
        calibration_artifact_sha256: generated.artifact_sha256.clone(),
        provenance: BTreeMap::new(),
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let error = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&generated.binding()),
        Some(&wrong_threshold),
    )
    .expect_err("threshold identity mismatch must be rejected");
    assert_typed_error(&error, "calibration_mismatch");
    assert!(
        projected.resolver().access_log().is_empty(),
        "threshold mismatch rejection must happen before resolver use"
    );

    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let error =
        run_package_evaluation(&prepared, options, &mut projected, Split::Train, None, None)
            .expect_err("supplied calibration options without file binding must be rejected");
    assert_typed_error(&error, "calibration_identity_unverified");
    assert!(
        projected.resolver().access_log().is_empty(),
        "unverified calibration rejection must happen before resolver use"
    );

    let missing_report_sha_binding = CalibrationFileBinding {
        artifact_path: generated.artifact_path.clone(),
        expected_artifact_sha256: generated.artifact_sha256.clone(),
        quality_report_path: None,
        expected_quality_report_sha256: Some(generated.quality_report_sha256.clone()),
        scorer_path: None,
        expected_scorer_sha256: None,
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let error = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&missing_report_sha_binding),
        None,
    )
    .expect_err("unpaired quality report binding must be rejected");
    assert_typed_error(&error, "missing_calibration_report");
    assert!(projected.resolver().access_log().is_empty());
}

#[test]
fn real_evaluator_rejects_frozen_threshold_identity_drift_and_unverified_provenance() {
    let synthetic = SyntheticFixture::load();
    let package_files = calibration_package_files(&synthetic);
    let generated = generate_calibration_files(&package_files);
    let train_ids: Vec<&str> = CALIBRATION_PACKAGE_ROWS
        .iter()
        .filter(|(_, split)| *split == Split::Train)
        .map(|(example_id, _)| *example_id)
        .collect();
    let calibration_version = generated.version.clone();
    let (prepared, manifest) =
        prepare_fixture_run(submissions_for(&synthetic, &train_ids), move |manifest| {
            manifest.versions.calibration_version = Some(calibration_version);
        });

    let wrong_sha_threshold = FrozenThresholdInput {
        raw_score_threshold: 0.5,
        target_precision: 0.9,
        calibration_artifact_id: generated.artifact_id.clone(),
        calibration_artifact_sha256: "f".repeat(64),
        provenance: BTreeMap::new(),
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let error = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&generated.binding()),
        Some(&wrong_sha_threshold),
    )
    .expect_err("drifted frozen threshold artifact identity must be rejected");
    assert_typed_error(&error, "calibration_mismatch");
    assert!(projected.resolver().access_log().is_empty());

    let drifted_provenance = FrozenThresholdInput {
        raw_score_threshold: 0.5,
        target_precision: 0.9,
        calibration_artifact_id: generated.artifact_id.clone(),
        calibration_artifact_sha256: generated.artifact_sha256.clone(),
        provenance: BTreeMap::from([
            ("quality_report_sha256".to_owned(), "0".repeat(64)),
            ("calibration_part".to_owned(), "fit".to_owned()),
            ("scorer_artifact_id".to_owned(), "other-scorer".to_owned()),
            ("achieved_check_precision".to_owned(), "0.0".to_owned()),
        ]),
    };
    let mut projected = project_development_package_files(&package_files)
        .expect("fresh calibration development package projection");
    let options =
        evaluation_options(&manifest, None).with_calibration(generated.calibration_input());
    let report = run_package_evaluation(
        &prepared,
        options,
        &mut projected,
        Split::Train,
        Some(&generated.binding()),
        Some(&drifted_provenance),
    )
    .expect("unverified synthetic quality must leave a drifted threshold unavailable");
    let view = real_evaluation_view(report);
    assert_eq!(
        view.provenance
            .get("calibration_threshold_status")
            .map(String::as_str),
        Some("unavailable")
    );
    assert_eq!(view.precision_target.status, "unavailable");
    assert_eq!(
        view.precision_target.reason.as_deref(),
        Some("calibration_quality_unavailable")
    );
    assert_eq!(
        view.precision_target.fallback_output.as_deref(),
        Some("ordinal_uncalibrated_only")
    );
    assert!(view.precision_target.recall_at_target_precision.is_none());
    assert!(
        view.precision_target
            .precision_at_target_precision
            .is_none()
    );
    for key in [
        "recall_at_fixed_precision",
        "recall_at_target_precision",
        "precision_at_target_precision",
    ] {
        if let Some(metric) = view.metrics.get(key) {
            assert!(
                metric.value.is_none(),
                "unavailable precision metric `{key}` must not fabricate a value"
            );
            assert_ne!(metric.status, "ok");
        }
    }
}

#[test]
fn real_evaluator_fails_closed_on_scope_and_split_mismatch() {
    let fixture = evaluation_fixture(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
    );
    let assignment_mismatch = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
        |parts| {
            parts.manifest.scope.assignment_id = "assignment-other".to_owned();
            for submission in &mut parts.manifest.submissions {
                submission.assignment_id = "assignment-other".to_owned();
            }
        },
    );
    let error = evaluate_fixture_real(&assignment_mismatch, Split::Train)
        .expect_err("assignment mismatch must fail closed in the real evaluator");
    assert_typed_error(&error, "evaluation_scope_mismatch");

    let cohort_mismatch = evaluation_fixture_with(
        &[REVERSED_PAIR_EXAMPLE],
        &[],
        &FixtureRunOptions::exhaustive(),
        false,
        |parts| {
            parts.manifest.scope.cohort_ids = vec!["cohort-2".to_owned()];
            for submission in &mut parts.manifest.submissions {
                submission.cohort_id = "cohort-2".to_owned();
            }
            for entry in &mut parts.content_manifest.entries {
                entry.cohort_id = "cohort-2".to_owned();
            }
        },
    );
    let error = evaluate_fixture_real(&cohort_mismatch, Split::Train)
        .expect_err("cohort mismatch must fail closed in the real evaluator");
    assert_typed_error(&error, "evaluation_scope_mismatch");

    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_real_preflight_error(
        &fixture.prepared,
        &fixture.manifest,
        &fixture.bundle,
        &mut resolver,
        Split::Test,
        None,
        "evaluation_test_split_rejected",
    );

    let mut resolver = CountingResolver::new(fresh_package_projection(&fixture).into_parts().1);
    expect_real_preflight_error(
        &fixture.prepared,
        &fixture.manifest,
        &fixture.bundle,
        &mut resolver,
        Split::Calibration,
        None,
        "evaluation_off_split_submission",
    );

    assert_eq!(RUN_ASSIGNMENT, "assignment-1");
    assert_eq!(RUN_COHORT, "cohort-1");
}

#[test]
fn active_component_recomputation_merges_author_and_supplemental_units() {
    let synthetic = SyntheticFixture::load();
    let mut parts = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (EXACT_DUPLICATE_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Train),
        ],
        &[],
    );
    let shared_author = "active-shared-author";
    let reversed_left = synthetic.example(REVERSED_PAIR_EXAMPLE).left_id.clone();
    parts
        .manifest
        .submissions
        .iter_mut()
        .find(|submission| submission.submission_id == reversed_left)
        .expect("reversed left submission exists")
        .author_key = Some(shared_author.to_owned());
    parts
        .companion
        .get_mut(REVERSED_PAIR_EXAMPLE)
        .expect("reversed companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "active-copying-cluster".to_owned(),
    }];
    parts
        .companion
        .get_mut(EXACT_DUPLICATE_EXAMPLE)
        .expect("exact duplicate companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: shared_author.to_owned(),
    }];
    parts
        .companion
        .get_mut(CODE_PAIR_EXAMPLE)
        .expect("code companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "active-copying-cluster".to_owned(),
    }];

    // Stale single-example component IDs are rejected by active recomputation.
    let stale = build_full_package_files(
        &parts.manifest,
        &parts.annotations,
        &parts.companion,
        &parts.content_manifest,
        &parts.exchange,
        &parts.split_proof,
        &parts.conflict_resolutions,
        &parts.original_files,
    )
    .expect_err("stale component IDs must be rejected");
    match stale {
        DatasetError::SplitLeakage => {}
        DatasetError::InvalidInput(reason) => assert!(
            reason.contains("component") || reason.contains("leak") || reason.contains("split"),
            "stale component ID rejection must name component/leakage validation, got `{reason}`"
        ),
        other => panic!("stale component ID rejection must be typed, got {other:?}"),
    }

    let full_files =
        build_package_parts(&parts).expect("active component recomputation must seal package");
    let decoded = decode_package_files(&full_files)
        .expect("recomputed-component package must decode and validate");
    let expected_component_id = component_id_for(&[
        REVERSED_PAIR_EXAMPLE,
        EXACT_DUPLICATE_EXAMPLE,
        CODE_PAIR_EXAMPLE,
    ]);
    assert_ne!(
        expected_component_id,
        component_id_for(&[REVERSED_PAIR_EXAMPLE])
    );
    for example_id in [
        REVERSED_PAIR_EXAMPLE,
        EXACT_DUPLICATE_EXAMPLE,
        CODE_PAIR_EXAMPLE,
    ] {
        let record = decoded
            .companion
            .get(example_id)
            .expect("selected example companion retained");
        assert_eq!(
            record.component_id, expected_component_id,
            "example `{example_id}` must carry the recomputed active component ID"
        );
    }
    assert_eq!(
        decoded
            .companion
            .get(EXACT_DUPLICATE_EXAMPLE)
            .expect("exact duplicate companion")
            .leakage_units,
        vec![LeakageUnit {
            kind: LeakageUnitKind::Author,
            id: shared_author.to_owned(),
        }],
        "supplemental Author units remain stored without duplicating automatic author_key units"
    );
    let companion_text =
        std::str::from_utf8(&full_files["companion_metadata.json"]).expect("companion UTF-8");
    assert!(
        companion_text.contains("\"leakage_units\":[]"),
        "plain examples persist empty supplemental units"
    );
    assert!(companion_text.contains(shared_author));

    // A supplemental unit that merges examples across splits is still SplitLeakage.
    let mut cross_split = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    let cross_unit = LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "cross-split-cluster".to_owned(),
    };
    for example_id in [REVERSED_PAIR_EXAMPLE, CODE_PAIR_EXAMPLE] {
        cross_split
            .companion
            .get_mut(example_id)
            .expect("selected companion exists")
            .leakage_units = vec![cross_unit.clone()];
    }
    let cross_error = build_package_parts(&cross_split)
        .expect_err("active cross-split component must fail with SplitLeakage");
    assert_eq!(cross_error, DatasetError::SplitLeakage);

    // Persisted NearDuplicateCluster supplemental units are never trusted.
    let mut invalid_unit =
        package_build_parts(&synthetic, &[(REVERSED_PAIR_EXAMPLE, Split::Train)], &[]);
    invalid_unit
        .companion
        .get_mut(REVERSED_PAIR_EXAMPLE)
        .expect("selected companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::NearDuplicateCluster,
        id: "persisted-near-duplicate".to_owned(),
    }];
    let invalid_error = build_package_parts(&invalid_unit)
        .expect_err("persisted NearDuplicateCluster must be rejected");
    assert!(matches!(invalid_error, DatasetError::InvalidInput(_)));
}

#[test]
fn lean_proof_held_out_inputs_and_subset_omission() {
    let synthetic = SyntheticFixture::load();
    let mut parts = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    parts.split_proof.held_out_unit_kind = Some(HeldOutUnitKind::Time);
    parts.split_proof.held_out_example_ids = Some(vec![CODE_PAIR_EXAMPLE.to_owned()]);
    parts
        .companion
        .get_mut(REVERSED_PAIR_EXAMPLE)
        .expect("train companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::SharedSourceTemplate,
        id: "visible-extra-template".to_owned(),
    }];
    parts
        .companion
        .get_mut(CODE_PAIR_EXAMPLE)
        .expect("test companion exists")
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "test-only-leakage-unit".to_owned(),
    }];

    let full_files =
        build_package_parts(&parts).expect("held-out constrained full package must seal");
    let decoded_full = decode_package_files(&full_files)
        .expect("held-out constrained full package must decode");
    assert_eq!(decoded_full.manifest.schema_version, "3");
    assert_eq!(
        decoded_full.split_proof.held_out_unit_kind,
        Some(HeldOutUnitKind::Time)
    );
    assert_eq!(
        decoded_full.split_proof.held_out_example_ids,
        Some(vec![CODE_PAIR_EXAMPLE.to_owned()])
    );
    let full_proof_text =
        std::str::from_utf8(&full_files["split_proof.json"]).expect("full proof UTF-8");
    assert!(full_proof_text.contains("\"held_out_unit_kind\":\"Time\""));
    assert!(
        full_proof_text.contains(&format!("\"held_out_example_ids\":[\"{CODE_PAIR_EXAMPLE}\"]"))
    );
    let full_companion_text =
        std::str::from_utf8(&full_files["companion_metadata.json"]).expect("full companion UTF-8");
    assert!(full_companion_text.contains("test-only-leakage-unit"));

    let legacy_manifest = std::str::from_utf8(&full_files["manifest.json"])
        .expect("full manifest UTF-8")
        .replace("\"schema_version\":\"3\"", "\"schema_version\":\"1\"");
    let mut legacy_files = full_files.clone();
    legacy_files.insert("manifest.json".to_owned(), legacy_manifest.into_bytes());
    legacy_files.remove("digests.json");
    let legacy_digest = PackageDigestManifest::from_artifact_bytes(
        &decoded_full.manifest.package_id,
        &decoded_full.manifest.package_version,
        &legacy_files,
    )
    .expect("legacy-schema package fixture must carry recomputed digests");
    legacy_files.insert(
        "digests.json".to_owned(),
        legacy_digest.to_json_string().into_bytes(),
    );
    let legacy_error =
        decode_package_files(&legacy_files).expect_err("old package schema version must reject");
    assert_eq!(
        legacy_error,
        DatasetError::InvalidInput("invalid_package_schema_version")
    );

    let subset_files = build_development_subset_files(
        &full_files,
        DEVELOPMENT_SUBSET_ID,
        DEVELOPMENT_SUBSET_VERSION,
    )
    .expect("development subset must retain visible rows and retained held-out kind");
    let decoded_subset = decode_package_files(&subset_files)
        .expect("development subset with retained held-out kind must decode");
    assert_eq!(
        decoded_subset.manifest.schema_version,
        DEVELOPMENT_SUBSET_SCHEMA_VERSION
    );
    assert_eq!(
        decoded_subset.split_proof.held_out_unit_kind,
        Some(HeldOutUnitKind::Time)
    );
    assert_eq!(decoded_subset.split_proof.held_out_example_ids, None);
    let subset_proof_text =
        std::str::from_utf8(&subset_files["split_proof.json"]).expect("subset proof UTF-8");
    assert!(subset_proof_text.contains("\"held_out_unit_kind\":\"Time\""));
    assert!(!subset_proof_text.contains("held_out_example_ids"));
    let subset_companion_text = std::str::from_utf8(&subset_files["companion_metadata.json"])
        .expect("subset companion UTF-8");
    assert!(subset_companion_text.contains("visible-extra-template"));
    assert!(
        !subset_companion_text.contains("test-only-leakage-unit"),
        "subset must carry only visible supplemental leakage units"
    );
    assert!(
        !subset_companion_text.contains(CODE_PAIR_EXAMPLE),
        "subset companion must omit test rows"
    );
    assert!(
        subset_files
            .values()
            .all(|bytes| !std::str::from_utf8(bytes)
                .map(|text| text.contains("test-only-leakage-unit"))
                .unwrap_or(false)),
        "no subset artifact may reference a withheld test leakage unit"
    );
    let projected = project_development_package_files(&subset_files)
        .expect("subset with retained held-out kind must project");
    assert_eq!(
        projected.bundle().split_proof.held_out_unit_kind,
        Some(HeldOutUnitKind::Time)
    );
    assert_eq!(projected.bundle().split_proof.held_out_example_ids, None);

    let mut kind_without_ids = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    kind_without_ids.split_proof.held_out_unit_kind = Some(HeldOutUnitKind::Time);
    kind_without_ids.split_proof.held_out_example_ids = None;
    assert!(
        build_package_parts(&kind_without_ids).is_err(),
        "held_out kind without trigger IDs must reject"
    );

    let mut ids_without_kind = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    ids_without_kind.split_proof.held_out_unit_kind = None;
    ids_without_kind.split_proof.held_out_example_ids = Some(vec![CODE_PAIR_EXAMPLE.to_owned()]);
    assert!(
        build_package_parts(&ids_without_kind).is_err(),
        "held-out trigger IDs without unit kind must reject"
    );

    let mut unknown_trigger = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    unknown_trigger.split_proof.held_out_unit_kind = Some(HeldOutUnitKind::Offering);
    unknown_trigger.split_proof.held_out_example_ids = Some(vec!["syn2-ex-unknown".to_owned()]);
    let unknown_error = build_package_parts(&unknown_trigger)
        .expect_err("unknown held-out trigger example must reject");
    assert!(matches!(unknown_error, DatasetError::InvalidInput(_)));

    let mut synthetic_trigger = package_build_parts(
        &synthetic,
        &[
            (REVERSED_PAIR_EXAMPLE, Split::Train),
            (CODE_PAIR_EXAMPLE, Split::Test),
        ],
        &[],
    );
    synthetic_trigger.split_proof.held_out_unit_kind = Some(HeldOutUnitKind::Time);
    synthetic_trigger.split_proof.held_out_example_ids =
        Some(vec![REVERSED_PAIR_EXAMPLE.to_owned()]);
    let synthetic_error = build_package_parts(&synthetic_trigger)
        .expect_err("synthetic component with held-out trigger must fail with SplitLeakage");
    assert_eq!(synthetic_error, DatasetError::SplitLeakage);
}
