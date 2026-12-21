use std::collections::BTreeMap;

use homework_datasets::{DatasetError, EvaluationReport, EvaluationReportStatus, ReportValue};

fn empty_object() -> ReportValue {
    ReportValue::Object(BTreeMap::new())
}

fn label_definitions() -> BTreeMap<String, String> {
    [
        "copying_positive",
        "shared_source_negative",
        "permitted_collaboration_negative",
        "unrelated_negative",
        "uncertain",
    ]
    .into_iter()
    .map(|label| {
        (
            label.to_owned(),
            format!("Synthetic definition for {label}."),
        )
    })
    .collect()
}

fn valid_report() -> EvaluationReport {
    EvaluationReport {
        report_id: "report-fixture-1".to_owned(),
        report_version: "1.0.0".to_owned(),
        status: EvaluationReportStatus::Draft,
        bundle_id: "bundle-fixture-1".to_owned(),
        bundle_version: "1.0.0".to_owned(),
        bundle_sha256: "a".repeat(64),
        run_record_ids: vec!["bundle-run-record-1".to_owned()],
        artifact_versions: BTreeMap::from([
            ("encoder".to_owned(), "fixture-encoder/1".to_owned()),
            ("evaluator".to_owned(), "fixture-evaluator/1".to_owned()),
        ]),
        evaluator_version: "fixture-evaluator/1".to_owned(),
        split: "locked_test".to_owned(),
        dataset: empty_object(),
        label_definitions: label_definitions(),
        split_provenance: empty_object(),
        metrics: empty_object(),
        slices: empty_object(),
        hard_negative_fpr: empty_object(),
        calibration: empty_object(),
        evidence: empty_object(),
        groups: empty_object(),
        coverage: empty_object(),
        synthetic_accounting: empty_object(),
        ablations: empty_object(),
        ablation_matrix_missing: Vec::new(),
        compute_cost: empty_object(),
        provenance: BTreeMap::from([("run_plan".to_owned(), "run-plan-fixture-1".to_owned())]),
        exclusions: BTreeMap::new(),
        limitations: vec!["Synthetic unit report only; not real evaluation evidence.".to_owned()],
        reproducibility_manifest: BTreeMap::from([(
            "workspace".to_owned(),
            "fixture-repeatable-workspace".to_owned(),
        )]),
        cleanup_record_reference: None,
        public_summary_zh: "合成开发用报告摘要，不构成真实评估结论。".to_owned(),
    }
}

#[test]
fn draft_report_validates_with_bundle_run_and_artifact_references() {
    let report = valid_report();
    assert_eq!(report.validate(), Ok(()));
}

#[test]
fn final_report_requires_cleanup_reference_and_nonempty_limitations() {
    let mut final_report = valid_report();
    final_report.status = EvaluationReportStatus::Final;
    assert_eq!(
        final_report.validate().unwrap_err(),
        DatasetError::InvalidInput("final_report_missing_cleanup_reference")
    );
    final_report.cleanup_record_reference = Some("cleanup-fixture-1".to_owned());
    assert_eq!(final_report.validate(), Ok(()));

    let mut no_limitations = valid_report();
    no_limitations.limitations.clear();
    assert_eq!(
        no_limitations.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_report_limitations")
    );

    let mut empty_limitation = valid_report();
    empty_limitation.limitations = vec![" ".to_owned()];
    assert_eq!(
        empty_limitation.validate().unwrap_err(),
        DatasetError::InvalidInput("empty_report_limitation")
    );
}

#[test]
fn report_validates_required_identity_labels_and_references() {
    let mut missing_id = valid_report();
    missing_id.report_id.clear();
    assert_eq!(
        missing_id.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_report_id")
    );

    let mut bad_hash = valid_report();
    bad_hash.bundle_sha256 = "A".repeat(64);
    assert_eq!(
        bad_hash.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_bundle_sha256")
    );

    let mut no_run = valid_report();
    no_run.run_record_ids.clear();
    assert_eq!(
        no_run.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_run_record_reference")
    );

    let mut no_artifacts = valid_report();
    no_artifacts.artifact_versions.clear();
    assert_eq!(
        no_artifacts.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_artifact_versions")
    );

    let mut missing_label = valid_report();
    missing_label.label_definitions.remove("uncertain");
    assert_eq!(
        missing_label.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_label_definition")
    );

    let mut missing_summary = valid_report();
    missing_summary.public_summary_zh.clear();
    assert_eq!(
        missing_summary.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_public_summary_zh")
    );
}

#[test]
fn report_values_reject_non_finite_numbers_and_deep_nesting() {
    let mut nested = valid_report();
    nested.metrics = ReportValue::Object(BTreeMap::from([(
        "average_precision".to_owned(),
        ReportValue::Number(f64::NAN),
    )]));
    assert_eq!(
        nested.validate().unwrap_err(),
        DatasetError::InvalidInput("non_finite_report_number")
    );

    let mut deep = valid_report();
    let mut value = ReportValue::Null;
    for index in 0..70 {
        value = ReportValue::Array(vec![value]);
        assert!(index < 70);
    }
    deep.coverage = value;
    assert_eq!(
        deep.validate().unwrap_err(),
        DatasetError::InvalidInput("report_value_too_deep")
    );
}
