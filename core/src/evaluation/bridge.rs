//! In-process development evaluation runner bridging the validated Core
//! projection into the real `homework_model.ModelEvaluator` via PyO3
//! (REQ-041–REQ-045, REQ-065, REQ-066, REQ-067).
//!
//! The runner accepts only raw inputs (prepared snapshot, pipeline options,
//! sealed or package-projected evaluation bundle, declared train/calibration
//! split, authorized resolver, verified calibration file bindings). It runs
//! full preflight before the pipeline and before any content resolution,
//! constructs the trusted projection internally, and converts the validated
//! records into real Python dataclasses. Calibration identity and held-out
//! quality are loaded only through A's verified Python file loaders; the
//! bridge never reconstructs a calibration artifact or calibrator. Authorized
//! content is resolved once by the projection for verified span file
//! references and handed to Python through a callable that only answers those
//! exact verified references; bytes are dropped after the call and never enter
//! the projection or report. Public diagnostic identifiers are preserved;
//! Python errors preserve stable typed codes with redacted messages, and
//! unexpected Python exceptions map to one static redacted error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use homework_datasets::{
    AuthorizedContentResolver, EvaluationBundle, HeldOutUnitKind, LeakageUnitKind, PackageKind,
    ProjectedPackage, Side as ExchangeSide, Split, SplitProof,
};
use pyo3::exceptions::{PyKeyboardInterrupt, PySystemExit};
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyBytes, PyDict, PyFloat, PyFrozenSet, PyInt, PyList, PyModule, PyString, PyTuple,
};

use crate::ComparisonMode;
use crate::detection::DetectionError;
use crate::evaluation::{
    EvaluationInput, EvaluationSpan, VerifiedContentKey, verify_evaluation_preflight,
};
use crate::input::ExclusionReason;
use crate::pipeline::{PipelineOptions, run_pipeline};
use crate::policy::{CalibrationInput, ThresholdPolicyInput, validate_calibration_binding};
use crate::prepare::PreparedRun;
use crate::replay::LoadedArtifactRole;

macro_rules! py_try {
    ($py:expr, $base:expr, $expr:expr) => {
        match $expr {
            Ok(value) => value,
            Err(error) => return Err(map_python_error($py, error, $base)),
        }
    };
}

/// One metric value with its cluster-bootstrap interval and status.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricEstimate {
    pub value: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub n: u64,
    pub status: String,
    pub bootstrap_draws: u64,
    pub valid_draws: u64,
}

/// Dataset composition summary from the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationDatasetSummary {
    pub n_examples: u64,
    pub by_split: BTreeMap<String, u64>,
    pub by_label: BTreeMap<String, u64>,
    pub n_usable: u64,
    pub n_uncertain_excluded: u64,
    pub n_synthetic_excluded: u64,
}

/// Split proof provenance echoed in the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationSplitProvenance {
    pub split: String,
    pub split_proof_supplied: bool,
    pub split_proof: BTreeMap<String, EvaluationValue>,
}

/// Evidence localization metrics; fields are absent when evidence is
/// unavailable.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationEvidence {
    pub status: String,
    pub reason: Option<String>,
    pub total_spans: Option<u64>,
    pub offset_validity: Option<f64>,
    pub hash_validity: Option<f64>,
    pub offset_hash_validity: Option<f64>,
    pub span_precision: Option<f64>,
    pub span_recall: Option<f64>,
    pub mean_iou: Option<f64>,
    pub matched_spans: Option<u64>,
    pub predicted_spans: Option<u64>,
    pub gold_spans: Option<u64>,
    pub top_evidence_contains_copied_passage_rate: Option<f64>,
    pub top_evidence_examples: Option<u64>,
    pub excluded_missing_prediction_examples: Option<u64>,
    pub excluded_skipped_gold_examples: Option<u64>,
    pub exclusion_reason_counts: BTreeMap<String, u64>,
}

/// Group overmerge summary from the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationGroups {
    pub groups: u64,
    pub large_groups: u64,
    pub min_group_size: u64,
    pub threshold: Option<f64>,
    pub overmerge_false_high_risk_rate: Option<f64>,
    pub false_high_risk_rate: Option<f64>,
    pub large_group_negatives: Option<u64>,
    pub status: String,
}

/// Pair-coverage recall summary.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationRecall {
    pub value: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub n: u64,
    pub status: String,
}

/// Copying-positive recall summary with full positive denominators.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationCopyingPositiveRecall {
    pub value: Option<f64>,
    pub n: u64,
    pub status: String,
}

/// Coverage section of the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationCoverageReport {
    pub mode: String,
    pub status: String,
    pub ledger: BTreeMap<String, u64>,
    pub scoring_coverage: EvaluationValue,
    pub retrieval_coverage: EvaluationValue,
    pub recall: EvaluationRecall,
    pub copying_positive_recall: Option<EvaluationCopyingPositiveRecall>,
    pub missed_positive_count: Option<u64>,
    pub missed_positive_ids: Option<Vec<String>>,
}

/// Synthetic supplement accounting from the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationSyntheticAccounting {
    pub supplied: bool,
    pub synthetic: u64,
    pub real: Option<u64>,
    pub fraction_synthetic: Option<f64>,
    pub adjudication_ids: Option<u64>,
}

/// Deterministic compute-cost counters from the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationComputeCost {
    pub examples_evaluated: u64,
    pub examples_total: u64,
    pub bootstrap_resamples: u64,
    pub bootstrap_metric_evaluations: u64,
    pub ablations_evaluated: u64,
}

/// Precision-target and fallback status from the evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationPrecisionTarget {
    pub target_precision: f64,
    pub recall_at_target_precision: Option<f64>,
    pub status: String,
    pub reason: Option<String>,
    pub fallback_to: Vec<String>,
    pub fallback_output: Option<String>,
    pub raw_score_threshold: Option<f64>,
    pub precision_at_target_precision: Option<f64>,
    pub calibration_artifact_id: Option<String>,
    pub calibration_artifact_sha256: Option<String>,
}

/// Redacted, JSON-like representation of evaluator report sections whose
/// schema is open-ended (`calibration`, `ablations`, split proof).
#[derive(Clone, Debug, PartialEq)]
pub enum EvaluationValue {
    Null,
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
    Array(Vec<EvaluationValue>),
    Map(BTreeMap<String, EvaluationValue>),
}

/// Typed aggregate evaluation report returned by the real in-process
/// `ModelEvaluator.evaluate` call. It never contains raw content, excerpts,
/// per-span content hashes, or span offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationReport {
    pub evaluator_version: String,
    pub split: String,
    pub dataset: EvaluationDatasetSummary,
    pub label_definitions: BTreeMap<String, String>,
    pub split_provenance: EvaluationSplitProvenance,
    pub metrics: BTreeMap<String, MetricEstimate>,
    pub slices: BTreeMap<String, BTreeMap<String, BTreeMap<String, MetricEstimate>>>,
    pub hard_negative_fpr: BTreeMap<String, MetricEstimate>,
    pub calibration: EvaluationValue,
    pub evidence: EvaluationEvidence,
    pub groups: EvaluationGroups,
    pub coverage: EvaluationCoverageReport,
    pub synthetic_accounting: EvaluationSyntheticAccounting,
    pub ablations: BTreeMap<String, EvaluationValue>,
    pub ablation_matrix_missing: Vec<String>,
    pub compute_cost: EvaluationComputeCost,
    pub provenance: BTreeMap<String, String>,
    pub exclusions: BTreeMap<String, u64>,
    pub precision_target: EvaluationPrecisionTarget,
}

/// Verified on-disk calibration artifact binding and separate held-out quality
/// report binding. Paths and trusted SHA-256 values are handed to A's verified
/// Python loader; the bridge never reconstructs calibration artifacts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationFileBinding {
    pub artifact_path: PathBuf,
    pub expected_artifact_sha256: String,
    pub quality_report_path: Option<PathBuf>,
    pub expected_quality_report_sha256: Option<String>,
    pub scorer_path: Option<PathBuf>,
    pub expected_scorer_sha256: Option<String>,
}

/// Optional explicit frozen raw-score threshold chosen on held-out
/// calibration/check data. It is accepted only when bound to independently
/// verified calibration/check provenance, support, and quality.
#[derive(Clone, Debug, PartialEq)]
pub struct FrozenThresholdInput {
    pub raw_score_threshold: f64,
    pub target_precision: f64,
    pub calibration_artifact_id: String,
    pub calibration_artifact_sha256: String,
    pub provenance: BTreeMap<String, String>,
}

/// Run the real in-process evaluator over one declared train/calibration split
/// of a sealed evaluation bundle without calibration files.
///
/// This is the safe uncalibrated development entry: full preflight runs before
/// the pipeline and before any content resolution, supplied calibration options
/// without verified file bindings are refused, and the evaluator reports
/// calibration quality and precision-target availability as unavailable.
pub fn run_evaluation(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut dyn AuthorizedContentResolver,
) -> Result<EvaluationReport, DetectionError> {
    run_evaluation_internal(prepared, options, bundle, split, resolver, None, None)
}

/// Run the real in-process evaluator using verified calibration file bindings
/// loaded and hash-checked by A's Python loader.
///
/// The calibration artifact path and trusted SHA-256 must match
/// `options.calibration` provenance and the declared manifest version before
/// the pipeline runs. A verified quality report is required for quality to be
/// claimed; a missing or unverified report leaves quality and any held-out
/// threshold unavailable and never passes.
pub fn run_evaluation_with_calibration(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut dyn AuthorizedContentResolver,
    calibration_files: Option<&CalibrationFileBinding>,
    frozen_threshold: Option<&FrozenThresholdInput>,
) -> Result<EvaluationReport, DetectionError> {
    run_evaluation_internal(
        prepared,
        options,
        bundle,
        split,
        resolver,
        calibration_files,
        frozen_threshold,
    )
}

/// Run the real in-process evaluator from a verified package projection,
/// carrying its linked projection provenance into the evaluator provenance.
///
/// Preflight verifies the original package/proof binding and linked projection
/// identity before the pipeline or any content resolution.
pub fn run_package_evaluation(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
    projected: &mut ProjectedPackage,
    split: Split,
    calibration_files: Option<&CalibrationFileBinding>,
    frozen_threshold: Option<&FrozenThresholdInput>,
) -> Result<EvaluationReport, DetectionError> {
    if projected.bundle().package_projection.is_none() {
        return Err(bridge_error(
            "evaluation_package_projection_missing",
            "package evaluation requires a linked package projection",
        ));
    }
    projected
        .verify_linked_projection()
        .map_err(bundle_validation_error)?;
    let (bundle, resolver) = projected.as_mut_parts();
    run_evaluation_internal(
        prepared,
        options,
        bundle,
        split,
        resolver,
        calibration_files,
        frozen_threshold,
    )
}

fn bundle_validation_error(error: homework_datasets::DatasetError) -> DetectionError {
    let reason = match error {
        homework_datasets::DatasetError::Unauthorized => "unauthorized",
        homework_datasets::DatasetError::SplitLeakage => "split_leakage",
        homework_datasets::DatasetError::InvalidInput(reason) => reason,
    };
    DetectionError {
        code: "evaluation_bundle_invalid".to_owned(),
        message: format!("evaluation bundle validation failed: {reason}"),
    }
}

fn run_evaluation_internal(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut dyn AuthorizedContentResolver,
    calibration_files: Option<&CalibrationFileBinding>,
    frozen_threshold: Option<&FrozenThresholdInput>,
) -> Result<EvaluationReport, DetectionError> {
    verify_evaluation_preflight(prepared, bundle, split, options.recall_reference)?;
    verify_calibration_options_binding(&options, calibration_files)?;
    let loaded_calibration = preflight_calibration(&options, calibration_files, frozen_threshold)?;

    let calibration = options.calibration;
    let threshold_policy = options.threshold_policy;
    let recall_reference = options.recall_reference;
    let output = run_pipeline(prepared, options)?;

    let mut verified_content: BTreeMap<VerifiedContentKey, Vec<u8>> = BTreeMap::new();
    let input = EvaluationInput::new_capturing(
        prepared,
        &output,
        bundle,
        split,
        resolver,
        recall_reference,
        &mut verified_content,
    )?;

    let mut provenance = evaluator_provenance_strings(&input, calibration, threshold_policy);
    provenance.insert("evaluation_scope".to_owned(), "development_only".to_owned());
    provenance.insert("locked_test".to_owned(), "false".to_owned());
    if let Some(loaded) = &loaded_calibration {
        for (key, value) in &loaded.provenance {
            provenance.insert(key.clone(), value.clone());
        }
    }
    add_coverage_provenance(&mut provenance, &input);

    evaluate_with_python(&input, verified_content, loaded_calibration, provenance)
}

/// Verified Python calibration object loaded by A's loader before the pipeline.
struct LoadedCalibration {
    calibrator: Py<PyAny>,
    frozen_threshold: Option<Py<PyAny>>,
    provenance: BTreeMap<String, String>,
}

fn verify_calibration_options_binding(
    options: &PipelineOptions<'_>,
    calibration_files: Option<&CalibrationFileBinding>,
) -> Result<(), DetectionError> {
    match (options.calibration, calibration_files) {
        (CalibrationInput::Absent, None) => Ok(()),
        (CalibrationInput::Supplied { .. }, None) => Err(bridge_error(
            "calibration_identity_unverified",
            "supplied calibration requires a verified calibration file binding and separate quality report",
        )),
        (CalibrationInput::Absent, Some(_)) => Err(bridge_error(
            "calibration_provenance_mismatch",
            "calibration files were supplied without calibration options and a declared calibration version",
        )),
        (CalibrationInput::Supplied { provenance, .. }, Some(binding)) => {
            validate_calibration_binding(
                options.manifest.versions.calibration_version.as_deref(),
                options.calibration,
            )?;
            if binding.expected_artifact_sha256 != provenance.artifact_sha256 {
                return Err(bridge_error(
                    "calibration_provenance_mismatch",
                    "trusted calibration artifact hash does not match calibration provenance",
                ));
            }
            match (
                &binding.quality_report_path,
                &binding.expected_quality_report_sha256,
            ) {
                (Some(_), None) => {
                    return Err(bridge_error(
                        "missing_expected_report_sha256",
                        "quality report path requires a trusted SHA-256",
                    ));
                }
                (None, Some(_)) => {
                    return Err(bridge_error(
                        "missing_calibration_report",
                        "trusted quality report SHA-256 requires a report path",
                    ));
                }
                _ => {}
            }
            for loaded in options.loaded_artifacts {
                if loaded.role == LoadedArtifactRole::Calibration
                    && (loaded.artifact_id != provenance.artifact_id
                        || loaded.artifact_sha256 != provenance.artifact_sha256
                        || loaded.version != provenance.version)
                {
                    return Err(bridge_error(
                        "replay_artifact_mismatch",
                        "declared loaded calibration artifact does not match calibration provenance",
                    ));
                }
            }
            Ok(())
        }
    }
}

fn preflight_calibration(
    options: &PipelineOptions<'_>,
    calibration_files: Option<&CalibrationFileBinding>,
    frozen_threshold: Option<&FrozenThresholdInput>,
) -> Result<Option<LoadedCalibration>, DetectionError> {
    let Some(binding) = calibration_files else {
        if frozen_threshold.is_some() {
            return Err(bridge_error(
                "invalid_frozen_threshold",
                "frozen threshold requires a verified calibration artifact and quality report",
            ));
        }
        return Ok(None);
    };
    let CalibrationInput::Supplied {
        artifact,
        provenance,
    } = options.calibration
    else {
        return Err(bridge_error(
            "calibration_provenance_mismatch",
            "calibration files were supplied without calibration options",
        ));
    };
    let artifact_path = binding.artifact_path.to_str().ok_or_else(|| {
        bridge_error(
            "calibration_binding_invalid",
            "calibration artifact path is not valid UTF-8",
        )
    })?;
    let report_path = match &binding.quality_report_path {
        Some(path) => Some(path.to_str().ok_or_else(|| {
            bridge_error(
                "calibration_binding_invalid",
                "calibration quality report path is not valid UTF-8",
            )
        })?),
        None => None,
    };
    if let Some(threshold) = frozen_threshold {
        if !threshold.raw_score_threshold.is_finite()
            || !threshold.target_precision.is_finite()
            || threshold.target_precision <= 0.0
            || threshold.target_precision > 1.0
            || threshold.calibration_artifact_id.is_empty()
            || threshold.calibration_artifact_sha256.is_empty()
        {
            return Err(bridge_error(
                "invalid_frozen_threshold",
                "frozen threshold fields are invalid",
            ));
        }
        if threshold.calibration_artifact_id != provenance.artifact_id
            || threshold.calibration_artifact_sha256 != provenance.artifact_sha256
        {
            return Err(bridge_error(
                "calibration_mismatch",
                "frozen threshold calibration identity does not match the supplied calibration artifact",
            ));
        }
    }

    if binding.scorer_path.is_some() && binding.expected_scorer_sha256.is_none() {
        return Err(bridge_error(
            "missing_expected_scorer_sha256",
            "scorer file binding requires its expected scorer SHA-256",
        ));
    }
    let expected_artifact_sha256 = binding.expected_artifact_sha256.as_str();
    let expected_report_sha256 = binding.expected_quality_report_sha256.as_deref();
    let pipeline_scorer = options
        .model
        .map(|model| crate::model::ModelBoundary::verified_identity(model))
        .and_then(|identity| identity.scorer);
    let (expected_scorer_artifact_id, expected_scorer_sha256, scorer_path) = match &pipeline_scorer
    {
        Some((artifact_id, artifact_sha256, _)) => {
            if let Some(binding_sha256) = &binding.expected_scorer_sha256 {
                if binding_sha256 != artifact_sha256 {
                    return Err(bridge_error(
                        "calibration_provenance_mismatch",
                        "trusted scorer hash does not match the loaded pipeline scorer identity",
                    ));
                }
            }
            let scorer_path = match &binding.scorer_path {
                Some(path) => Some(path.to_str().ok_or_else(|| {
                    bridge_error(
                        "calibration_binding_invalid",
                        "calibration scorer path is not valid UTF-8",
                    )
                })?),
                None => None,
            };
            (
                Some(artifact_id.as_str()),
                Some(artifact_sha256.as_str()),
                scorer_path,
            )
        }
        None => (None, None, None),
    };
    Python::initialize();
    Python::attach(|py| -> Result<Option<LoadedCalibration>, DetectionError> {
        let module = import_model(py).map_err(|_| unexpected_python_error())?;
        let base_error = module
            .getattr("ModelError")
            .map_err(|_| unexpected_python_error())?;
        let base = &base_error;
        let loader = module
            .getattr("load_verified_calibration")
            .map_err(|_| unexpected_python_error())?;
        let threshold_object = match frozen_threshold {
            Some(threshold) => Some(build_frozen_threshold_mapping(py, base, threshold)?),
            None => None,
        };

        let kwargs = PyDict::new(py);
        set_optional_string_kwarg(
            py,
            base,
            &kwargs,
            "expected_artifact_sha256",
            Some(expected_artifact_sha256),
        )?;
        set_optional_string_kwarg(py, base, &kwargs, "report_path", report_path)?;
        set_optional_string_kwarg(
            py,
            base,
            &kwargs,
            "expected_report_sha256",
            expected_report_sha256,
        )?;
        set_optional_string_kwarg(py, base, &kwargs, "scorer_path", scorer_path)?;
        set_optional_string_kwarg(
            py,
            base,
            &kwargs,
            "expected_scorer_sha256",
            expected_scorer_sha256,
        )?;
        set_optional_string_kwarg(
            py,
            base,
            &kwargs,
            "expected_scorer_artifact_id",
            expected_scorer_artifact_id,
        )?;
        if let Some(threshold) = &threshold_object {
            py_try!(py, base, kwargs.set_item("threshold", threshold));
        }
        let verified = match loader.call((artifact_path,), Some(&kwargs)) {
            Ok(value) => value,
            Err(error) => {
                if let Some(code) = python_model_error_code(py, &error, base) {
                    if is_report_verification_error(&code) {
                        let fallback = PyDict::new(py);
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_artifact_sha256",
                            Some(expected_artifact_sha256),
                        )?;
                        set_optional_string_kwarg(py, base, &fallback, "report_path", None)?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_report_sha256",
                            None,
                        )?;
                        set_optional_string_kwarg(py, base, &fallback, "scorer_path", scorer_path)?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_scorer_sha256",
                            expected_scorer_sha256,
                        )?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_scorer_artifact_id",
                            expected_scorer_artifact_id,
                        )?;
                        loader
                            .call((artifact_path,), Some(&fallback))
                            .map_err(|error| map_python_error(py, error, base))?
                    } else if code == "calibration_quality_unavailable"
                        && threshold_object.is_some()
                    {
                        let fallback = PyDict::new(py);
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_artifact_sha256",
                            Some(expected_artifact_sha256),
                        )?;
                        set_optional_string_kwarg(py, base, &fallback, "report_path", report_path)?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_report_sha256",
                            expected_report_sha256,
                        )?;
                        set_optional_string_kwarg(py, base, &fallback, "scorer_path", scorer_path)?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_scorer_sha256",
                            expected_scorer_sha256,
                        )?;
                        set_optional_string_kwarg(
                            py,
                            base,
                            &fallback,
                            "expected_scorer_artifact_id",
                            expected_scorer_artifact_id,
                        )?;
                        loader
                            .call((artifact_path,), Some(&fallback))
                            .map_err(|error| map_python_error(py, error, base))?
                    } else {
                        return Err(map_python_error(py, error, base));
                    }
                } else {
                    return Err(map_python_error(py, error, base));
                }
            }
        };

        let calibrator_object = verified
            .getattr("calibrator")
            .map_err(|error| map_python_error(py, error, base))?;
        let verified_artifact_id: String = verified
            .getattr("artifact_id")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, base))?;
        let verified_artifact_sha256: String = verified
            .getattr("artifact_sha256")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, base))?;
        if verified_artifact_id != provenance.artifact_id
            || verified_artifact_sha256 != provenance.artifact_sha256
        {
            return Err(bridge_error(
                "calibration_provenance_mismatch",
                "verified calibration file identity does not match calibration provenance",
            ));
        }
        let py_artifact = calibrator_object
            .getattr("artifact")
            .map_err(|error| map_python_error(py, error, base))?;
        compare_loaded_calibration_artifact(py, &py_artifact, base, artifact)?;

        let quality_status: String = verified
            .getattr("quality_status")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, base))?;
        let scorer_status: String = verified
            .getattr("scorer_status")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, base))?;
        if scorer_status != "verified"
            && scorer_status != "unavailable"
            && scorer_status != "mismatch"
        {
            return Err(bridge_error(
                "invalid_calibration_report",
                "verified calibration loader returned an unexpected scorer status",
            ));
        }
        if quality_status == "verified" && scorer_status != "verified" {
            return Err(bridge_error(
                "invalid_calibration_report",
                "verified calibration quality requires a verified scorer binding",
            ));
        }
        let loaded_scorer_id =
            optional_python_attr_string(py, &verified, base, "scorer_artifact_id")?;
        let loaded_scorer_sha256 =
            optional_python_attr_string(py, &verified, base, "scorer_artifact_sha256")?;
        let loaded_scorer_schema =
            optional_python_attr_string(py, &verified, base, "scorer_schema")?;
        if scorer_status == "verified" {
            let Some((model_scorer_id, model_scorer_sha256, _)) = &pipeline_scorer else {
                return Err(bridge_error(
                    "calibration_provenance_mismatch",
                    "verified scorer binding has no loaded pipeline scorer identity",
                ));
            };
            if loaded_scorer_id.as_deref() != Some(model_scorer_id.as_str())
                || loaded_scorer_sha256.as_deref() != Some(model_scorer_sha256.as_str())
            {
                return Err(bridge_error(
                    "calibration_provenance_mismatch",
                    "verified scorer identity does not match the loaded pipeline scorer identity",
                ));
            }
            if loaded_scorer_schema
                .as_deref()
                .map_or(true, |schema| schema.is_empty())
            {
                return Err(bridge_error(
                    "invalid_calibration_report",
                    "verified scorer binding is missing its schema",
                ));
            }
        }
        let raw_threshold_status: String = verified
            .getattr("threshold_status")
            .and_then(|value| value.extract())
            .map_err(|error| map_python_error(py, error, base))?;
        if quality_status != "verified" && quality_status != "unavailable" {
            return Err(bridge_error(
                "invalid_calibration_report",
                "verified calibration loader returned an unexpected quality status",
            ));
        }
        if raw_threshold_status != "not_provided"
            && raw_threshold_status != "verified"
            && raw_threshold_status != "unavailable"
        {
            return Err(bridge_error(
                "invalid_frozen_threshold",
                "verified calibration loader returned an unexpected threshold status",
            ));
        }
        let threshold_status = if raw_threshold_status == "not_provided" {
            "unavailable".to_owned()
        } else {
            raw_threshold_status
        };
        if threshold_status == "verified" && quality_status != "verified" {
            return Err(bridge_error(
                "invalid_frozen_threshold",
                "verified threshold status requires verified calibration quality",
            ));
        }
        let report_sha256 = match verified
            .getattr("report_sha256")
            .map_err(|error| map_python_error(py, error, base))?
        {
            value if value.is_none() => None,
            value => Some(
                value
                    .extract::<String>()
                    .map_err(|error| map_python_error(py, error, base))?,
            ),
        };
        let report = verified
            .getattr("report")
            .map_err(|error| map_python_error(py, error, base))?;
        if !report.is_none() {
            let report_artifact_id: String = report
                .getattr("artifact_id")
                .and_then(|value| value.extract())
                .map_err(|error| map_python_error(py, error, base))?;
            let report_artifact_sha256: String = report
                .getattr("artifact_sha256")
                .and_then(|value| value.extract())
                .map_err(|error| map_python_error(py, error, base))?;
            if report_artifact_id != verified_artifact_id
                || report_artifact_sha256 != verified_artifact_sha256
            {
                return Err(bridge_error(
                    "calibration_report_artifact_mismatch",
                    "verified quality report does not match the verified calibration artifact",
                ));
            }
        }
        let frozen_object = verified
            .getattr("frozen_threshold")
            .map_err(|error| map_python_error(py, error, base))?;
        let frozen_threshold_object = if threshold_status == "verified" {
            if frozen_object.is_none() {
                return Err(bridge_error(
                    "invalid_frozen_threshold",
                    "verified threshold status is missing its threshold object",
                ));
            }
            Some(frozen_object.unbind())
        } else {
            if !frozen_object.is_none() {
                return Err(bridge_error(
                    "invalid_frozen_threshold",
                    "unexpected unverified frozen threshold object",
                ));
            }
            if let Some(threshold) = frozen_threshold {
                let object = build_frozen_threshold_object(py, base, &module, threshold)?;
                Some(object.unbind())
            } else {
                None
            }
        };
        let mut loaded_provenance = extract_string_map(
            &verified
                .getattr("provenance")
                .map_err(|error| map_python_error(py, error, base))?,
        )?;
        loaded_provenance.insert("calibration_quality_status".to_owned(), quality_status);
        loaded_provenance.insert(
            "calibration_scorer_status".to_owned(),
            scorer_status.clone(),
        );
        loaded_provenance.insert("calibration_threshold_status".to_owned(), threshold_status);
        if let Some(id) = loaded_scorer_id {
            loaded_provenance.insert("scorer_artifact_id".to_owned(), id);
        }
        if let Some(sha) = loaded_scorer_sha256 {
            loaded_provenance.insert("scorer_artifact_sha256".to_owned(), sha);
        }
        if let Some(schema) = loaded_scorer_schema {
            loaded_provenance.insert("scorer_schema".to_owned(), schema);
        }
        if let Some(sha) = report_sha256 {
            loaded_provenance.insert("calibration_quality_report_sha256".to_owned(), sha);
        }
        Ok(Some(LoadedCalibration {
            calibrator: calibrator_object.unbind(),
            frozen_threshold: frozen_threshold_object,
            provenance: loaded_provenance,
        }))
    })
}

fn compare_loaded_calibration_artifact(
    py: Python<'_>,
    py_artifact: &Bound<'_, PyAny>,
    base: &Bound<'_, PyAny>,
    expected: &crate::policy::CalibrationArtifact,
) -> Result<(), DetectionError> {
    let mismatch = || {
        bridge_error(
            "calibration_provenance_mismatch",
            "verified calibration artifact does not match supplied calibration options",
        )
    };
    let to_dict = py_artifact
        .call_method0("to_dict")
        .map_err(|error| map_python_error(py, error, base))?;
    let dict = cast_dict(&to_dict)?;
    for (name, expected_value) in [
        ("schema", expected.schema.as_str()),
        ("artifact_id", expected.artifact_id.as_str()),
        ("version", expected.version.as_str()),
        ("target", expected.target.as_str()),
        (
            "reference_population",
            expected.reference_population.as_str(),
        ),
    ] {
        if required_string(&required_item(dict, name)?)? != expected_value {
            return Err(mismatch());
        }
    }
    if !close_enough(
        required_f64(&required_item(dict, "base_rate")?)?,
        expected.base_rate,
    ) {
        return Err(mismatch());
    }
    for (name, expected_value) in [
        ("min_positives", expected.min_positives),
        ("min_negatives", expected.min_negatives),
        ("min_groups", expected.min_groups),
    ] {
        if required_u64(&required_item(dict, name)?)? != expected_value {
            return Err(mismatch());
        }
    }
    if !close_enough(
        required_f64(&required_item(dict, "uncertainty_z")?)?,
        expected.uncertainty_z,
    ) {
        return Err(mismatch());
    }
    match optional_item(dict, "global_params")? {
        Some(value) if !value.is_none() => {
            let Some(expected_params) = &expected.global_params else {
                return Err(mismatch());
            };
            let params = cast_dict(&value)?;
            if !close_enough(
                required_f64(&required_item(params, "slope")?)?,
                expected_params.slope,
            ) || !close_enough(
                required_f64(&required_item(params, "intercept")?)?,
                expected_params.intercept,
            ) {
                return Err(mismatch());
            }
        }
        _ => {
            if expected.global_params.is_some() {
                return Err(mismatch());
            }
        }
    }
    let strata_params_object = required_item(dict, "strata_params")?;
    let strata_params = cast_dict(&strata_params_object)?;
    let mut seen_strata = BTreeSet::new();
    for (key, value) in strata_params.iter() {
        let key = required_string(&key)?;
        let Some(expected_params) = expected.strata_params.get(&key) else {
            return Err(mismatch());
        };
        if !seen_strata.insert(key) {
            return Err(mismatch());
        }
        let params = cast_dict(&value)?;
        if !close_enough(
            required_f64(&required_item(params, "slope")?)?,
            expected_params.slope,
        ) || !close_enough(
            required_f64(&required_item(params, "intercept")?)?,
            expected_params.intercept,
        ) {
            return Err(mismatch());
        }
    }
    if seen_strata.len() != expected.strata_params.len() {
        return Err(mismatch());
    }
    let records = required_item(dict, "support_records")?;
    let mut seen_records = BTreeSet::new();
    for item in records.try_iter().map_err(|_| report_invalid())? {
        let item = item.map_err(|_| report_invalid())?;
        let record = cast_dict(&item)?;
        let key = required_string(&required_item(record, "key")?)?;
        let Some(expected_record) = expected
            .support_records
            .iter()
            .find(|record| record.key == key)
        else {
            return Err(mismatch());
        };
        if !seen_records.insert(key) {
            return Err(mismatch());
        }
        for (name, expected_value) in [
            ("fit_positives", expected_record.fit_positives),
            ("fit_negatives", expected_record.fit_negatives),
            ("fit_groups", expected_record.fit_groups),
            ("check_positives", expected_record.check_positives),
            ("check_negatives", expected_record.check_negatives),
            ("check_groups", expected_record.check_groups),
        ] {
            if required_u64(&required_item(record, name)?)? != expected_value {
                return Err(mismatch());
            }
        }
        if required_bool(&required_item(record, "supported")?)? != expected_record.supported {
            return Err(mismatch());
        }
        let actual_reason = match optional_item(record, "reason")? {
            Some(value) if !value.is_none() => Some(required_string(&value)?),
            _ => None,
        };
        if actual_reason != expected_record.reason {
            return Err(mismatch());
        }
    }
    if seen_records.len() != expected.support_records.len() {
        return Err(mismatch());
    }
    if extract_string_sequence(&required_item(dict, "stratum_names")?)? != expected.stratum_names {
        return Err(mismatch());
    }
    let applicability_object = required_item(dict, "applicability")?;
    let applicability = cast_dict(&applicability_object)?;
    let mut seen_applicability = BTreeSet::new();
    for (key, value) in applicability.iter() {
        let key = required_string(&key)?;
        let Some(expected_range) = expected.applicability.get(&key) else {
            return Err(mismatch());
        };
        if !seen_applicability.insert(key) {
            return Err(mismatch());
        }
        let mut bounds = Vec::new();
        for item in value.try_iter().map_err(|_| report_invalid())? {
            let item = item.map_err(|_| report_invalid())?;
            bounds.push(required_f64(&item)?);
        }
        if bounds.len() != 2
            || !close_enough(bounds[0], expected_range.lower)
            || !close_enough(bounds[1], expected_range.upper)
        {
            return Err(mismatch());
        }
    }
    if seen_applicability.len() != expected.applicability.len() {
        return Err(mismatch());
    }
    Ok(())
}

fn close_enough(left: f64, right: f64) -> bool {
    left.is_finite() && right.is_finite() && (left - right).abs() <= 1e-12
}

fn build_frozen_threshold_mapping<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    threshold: &FrozenThresholdInput,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let dict = PyDict::new(py);
    py_try!(
        py,
        base,
        dict.set_item("raw_score_threshold", threshold.raw_score_threshold)
    );
    py_try!(
        py,
        base,
        dict.set_item("target_precision", threshold.target_precision)
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_artifact_id",
            threshold.calibration_artifact_id.as_str()
        )
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_artifact_sha256",
            threshold.calibration_artifact_sha256.as_str()
        )
    );
    let provenance = build_string_map(py, base, &threshold.provenance)?;
    py_try!(py, base, dict.set_item("provenance", &provenance));
    Ok(dict)
}

fn set_optional_string_kwarg<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyDict>,
    key: &str,
    value: Option<&str>,
) -> Result<(), DetectionError> {
    match value {
        Some(value) => {
            py_try!(py, base, kwargs.set_item(key, value));
        }
        None => {
            py_try!(py, base, kwargs.set_item(key, py.None()));
        }
    }
    Ok(())
}

fn optional_python_attr_string(
    py: Python<'_>,
    object: &Bound<'_, PyAny>,
    base: &Bound<'_, PyAny>,
    name: &str,
) -> Result<Option<String>, DetectionError> {
    let value = object
        .getattr(name)
        .map_err(|error| map_python_error(py, error, base))?;
    if value.is_none() {
        Ok(None)
    } else {
        value
            .extract::<String>()
            .map(Some)
            .map_err(|error| map_python_error(py, error, base))
    }
}

fn build_frozen_threshold_object<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    threshold: &FrozenThresholdInput,
) -> Result<Bound<'py, PyAny>, DetectionError> {
    let threshold_class = py_try!(py, base, module.getattr("FrozenThreshold"));
    let kwargs = build_frozen_threshold_mapping(py, base, threshold)?;
    call_with_kwargs(py, base, &threshold_class, &kwargs)
}

fn python_model_error_code(
    py: Python<'_>,
    error: &PyErr,
    model_error_base: &Bound<'_, PyAny>,
) -> Option<String> {
    let value = error.value(py);
    let any = value.as_any();
    if !any.is_instance(model_error_base).unwrap_or(false) {
        return None;
    }
    any.getattr("code")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
}

fn is_report_verification_error(code: &str) -> bool {
    matches!(
        code,
        "missing_calibration_report"
            | "missing_expected_report_sha256"
            | "calibration_report_hash_mismatch"
            | "invalid_calibration_report"
            | "calibration_report_artifact_mismatch"
            | "calibration_report_provenance_mismatch"
    )
}

fn bridge_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

/// Callable handed to Python as `file_content_resolver`. It answers only the
/// exact verified `(example_id, side, file_id, content_sha256)` references
/// captured by the projection and is dropped with the evaluator run.
#[pyclass]
struct VerifiedFileResolver {
    files: BTreeMap<(String, String, String, String), Vec<u8>>,
}

#[pymethods]
impl VerifiedFileResolver {
    fn __call__(&self, py: Python<'_>, reference: &Bound<'_, PyAny>) -> PyResult<Py<PyBytes>> {
        let example_id: String = reference.getattr("example_id")?.extract()?;
        let side: String = reference.getattr("side")?.extract()?;
        let file_id: String = reference.getattr("file_id")?.extract()?;
        let content_sha256: String = reference.getattr("content_sha256")?.extract()?;
        match self.files.get(&(example_id, side, file_id, content_sha256)) {
            Some(bytes) => Ok(PyBytes::new(py, bytes).unbind()),
            None => Err(pyo3::exceptions::PyValueError::new_err(
                "unverified content reference",
            )),
        }
    }
}

fn evaluate_with_python(
    input: &EvaluationInput<'_>,
    verified_content: BTreeMap<VerifiedContentKey, Vec<u8>>,
    calibration: Option<LoadedCalibration>,
    provenance: BTreeMap<String, String>,
) -> Result<EvaluationReport, DetectionError> {
    let files: BTreeMap<(String, String, String, String), Vec<u8>> = verified_content
        .into_iter()
        .map(|((example_id, side, file_id, content_sha256), bytes)| {
            (
                (
                    example_id,
                    exchange_side_name(side).to_owned(),
                    file_id,
                    content_sha256,
                ),
                bytes,
            )
        })
        .collect();

    Python::initialize();
    Python::attach(|py| -> Result<EvaluationReport, DetectionError> {
        let module = match import_model(py) {
            Ok(module) => module,
            Err(_) => return Err(unexpected_python_error()),
        };
        let model_error_base = match module.getattr("ModelError") {
            Ok(value) => value,
            Err(_) => return Err(unexpected_python_error()),
        };
        let base = &model_error_base;

        let examples_list = build_examples(py, base, &module, input)?;
        let metadata_dict = build_companion_metadata(py, base, &module, input)?;
        let strata_dict = build_strata(py, base, input)?;
        let calibration_strata_dict = build_calibration_strata(py, base, input)?;
        let pair_joins_dict = build_pair_joins(py, base, &module, input)?;
        let gold_spans_dict = build_spans(py, base, &module, &input.gold_spans, None)?;
        let predicted_spans_dict = build_spans(
            py,
            base,
            &module,
            &input.predicted_spans,
            Some(&input.candidate_evaluated_ids),
        )?;
        let raw_scores_dict = build_raw_scores(py, base, input)?;
        let input_exclusions_dict = build_input_exclusions(py, base, input)?;
        let coverage_ledger_dict = build_coverage_ledger(py, base, input)?;
        let split_proof_dict = build_split_proof(py, base, input.split_proof)?;

        let replay_provenance = replay_provenance_strings(input);
        let replay_dict = build_string_map(py, base, &replay_provenance)?;
        let provenance_dict = build_string_map(py, base, &provenance)?;

        let (calibrator_object, frozen_threshold_object) = match &calibration {
            Some(loaded) => (
                Some(loaded.calibrator.bind(py)),
                loaded.frozen_threshold.as_ref().map(|value| value.bind(py)),
            ),
            None => (None, None),
        };

        let resolver_object = match Py::new(py, VerifiedFileResolver { files }) {
            Ok(object) => object.into_any(),
            Err(error) => return Err(map_python_error(py, error, base)),
        };

        let context_kwargs = PyDict::new(py);
        py_try!(
            py,
            base,
            context_kwargs.set_item("raw_scores", &raw_scores_dict)
        );
        py_try!(py, base, context_kwargs.set_item("strata", &strata_dict));
        py_try!(
            py,
            base,
            context_kwargs.set_item("calibration_strata", &calibration_strata_dict)
        );
        if let Some(frozen_threshold) = frozen_threshold_object {
            py_try!(
                py,
                base,
                context_kwargs.set_item("frozen_threshold", frozen_threshold)
            );
        }
        py_try!(
            py,
            base,
            context_kwargs.set_item("gold_spans", &gold_spans_dict)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("predicted_spans", &predicted_spans_dict)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("file_content_resolver", &resolver_object)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("mode", comparison_mode_name(input.coverage.mode))
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("coverage_ledger", &coverage_ledger_dict)
        );

        let candidate_ids = py_try!(
            py,
            base,
            PyFrozenSet::new(py, input.candidate_evaluated_ids.iter().copied())
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("candidate_evaluated_ids", &candidate_ids)
        );
        match &input.exhaustive_reference_ids {
            Some(ids) => {
                let reference_ids = py_try!(py, base, PyFrozenSet::new(py, ids.iter().copied()));
                py_try!(
                    py,
                    base,
                    context_kwargs.set_item("exhaustive_reference_ids", &reference_ids)
                );
            }
            None => {
                py_try!(
                    py,
                    base,
                    context_kwargs.set_item("exhaustive_reference_ids", py.None())
                );
            }
        }
        let fully_explained_ids = py_try!(
            py,
            base,
            PyFrozenSet::new(py, input.fully_explained_ids.iter().copied())
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("fully_explained_ids", &fully_explained_ids)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("split_proof", &split_proof_dict)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("pair_joins", &pair_joins_dict)
        );
        let not_evaluated_ids = py_try!(
            py,
            base,
            PyFrozenSet::new(py, input.not_evaluated_ids.iter().copied())
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("not_evaluated_ids", &not_evaluated_ids)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("content_snapshot_digest", input.input_snapshot_sha256)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("replay_provenance", &replay_dict)
        );
        py_try!(
            py,
            base,
            context_kwargs.set_item("input_exclusions", &input_exclusions_dict)
        );

        let context_class = py_try!(py, base, module.getattr("EvaluationContext"));
        let context = call_with_kwargs(py, base, &context_class, &context_kwargs)?;
        let evaluator_class = py_try!(py, base, module.getattr("ModelEvaluator"));
        let evaluator_kwargs = PyDict::new(py);
        py_try!(py, base, evaluator_kwargs.set_item("context", &context));
        py_try!(
            py,
            base,
            evaluator_kwargs.set_item("provenance", &provenance_dict)
        );
        if let Some(calibrator) = calibrator_object {
            py_try!(
                py,
                base,
                evaluator_kwargs.set_item("calibrator", calibrator)
            );
        }
        let evaluator = call_with_kwargs(py, base, &evaluator_class, &evaluator_kwargs)?;
        let report = py_try!(
            py,
            base,
            evaluator.call_method1("evaluate", (examples_list, metadata_dict))
        );
        extract_report(py, &report)
    })
}

fn import_model<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyModule>> {
    match PyModule::import(py, "homework_model") {
        Ok(module) => Ok(module),
        Err(original) => {
            if add_default_model_path(py)? {
                PyModule::import(py, "homework_model").map_err(|_| original)
            } else {
                Err(original)
            }
        }
    }
}

fn add_default_model_path(py: Python<'_>) -> PyResult<bool> {
    let candidate = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/src");
    if !candidate.is_dir() {
        return Ok(false);
    }
    let rendered = candidate
        .canonicalize()
        .unwrap_or(candidate)
        .to_string_lossy()
        .into_owned();
    let sys = PyModule::import(py, "sys")?;
    let path = sys.getattr("path")?;
    let present = path
        .call_method1("__contains__", (rendered.as_str(),))?
        .extract::<bool>()?;
    if !present {
        path.call_method1("insert", (0usize, rendered.as_str()))?;
    }
    Ok(true)
}

fn unexpected_python_error() -> DetectionError {
    DetectionError {
        code: "unexpected_python_exception".to_owned(),
        message: "unexpected Python exception".to_owned(),
    }
}

fn report_invalid() -> DetectionError {
    DetectionError {
        code: "evaluation_report_invalid".to_owned(),
        message: "Python evaluator returned an unexpected report shape".to_owned(),
    }
}

fn internal_projection_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn map_python_error(
    py: Python<'_>,
    error: PyErr,
    model_error_base: &Bound<'_, PyAny>,
) -> DetectionError {
    if let Some(interrupt) = interrupt_error(py, &error) {
        return interrupt;
    }
    let value = error.value(py).as_any();
    let is_model_error = value.is_instance(model_error_base).unwrap_or(false);
    if !is_model_error {
        return unexpected_python_error();
    }
    let code = value
        .getattr("code")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| "model_error".to_owned());
    let message = value
        .getattr("message")
        .ok()
        .and_then(|value| value.extract::<String>().ok())
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| "model operation failed".to_owned());
    DetectionError { code, message }
}

fn interrupt_error(py: Python<'_>, error: &PyErr) -> Option<DetectionError> {
    if error.is_instance_of::<PyKeyboardInterrupt>(py) {
        return Some(DetectionError {
            code: "python_interrupted".to_owned(),
            message: "Python interpreter interrupted".to_owned(),
        });
    }
    if error.is_instance_of::<PySystemExit>(py) {
        return Some(DetectionError {
            code: "python_exit_requested".to_owned(),
            message: "Python interpreter requested exit".to_owned(),
        });
    }
    None
}

fn call_with_kwargs<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    class: &Bound<'py, PyAny>,
    kwargs: &Bound<'py, PyDict>,
) -> Result<Bound<'py, PyAny>, DetectionError> {
    class
        .call((), Some(kwargs))
        .map_err(|error| map_python_error(py, error, base))
}

fn build_examples<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyList>, DetectionError> {
    let example_class = py_try!(py, base, module.getattr("DatasetExample"));
    let label_class = py_try!(py, base, module.getattr("Label"));
    let split_class = py_try!(py, base, module.getattr("Split"));
    let examples = PyList::empty(py);
    for example in &input.examples {
        let label = py_try!(py, base, label_class.call1((example.label.as_str(),)));
        let split = py_try!(py, base, split_class.call1((example.split.as_str(),)));
        let kwargs = PyDict::new(py);
        py_try!(py, base, kwargs.set_item("example_id", example.example_id));
        py_try!(py, base, kwargs.set_item("left_id", example.left_id));
        py_try!(py, base, kwargs.set_item("right_id", example.right_id));
        py_try!(py, base, kwargs.set_item("label", &label));
        py_try!(py, base, kwargs.set_item("split", &split));
        py_try!(
            py,
            base,
            kwargs.set_item("source_group_id", example.source_group_id)
        );
        let instance = call_with_kwargs(py, base, &example_class, &kwargs)?;
        py_try!(py, base, examples.append(instance));
    }
    Ok(examples)
}

fn build_companion_metadata<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let metadata_class = py_try!(py, base, module.getattr("CompanionMetadata"));
    let hard_negative_class = py_try!(py, base, module.getattr("HardNegativeClass"));
    let metadata_dict = PyDict::new(py);
    for example in &input.examples {
        let metadata = input
            .metadata
            .get(example.example_id)
            .copied()
            .ok_or_else(|| {
                internal_projection_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing companion metadata",
                )
            })?;
        let kwargs = PyDict::new(py);
        match &metadata.hard_negative_class {
            Some(class) => {
                let member = py_try!(py, base, hard_negative_class.call1(((*class).as_str(),)));
                py_try!(py, base, kwargs.set_item("hard_negative_class", &member));
            }
            None => {
                py_try!(py, base, kwargs.set_item("hard_negative_class", py.None()));
            }
        }
        py_try!(py, base, kwargs.set_item("synthetic", metadata.synthetic));
        py_try!(
            py,
            base,
            kwargs.set_item("adjudication_id", metadata.adjudication_id.as_str())
        );
        py_try!(
            py,
            base,
            kwargs.set_item("component_id", metadata.component_id.as_str())
        );
        let instance = call_with_kwargs(py, base, &metadata_class, &kwargs)?;
        py_try!(
            py,
            base,
            metadata_dict.set_item(example.example_id, instance)
        );
    }
    Ok(metadata_dict)
}

fn build_strata<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let strata_dict = PyDict::new(py);
    for example in &input.examples {
        let stratum = input
            .strata
            .get(example.example_id)
            .copied()
            .ok_or_else(|| {
                internal_projection_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing strata tags",
                )
            })?;
        let entry = PyDict::new(py);
        set_stratum_tag(py, base, &entry, "modality", stratum.modality.as_deref())?;
        set_stratum_tag(py, base, &entry, "language", stratum.language.as_deref())?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "length_regime",
            stratum.length_regime.as_deref(),
        )?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "cohort_size_regime",
            stratum.cohort_size_regime.as_deref(),
        )?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "group_size_regime",
            stratum.group_size_regime.as_deref(),
        )?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "assignment_family",
            stratum.assignment_family.as_deref(),
        )?;
        py_try!(py, base, strata_dict.set_item(example.example_id, &entry));
    }
    Ok(strata_dict)
}

fn set_stratum_tag(
    py: Python<'_>,
    base: &Bound<'_, PyAny>,
    entry: &Bound<'_, PyDict>,
    name: &'static str,
    value: Option<&str>,
) -> Result<(), DetectionError> {
    if let Some(value) = value {
        py_try!(py, base, entry.set_item(name, value));
    }
    Ok(())
}

/// Canonical calibration stratum keys (`modality`, `language`, `length`,
/// `cohort_size`, `group_size`, `assignment_family`) kept separate from
/// reporting slice keys.
fn build_calibration_strata<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let strata_dict = PyDict::new(py);
    for example in &input.examples {
        let stratum = input
            .strata
            .get(example.example_id)
            .copied()
            .ok_or_else(|| {
                internal_projection_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing strata tags",
                )
            })?;
        let entry = PyDict::new(py);
        set_stratum_tag(py, base, &entry, "modality", stratum.modality.as_deref())?;
        set_stratum_tag(py, base, &entry, "language", stratum.language.as_deref())?;
        set_stratum_tag(py, base, &entry, "length", stratum.length_regime.as_deref())?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "cohort_size",
            stratum.cohort_size_regime.as_deref(),
        )?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "group_size",
            stratum.group_size_regime.as_deref(),
        )?;
        set_stratum_tag(
            py,
            base,
            &entry,
            "assignment_family",
            stratum.assignment_family.as_deref(),
        )?;
        py_try!(py, base, strata_dict.set_item(example.example_id, &entry));
    }
    Ok(strata_dict)
}

fn build_pair_joins<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let pair_join_class = py_try!(py, base, module.getattr("PairJoin"));
    let joins_dict = PyDict::new(py);
    for example in &input.examples {
        let join = input.joins.get(example.example_id).ok_or_else(|| {
            internal_projection_error(
                "evaluation_join_invalid",
                "selected exchange example is missing from the scoped join",
            )
        })?;
        let kwargs = PyDict::new(py);
        py_try!(
            py,
            base,
            kwargs.set_item("assignment_id", join.assignment_id)
        );
        py_try!(
            py,
            base,
            kwargs.set_item("canonical_pair_id", join.canonical_pair_id)
        );
        py_try!(py, base, kwargs.set_item("orientation", join.as_str()));
        let instance = call_with_kwargs(py, base, &pair_join_class, &kwargs)?;
        py_try!(py, base, joins_dict.set_item(join.example_id, instance));
    }
    Ok(joins_dict)
}

fn build_spans<'py, 'a>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    spans_map: &BTreeMap<&'a str, Vec<EvaluationSpan<'a>>>,
    evaluated_ids: Option<&BTreeSet<&'a str>>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let evidence_span_class = py_try!(py, base, module.getattr("EvidenceSpan"));
    let spans_dict = PyDict::new(py);
    let insert_span =
        |example_id: &'a str, spans: &[EvaluationSpan<'a>]| -> Result<(), DetectionError> {
            let mut items: Vec<Bound<'py, PyAny>> = Vec::with_capacity(spans.len());
            for span in spans {
                let kwargs = PyDict::new(py);
                py_try!(
                    py,
                    base,
                    kwargs.set_item("side", exchange_side_name(span.side))
                );
                py_try!(py, base, kwargs.set_item("start", span.start_byte));
                py_try!(py, base, kwargs.set_item("end", span.end_byte));
                py_try!(
                    py,
                    base,
                    kwargs.set_item("content_hash", span.content_sha256)
                );
                py_try!(py, base, kwargs.set_item("file_id", span.file_id));
                let instance = call_with_kwargs(py, base, &evidence_span_class, &kwargs)?;
                items.push(instance);
            }
            let tuple = py_try!(py, base, PyTuple::new(py, items));
            py_try!(py, base, spans_dict.set_item(example_id, &tuple));
            Ok(())
        };
    match evaluated_ids {
        Some(ids) => {
            for &example_id in ids {
                let Some(spans) = spans_map.get(example_id) else {
                    continue;
                };
                insert_span(example_id, spans)?;
            }
        }
        None => {
            for (&example_id, spans) in spans_map {
                if spans.is_empty() {
                    continue;
                }
                insert_span(example_id, spans)?;
            }
        }
    }
    Ok(spans_dict)
}

fn build_raw_scores<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let scores = PyDict::new(py);
    for (&example_id, &score) in &input.raw_scores {
        py_try!(py, base, scores.set_item(example_id, score));
    }
    Ok(scores)
}

fn build_input_exclusions<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let mut counts: BTreeMap<&'static str, u64> = BTreeMap::new();
    for exclusion in input.exclusions {
        *counts
            .entry(exclusion_reason_name(exclusion.reason))
            .or_insert(0) += 1;
    }
    let exclusions = PyDict::new(py);
    for (reason, count) in counts {
        py_try!(py, base, exclusions.set_item(reason, count));
    }
    Ok(exclusions)
}

fn build_coverage_ledger<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    input: &EvaluationInput<'_>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let ledger = PyDict::new(py);
    let coverage = &input.coverage;
    for (key, count) in [
        ("eligible_pairs", coverage.eligible_pairs),
        ("candidate_pairs", coverage.candidate_pairs),
        ("evaluated_pairs", coverage.evaluated_pairs),
        ("partial_pairs", coverage.partial_pairs),
        ("not_evaluated_pairs", coverage.not_evaluated_pairs),
        ("complete", if coverage.complete { 1u64 } else { 0u64 }),
    ] {
        py_try!(py, base, ledger.set_item(key, count));
    }
    for reason in crate::coverage::CoverageReason::ALL {
        let count = coverage
            .not_evaluated_by_reason
            .iter()
            .filter(|entry| entry.reason == reason)
            .map(|entry| entry.count)
            .sum::<u64>();
        let key = format!("not_evaluated_reason_{}", reason.as_str());
        py_try!(py, base, ledger.set_item(key.as_str(), count));
    }
    if let Some(count) = input.exhaustive_reference_pair_count {
        py_try!(
            py,
            base,
            ledger.set_item("exhaustive_reference_pair_count", count as u64)
        );
    }
    if let Some(count) = input.candidate_evaluated_reference_pair_count {
        py_try!(
            py,
            base,
            ledger.set_item("candidate_evaluated_reference_pair_count", count as u64)
        );
    }
    if let Some(count) = input.exhaustive_reference_positive_count {
        py_try!(
            py,
            base,
            ledger.set_item("exhaustive_reference_positive_count", count as u64)
        );
    }
    if let Some(count) = input.candidate_evaluated_reference_positive_count {
        py_try!(
            py,
            base,
            ledger.set_item("candidate_evaluated_reference_positive_count", count as u64)
        );
    }
    if let Some(count) = input.exhaustive_reference_mapped_pair_count {
        py_try!(
            py,
            base,
            ledger.set_item("exhaustive_reference_mapped_pair_count", count as u64)
        );
    }
    if let Some(count) = input.exhaustive_reference_unmapped_pair_count {
        py_try!(
            py,
            base,
            ledger.set_item("exhaustive_reference_unmapped_pair_count", count as u64)
        );
    }
    if let Some(flag) = input.exhaustive_reference_complete {
        py_try!(
            py,
            base,
            ledger.set_item(
                "exhaustive_reference_complete",
                if flag { 1u64 } else { 0u64 }
            )
        );
    }
    if let Some(flag) = input.exhaustive_reference_mapped_complete {
        py_try!(
            py,
            base,
            ledger.set_item(
                "exhaustive_reference_mapped_complete",
                if flag { 1u64 } else { 0u64 }
            )
        );
    }
    if let Some(flag) = input.exhaustive_reference_labels_determinate {
        py_try!(
            py,
            base,
            ledger.set_item(
                "exhaustive_reference_labels_determinate",
                if flag { 1u64 } else { 0u64 }
            )
        );
    }
    if let Some(count) = input.exhaustive_reference_indeterminate_label_pair_count {
        py_try!(
            py,
            base,
            ledger.set_item(
                "exhaustive_reference_indeterminate_label_pair_count",
                count as u64
            )
        );
    }
    Ok(ledger)
}

fn add_coverage_provenance(provenance: &mut BTreeMap<String, String>, input: &EvaluationInput<'_>) {
    let coverage = &input.coverage;
    provenance.insert(
        "coverage_complete".to_owned(),
        coverage.complete.to_string(),
    );
    provenance.insert(
        "coverage_inclusion_rules".to_owned(),
        coverage.inclusion_rules.to_owned(),
    );
    if let Some(rule) = coverage.enumeration_rule {
        provenance.insert("coverage_enumeration_rule".to_owned(), rule.to_owned());
    }
    match coverage.recall {
        crate::coverage::CandidateRecall::Validated {
            estimate,
            lower,
            upper,
            confidence_level,
            reference,
        } => {
            provenance.insert("coverage_recall_status".to_owned(), "validated".to_owned());
            provenance.insert("coverage_recall_estimate".to_owned(), estimate.to_string());
            provenance.insert("coverage_recall_lower".to_owned(), lower.to_string());
            provenance.insert("coverage_recall_upper".to_owned(), upper.to_string());
            provenance.insert(
                "coverage_recall_confidence_level".to_owned(),
                confidence_level.to_string(),
            );
            provenance.insert("coverage_recall_reference".to_owned(), reference.to_owned());
        }
        crate::coverage::CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            provenance.insert("coverage_recall_status".to_owned(), "unknown".to_owned());
            provenance.insert(
                "coverage_recall_method_version".to_owned(),
                method_version.to_owned(),
            );
            provenance.insert(
                "coverage_recall_blind_spots".to_owned(),
                blind_spots.join("\n"),
            );
        }
    }
    if let Some(approximation) = coverage.approximation {
        provenance.insert(
            "coverage_approximation_index_version".to_owned(),
            approximation.index_version.to_owned(),
        );
        let parameters = approximation
            .parameters
            .iter()
            .map(|parameter| format!("{}={}", parameter.name, parameter.value))
            .collect::<Vec<_>>()
            .join("\n");
        provenance.insert("coverage_approximation_parameters".to_owned(), parameters);
    }
}

fn build_string_map<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    values: &BTreeMap<String, String>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let map = PyDict::new(py);
    for (key, value) in values {
        py_try!(py, base, map.set_item(key.as_str(), value.as_str()));
    }
    Ok(map)
}

fn replay_provenance_strings(input: &EvaluationInput<'_>) -> BTreeMap<String, String> {
    let mut provenance = BTreeMap::new();
    provenance.insert(
        "provenance_sha256".to_owned(),
        input.replay_provenance.replay_provenance_sha256.clone(),
    );
    provenance.insert(
        "analysis_context_version".to_owned(),
        input.replay_provenance.context.version.clone(),
    );
    provenance.insert(
        "analysis_context_sha256".to_owned(),
        input.replay_provenance.context.sha256.clone(),
    );
    if let Some(runtime) = &input.replay_provenance.runtime {
        provenance.insert("runtime".to_owned(), runtime.clone());
    }
    for artifact in input.loaded_artifacts {
        let role = artifact.role.as_str();
        provenance.insert(format!("{role}_artifact_id"), artifact.artifact_id.clone());
        provenance.insert(
            format!("{role}_artifact_sha256"),
            artifact.artifact_sha256.clone(),
        );
        provenance.insert(format!("{role}_version"), artifact.version.clone());
    }
    provenance
}

fn evaluator_provenance_strings(
    input: &EvaluationInput<'_>,
    calibration: CalibrationInput<'_>,
    threshold_policy: ThresholdPolicyInput<'_>,
) -> BTreeMap<String, String> {
    let mut provenance = BTreeMap::new();
    provenance.insert("bundle_id".to_owned(), input.bundle_id.to_owned());
    provenance.insert("bundle_version".to_owned(), input.bundle_version.to_owned());
    provenance.insert("bundle_sha256".to_owned(), input.bundle_sha256.clone());
    provenance.insert(
        "dataset_scope_id".to_owned(),
        input.dataset_scope.scope_id.clone(),
    );
    provenance.insert(
        "assignment_id".to_owned(),
        input.dataset_scope.assignment_id.clone(),
    );
    provenance.insert(
        "split_policy_version".to_owned(),
        input.split_proof.policy_version.clone(),
    );
    provenance.insert(
        "ontology_version".to_owned(),
        input.split_proof.ontology_version.clone(),
    );
    provenance.insert("split_seed".to_owned(), input.split_proof.seed.clone());
    provenance.insert(
        "pipeline_version".to_owned(),
        input.pipeline_version.to_owned(),
    );
    provenance.insert(
        "handoff_version".to_owned(),
        input.handoff_version.to_owned(),
    );
    provenance.insert(
        "configuration_version".to_owned(),
        input.manifest.versions.configuration_version.clone(),
    );
    provenance.insert(
        "runtime_version".to_owned(),
        input.manifest.versions.runtime_version.clone(),
    );
    provenance.insert(
        "random_seed".to_owned(),
        input.manifest.versions.random_seed.to_string(),
    );
    provenance.insert(
        "threshold_policy_version".to_owned(),
        input.manifest.versions.threshold_policy_version.clone(),
    );
    if let Some(version) = &input.manifest.versions.calibration_version {
        provenance.insert("calibration_version".to_owned(), version.clone());
    }
    match calibration {
        CalibrationInput::Supplied {
            artifact,
            provenance: artifact_provenance,
        } => {
            provenance.insert("calibration_version".to_owned(), artifact.version.clone());
            provenance.insert(
                "calibration_artifact_id".to_owned(),
                artifact_provenance.artifact_id.clone(),
            );
            provenance.insert(
                "calibration_artifact_sha256".to_owned(),
                artifact_provenance.artifact_sha256.clone(),
            );
            provenance.insert("calibration_target".to_owned(), artifact.target.clone());
            provenance.insert(
                "calibration_reference_population".to_owned(),
                artifact.reference_population.clone(),
            );
        }
        CalibrationInput::Absent => {}
    }
    if let ThresholdPolicyInput::Supplied {
        artifact,
        provenance: artifact_provenance,
    } = threshold_policy
    {
        provenance.insert(
            "threshold_policy_version".to_owned(),
            artifact.version.clone(),
        );
        provenance.insert(
            "threshold_policy_artifact_id".to_owned(),
            artifact_provenance.artifact_id.clone(),
        );
        provenance.insert(
            "threshold_policy_artifact_sha256".to_owned(),
            artifact_provenance.artifact_sha256.clone(),
        );
    }
    if let Some(projection) = input.package_projection {
        provenance.insert(
            "package_projection_version".to_owned(),
            projection.projection_version.clone(),
        );
        provenance.insert(
            "package_projection_sha256".to_owned(),
            projection.projection_sha256.clone(),
        );
        let binding = &projection.package_binding;
        provenance.insert("package_id".to_owned(), binding.package_id.clone());
        provenance.insert(
            "package_version".to_owned(),
            binding.package_version.clone(),
        );
        provenance.insert(
            "package_kind".to_owned(),
            binding.package_kind.as_str().to_owned(),
        );
        provenance.insert("package_sha256".to_owned(), binding.package_sha256.clone());
        provenance.insert(
            "split_proof_sha256".to_owned(),
            binding.split_proof_sha256.clone(),
        );
        if let Some(value) = &binding.source_package_sha256 {
            provenance.insert("source_package_sha256".to_owned(), value.clone());
        }
        if let Some(value) = &binding.source_split_proof_sha256 {
            provenance.insert("source_split_proof_sha256".to_owned(), value.clone());
        }
        provenance.insert(
            "preserved_exchange_sha256".to_owned(),
            binding.artifact_digests.exchange_sha256.clone(),
        );
        provenance.insert(
            "preserved_metadata_sha256".to_owned(),
            binding.artifact_digests.metadata_sha256.clone(),
        );
        provenance.insert(
            "preserved_adjudication_sha256".to_owned(),
            binding.artifact_digests.adjudication_sha256.clone(),
        );
        provenance.insert(
            "preserved_content_manifest_sha256".to_owned(),
            binding.artifact_digests.content_manifest_sha256.clone(),
        );
    }
    provenance
}

fn build_split_proof<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    proof: &SplitProof,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let dict = PyDict::new(py);
    py_try!(
        py,
        base,
        dict.set_item("policy_version", proof.policy_version.as_str())
    );
    py_try!(py, base, dict.set_item("seed", proof.seed.as_str()));
    py_try!(
        py,
        base,
        dict.set_item("ontology_version", proof.ontology_version.as_str())
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "near_duplicate_version",
            proof.near_duplicate_version.as_str()
        )
    );

    let counts_by_split = split_u64_map(py, base, &proof.counts_by_split)?;
    py_try!(py, base, dict.set_item("counts_by_split", &counts_by_split));

    let unit_assignments = PyDict::new(py);
    for (split, units) in &proof.unit_assignments {
        let list = PyList::empty(py);
        for unit in units {
            let item = PyDict::new(py);
            py_try!(
                py,
                base,
                item.set_item("kind", leakage_unit_kind_name(unit.kind))
            );
            py_try!(py, base, item.set_item("id", unit.id.as_str()));
            py_try!(py, base, list.append(&item));
        }
        py_try!(
            py,
            base,
            unit_assignments.set_item((*split).as_str(), &list)
        );
    }
    py_try!(
        py,
        base,
        dict.set_item("unit_assignments", &unit_assignments)
    );

    let target_group_counts = split_u64_map(py, base, &proof.target_group_counts)?;
    py_try!(
        py,
        base,
        dict.set_item("target_group_counts", &target_group_counts)
    );
    let actual_group_counts = split_u64_map(py, base, &proof.actual_group_counts)?;
    py_try!(
        py,
        base,
        dict.set_item("actual_group_counts", &actual_group_counts)
    );
    let target_example_counts = split_u64_map(py, base, &proof.target_example_counts)?;
    py_try!(
        py,
        base,
        dict.set_item("target_example_counts", &target_example_counts)
    );
    let group_count_deviations = PyDict::new(py);
    for (split, deviation) in &proof.group_count_deviations {
        py_try!(
            py,
            base,
            group_count_deviations.set_item((*split).as_str(), *deviation)
        );
    }
    py_try!(
        py,
        base,
        dict.set_item("group_count_deviations", &group_count_deviations)
    );

    let forced_constraints = PyDict::new(py);
    py_try!(
        py,
        base,
        forced_constraints.set_item(
            "synthetic_components_to_train",
            proof.forced_constraints.synthetic_components_to_train
        )
    );
    py_try!(
        py,
        base,
        forced_constraints.set_item(
            "held_out_components_to_test",
            proof.forced_constraints.held_out_components_to_test
        )
    );
    py_try!(
        py,
        base,
        dict.set_item("forced_constraints", &forced_constraints)
    );

    let hard_negative_counts = PyDict::new(py);
    for (class, counts) in &proof.hard_negative_class_counts {
        let inner = split_u64_map(py, base, counts)?;
        py_try!(
            py,
            base,
            hard_negative_counts.set_item((*class).as_str(), &inner)
        );
    }
    py_try!(
        py,
        base,
        dict.set_item("hard_negative_class_counts", &hard_negative_counts)
    );

    let fit_components = string_list(py, base, &proof.calibration_fit_component_ids)?;
    py_try!(
        py,
        base,
        dict.set_item("calibration_fit_component_ids", &fit_components)
    );
    let check_components = string_list(py, base, &proof.calibration_check_component_ids)?;
    py_try!(
        py,
        base,
        dict.set_item("calibration_check_component_ids", &check_components)
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_fit_group_count",
            proof.calibration_fit_group_count
        )
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_check_group_count",
            proof.calibration_check_group_count
        )
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_fit_example_count",
            proof.calibration_fit_example_count
        )
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "calibration_check_example_count",
            proof.calibration_check_example_count
        )
    );

    let blocked_strata = string_list(py, base, &proof.blocked_or_unsupported_strata)?;
    py_try!(
        py,
        base,
        dict.set_item("blocked_or_unsupported_strata", &blocked_strata)
    );
    py_try!(
        py,
        base,
        dict.set_item("zero_crossing_verified", proof.zero_crossing_verified)
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "near_duplicate_edges_crossing_splits",
            proof.near_duplicate_edges_crossing_splits
        )
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "synthetic_train_only_verified",
            proof.synthetic_train_only_verified
        )
    );
    match proof.held_out_unit_kind {
        Some(kind) => {
            py_try!(
                py,
                base,
                dict.set_item("held_out_unit_kind", held_out_unit_kind_name(kind))
            );
        }
        None => {
            py_try!(py, base, dict.set_item("held_out_unit_kind", py.None()));
        }
    }
    py_try!(
        py,
        base,
        dict.set_item("exchange_sha256", proof.exchange_sha256.as_str())
    );
    py_try!(
        py,
        base,
        dict.set_item("metadata_sha256", proof.metadata_sha256.as_str())
    );
    py_try!(
        py,
        base,
        dict.set_item("adjudication_sha256", proof.adjudication_sha256.as_str())
    );
    py_try!(
        py,
        base,
        dict.set_item(
            "content_manifest_sha256",
            proof.content_manifest_sha256.as_str()
        )
    );
    py_try!(
        py,
        base,
        dict.set_item("immutable_version", proof.immutable_version.as_str())
    );
    py_try!(
        py,
        base,
        dict.set_item("package_kind", package_kind_name(proof.package_kind))
    );
    match &proof.source_package_sha256 {
        Some(value) => {
            py_try!(
                py,
                base,
                dict.set_item("source_package_sha256", value.as_str())
            );
        }
        None => {
            py_try!(py, base, dict.set_item("source_package_sha256", py.None()));
        }
    }
    match &proof.source_split_proof_sha256 {
        Some(value) => {
            py_try!(
                py,
                base,
                dict.set_item("source_split_proof_sha256", value.as_str())
            );
        }
        None => {
            py_try!(
                py,
                base,
                dict.set_item("source_split_proof_sha256", py.None())
            );
        }
    }
    Ok(dict)
}

fn split_u64_map<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    values: &BTreeMap<Split, u64>,
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let map = PyDict::new(py);
    for (split, count) in values {
        py_try!(py, base, map.set_item((*split).as_str(), *count));
    }
    Ok(map)
}

fn string_list<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    values: &[String],
) -> Result<Bound<'py, PyList>, DetectionError> {
    let list = PyList::empty(py);
    for value in values {
        py_try!(py, base, list.append(value.as_str()));
    }
    Ok(list)
}

fn comparison_mode_name(mode: ComparisonMode) -> &'static str {
    match mode {
        ComparisonMode::Exhaustive => "exhaustive",
        ComparisonMode::Candidate => "candidate",
    }
}

fn exchange_side_name(side: ExchangeSide) -> &'static str {
    match side {
        ExchangeSide::Left => "left",
        ExchangeSide::Right => "right",
    }
}

fn leakage_unit_kind_name(kind: LeakageUnitKind) -> &'static str {
    match kind {
        LeakageUnitKind::Author => "Author",
        LeakageUnitKind::CopyingCluster => "CopyingCluster",
        LeakageUnitKind::NearDuplicateCluster => "NearDuplicateCluster",
        LeakageUnitKind::SharedSourceTemplate => "SharedSourceTemplate",
    }
}

fn held_out_unit_kind_name(kind: HeldOutUnitKind) -> &'static str {
    match kind {
        HeldOutUnitKind::Time => "Time",
        HeldOutUnitKind::Offering => "Offering",
    }
}

fn package_kind_name(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Full => "full",
        PackageKind::DevelopmentSubset => "development_subset",
    }
}

fn exclusion_reason_name(reason: ExclusionReason) -> &'static str {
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

fn cast_dict<'a, 'py>(
    value: &'a Bound<'py, PyAny>,
) -> Result<&'a Bound<'py, PyDict>, DetectionError> {
    value.cast::<PyDict>().map_err(|_| report_invalid())
}

fn required_item<'py>(
    dict: &Bound<'py, PyDict>,
    key: &str,
) -> Result<Bound<'py, PyAny>, DetectionError> {
    dict.get_item(key)
        .map_err(|_| report_invalid())?
        .ok_or_else(report_invalid)
}

fn optional_item<'py>(
    dict: &Bound<'py, PyDict>,
    key: &str,
) -> Result<Option<Bound<'py, PyAny>>, DetectionError> {
    dict.get_item(key).map_err(|_| report_invalid())
}

fn required_attr<'py>(
    value: &Bound<'py, PyAny>,
    name: &str,
) -> Result<Bound<'py, PyAny>, DetectionError> {
    value.getattr(name).map_err(|_| report_invalid())
}

fn required_attr_string(value: &Bound<'_, PyAny>, name: &str) -> Result<String, DetectionError> {
    required_attr(value, name)?
        .extract::<String>()
        .map_err(|_| report_invalid())
}

fn required_string(value: &Bound<'_, PyAny>) -> Result<String, DetectionError> {
    value.extract::<String>().map_err(|_| report_invalid())
}

fn required_bool(value: &Bound<'_, PyAny>) -> Result<bool, DetectionError> {
    value.extract::<bool>().map_err(|_| report_invalid())
}

fn required_u64(value: &Bound<'_, PyAny>) -> Result<u64, DetectionError> {
    value.extract::<u64>().map_err(|_| report_invalid())
}

fn required_f64(value: &Bound<'_, PyAny>) -> Result<f64, DetectionError> {
    let number = value.extract::<f64>().map_err(|_| report_invalid())?;
    if number.is_finite() {
        Ok(number)
    } else {
        Err(report_invalid())
    }
}

fn optional_attr_f64(value: &Bound<'_, PyAny>, name: &str) -> Result<Option<f64>, DetectionError> {
    let attr = required_attr(value, name)?;
    if attr.is_none() {
        Ok(None)
    } else {
        Ok(Some(required_f64(&attr)?))
    }
}

fn optional_dict_u64(dict: &Bound<'_, PyDict>, key: &str) -> Result<Option<u64>, DetectionError> {
    match optional_item(dict, key)? {
        None => Ok(None),
        Some(value) if value.is_none() => Ok(None),
        Some(value) => Ok(Some(required_u64(&value)?)),
    }
}

fn optional_dict_f64(dict: &Bound<'_, PyDict>, key: &str) -> Result<Option<f64>, DetectionError> {
    match optional_item(dict, key)? {
        None => Ok(None),
        Some(value) if value.is_none() => Ok(None),
        Some(value) => Ok(Some(required_f64(&value)?)),
    }
}

fn optional_dict_string(
    dict: &Bound<'_, PyDict>,
    key: &str,
) -> Result<Option<String>, DetectionError> {
    match optional_item(dict, key)? {
        None => Ok(None),
        Some(value) if value.is_none() => Ok(None),
        Some(value) => Ok(Some(required_string(&value)?)),
    }
}

fn extract_string_map(
    value: &Bound<'_, PyAny>,
) -> Result<BTreeMap<String, String>, DetectionError> {
    let dict = cast_dict(value)?;
    let mut result = BTreeMap::new();
    for (key, item) in dict.iter() {
        let key = required_string(&key)?;
        let item = required_string(&item)?;
        result.insert(key, item);
    }
    Ok(result)
}

fn extract_u64_map(value: &Bound<'_, PyAny>) -> Result<BTreeMap<String, u64>, DetectionError> {
    let dict = cast_dict(value)?;
    let mut result = BTreeMap::new();
    for (key, item) in dict.iter() {
        let key = required_string(&key)?;
        let item = required_u64(&item)?;
        result.insert(key, item);
    }
    Ok(result)
}

fn extract_string_sequence(value: &Bound<'_, PyAny>) -> Result<Vec<String>, DetectionError> {
    let mut result = Vec::new();
    for item in value.try_iter().map_err(|_| report_invalid())? {
        let item = item.map_err(|_| report_invalid())?;
        result.push(required_string(&item)?);
    }
    Ok(result)
}

fn extract_metric_estimate(value: &Bound<'_, PyAny>) -> Result<MetricEstimate, DetectionError> {
    Ok(MetricEstimate {
        value: optional_attr_f64(value, "value")?,
        ci_low: optional_attr_f64(value, "ci_low")?,
        ci_high: optional_attr_f64(value, "ci_high")?,
        n: required_u64(&required_attr(value, "n")?)?,
        status: required_attr_string(value, "status")?,
        bootstrap_draws: required_u64(&required_attr(value, "bootstrap_draws")?)?,
        valid_draws: required_u64(&required_attr(value, "valid_draws")?)?,
    })
}

fn extract_metrics_map(
    value: &Bound<'_, PyAny>,
) -> Result<BTreeMap<String, MetricEstimate>, DetectionError> {
    let dict = cast_dict(value)?;
    let mut result = BTreeMap::new();
    for (key, item) in dict.iter() {
        let key = required_string(&key)?;
        result.insert(key, extract_metric_estimate(&item)?);
    }
    Ok(result)
}

fn extract_value(value: &Bound<'_, PyAny>) -> Result<EvaluationValue, DetectionError> {
    if value.is_none() {
        return Ok(EvaluationValue::Null);
    }
    if value.is_instance_of::<PyBool>() {
        return Ok(EvaluationValue::Bool(required_bool(value)?));
    }
    if value.is_instance_of::<PyString>() {
        return Ok(EvaluationValue::String(required_string(value)?));
    }
    if value.is_instance_of::<PyInt>() {
        let number = value.extract::<i64>().map_err(|_| report_invalid())?;
        return Ok(EvaluationValue::Integer(number));
    }
    if value.is_instance_of::<PyFloat>() {
        return Ok(EvaluationValue::Number(required_f64(value)?));
    }
    if let Ok(dict) = value.cast::<PyDict>() {
        let mut map = BTreeMap::new();
        for (key, item) in dict.iter() {
            let key = required_string(&key)?;
            map.insert(key, extract_value(&item)?);
        }
        return Ok(EvaluationValue::Map(map));
    }
    if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
        let mut items = Vec::new();
        for item in value.try_iter().map_err(|_| report_invalid())? {
            let item = item.map_err(|_| report_invalid())?;
            items.push(extract_value(&item)?);
        }
        return Ok(EvaluationValue::Array(items));
    }
    Err(report_invalid())
}

fn extract_report(
    py: Python<'_>,
    report: &Bound<'_, PyAny>,
) -> Result<EvaluationReport, DetectionError> {
    let evaluator_version = required_attr_string(report, "evaluator_version")?;
    let split = required_attr_string(report, "split")?;
    let label_definitions = extract_string_map(&required_attr(report, "label_definitions")?)?;

    let split_provenance_obj = required_attr(report, "split_provenance")?;
    let split_provenance_dict = cast_dict(&split_provenance_obj)?;
    let split_provenance_split = required_string(&required_item(split_provenance_dict, "split")?)?;
    let split_proof_supplied = required_bool(&required_item(
        split_provenance_dict,
        "split_proof_supplied",
    )?)?;
    let split_proof = match extract_value(&required_item(split_provenance_dict, "split_proof")?)? {
        EvaluationValue::Map(map) => map,
        _ => return Err(report_invalid()),
    };
    let split_provenance = EvaluationSplitProvenance {
        split: split_provenance_split,
        split_proof_supplied,
        split_proof,
    };

    let dataset = extract_dataset(&required_attr(report, "dataset")?)?;
    let metrics = extract_metrics_map(&required_attr(report, "metrics")?)?;
    let slices = extract_slices(&required_attr(report, "slices")?)?;
    let hard_negative_fpr = extract_metrics_map(&required_attr(report, "hard_negative_fpr")?)?;
    let calibration = extract_value(&required_attr(report, "calibration")?)?;
    let evidence = extract_evidence(&required_attr(report, "evidence")?)?;
    let groups = extract_groups(&required_attr(report, "groups")?)?;
    let coverage = extract_coverage(&required_attr(report, "coverage")?)?;
    let synthetic_accounting =
        extract_synthetic_accounting(&required_attr(report, "synthetic_accounting")?)?;

    let ablations_obj = required_attr(report, "ablations")?;
    let ablations_dict = cast_dict(&ablations_obj)?;
    let mut ablations = BTreeMap::new();
    for (key, item) in ablations_dict.iter() {
        let key = required_string(&key)?;
        ablations.insert(key, extract_value(&item)?);
    }
    let ablation_matrix_missing =
        extract_string_sequence(&required_attr(report, "ablation_matrix_missing")?)?;
    let compute_cost = extract_compute_cost(&required_attr(report, "compute_cost")?)?;
    let provenance = extract_string_map(&required_attr(report, "provenance")?)?;
    let exclusions = extract_u64_map(&required_attr(report, "exclusions")?)?;
    let precision_target = extract_precision_target(&required_attr(report, "precision_target")?)?;

    let _ = py;
    Ok(EvaluationReport {
        evaluator_version,
        split,
        dataset,
        label_definitions,
        split_provenance,
        metrics,
        slices,
        hard_negative_fpr,
        calibration,
        evidence,
        groups,
        coverage,
        synthetic_accounting,
        ablations,
        ablation_matrix_missing,
        compute_cost,
        provenance,
        exclusions,
        precision_target,
    })
}

fn extract_dataset(value: &Bound<'_, PyAny>) -> Result<EvaluationDatasetSummary, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationDatasetSummary {
        n_examples: required_u64(&required_item(dict, "n_examples")?)?,
        by_split: extract_u64_map(&required_item(dict, "by_split")?)?,
        by_label: extract_u64_map(&required_item(dict, "by_label")?)?,
        n_usable: required_u64(&required_item(dict, "n_usable")?)?,
        n_uncertain_excluded: required_u64(&required_item(dict, "n_uncertain_excluded")?)?,
        n_synthetic_excluded: required_u64(&required_item(dict, "n_synthetic_excluded")?)?,
    })
}

fn extract_slices(
    value: &Bound<'_, PyAny>,
) -> Result<BTreeMap<String, BTreeMap<String, BTreeMap<String, MetricEstimate>>>, DetectionError> {
    let dict = cast_dict(value)?;
    let mut slices = BTreeMap::new();
    for (name, values) in dict.iter() {
        let name = required_string(&name)?;
        let values_dict = cast_dict(&values)?;
        let mut by_value = BTreeMap::new();
        for (value_name, metrics) in values_dict.iter() {
            let value_name = required_string(&value_name)?;
            by_value.insert(value_name, extract_metrics_map(&metrics)?);
        }
        slices.insert(name, by_value);
    }
    Ok(slices)
}

fn extract_evidence(value: &Bound<'_, PyAny>) -> Result<EvaluationEvidence, DetectionError> {
    let dict = cast_dict(value)?;
    let exclusion_reason_counts = match optional_item(dict, "exclusion_reason_counts")? {
        Some(item) if !item.is_none() => extract_u64_map(&item)?,
        _ => BTreeMap::new(),
    };
    Ok(EvaluationEvidence {
        status: required_string(&required_item(dict, "status")?)?,
        reason: optional_dict_string(dict, "reason")?,
        total_spans: optional_dict_u64(dict, "total_spans")?,
        offset_validity: optional_dict_f64(dict, "offset_validity")?,
        hash_validity: optional_dict_f64(dict, "hash_validity")?,
        offset_hash_validity: optional_dict_f64(dict, "offset_hash_validity")?,
        span_precision: optional_dict_f64(dict, "span_precision")?,
        span_recall: optional_dict_f64(dict, "span_recall")?,
        mean_iou: optional_dict_f64(dict, "mean_iou")?,
        matched_spans: optional_dict_u64(dict, "matched_spans")?,
        predicted_spans: optional_dict_u64(dict, "predicted_spans")?,
        gold_spans: optional_dict_u64(dict, "gold_spans")?,
        top_evidence_contains_copied_passage_rate: optional_dict_f64(
            dict,
            "top_evidence_contains_copied_passage_rate",
        )?,
        top_evidence_examples: optional_dict_u64(dict, "top_evidence_examples")?,
        excluded_missing_prediction_examples: optional_dict_u64(
            dict,
            "excluded_missing_prediction_examples",
        )?,
        excluded_skipped_gold_examples: optional_dict_u64(dict, "excluded_skipped_gold_examples")?,
        exclusion_reason_counts,
    })
}

fn extract_groups(value: &Bound<'_, PyAny>) -> Result<EvaluationGroups, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationGroups {
        groups: required_u64(&required_item(dict, "groups")?)?,
        large_groups: required_u64(&required_item(dict, "large_groups")?)?,
        min_group_size: required_u64(&required_item(dict, "min_group_size")?)?,
        threshold: optional_dict_f64(dict, "threshold")?,
        overmerge_false_high_risk_rate: optional_dict_f64(dict, "overmerge_false_high_risk_rate")?,
        false_high_risk_rate: optional_dict_f64(dict, "false_high_risk_rate")?,
        large_group_negatives: optional_dict_u64(dict, "large_group_negatives")?,
        status: required_string(&required_item(dict, "status")?)?,
    })
}

fn extract_coverage(value: &Bound<'_, PyAny>) -> Result<EvaluationCoverageReport, DetectionError> {
    let dict = cast_dict(value)?;
    let recall_obj = required_item(dict, "recall")?;
    let recall = extract_recall(&recall_obj)?;
    let copying_positive_recall = match optional_item(dict, "copying_positive_recall")? {
        None => None,
        Some(item) if item.is_none() => None,
        Some(item) => Some(extract_copying_positive_recall(&item)?),
    };
    let missed_positive_ids = match optional_item(dict, "missed_positive_ids")? {
        None => None,
        Some(item) if item.is_none() => None,
        Some(item) => Some(extract_string_sequence(&item)?),
    };
    let scoring_coverage = match optional_item(dict, "scoring_coverage")? {
        None => EvaluationValue::Null,
        Some(item) if item.is_none() => EvaluationValue::Null,
        Some(item) => extract_value(&item)?,
    };
    let retrieval_coverage = match optional_item(dict, "retrieval_coverage")? {
        None => EvaluationValue::Null,
        Some(item) if item.is_none() => EvaluationValue::Null,
        Some(item) => extract_value(&item)?,
    };
    Ok(EvaluationCoverageReport {
        mode: required_string(&required_item(dict, "mode")?)?,
        status: required_string(&required_item(dict, "status")?)?,
        ledger: extract_u64_map(&required_item(dict, "ledger")?)?,
        scoring_coverage,
        retrieval_coverage,
        recall,
        copying_positive_recall,
        missed_positive_count: optional_dict_u64(dict, "missed_positive_count")?,
        missed_positive_ids,
    })
}

fn extract_recall(value: &Bound<'_, PyAny>) -> Result<EvaluationRecall, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationRecall {
        value: optional_dict_f64(dict, "value")?,
        ci_low: optional_dict_f64(dict, "ci_low")?,
        ci_high: optional_dict_f64(dict, "ci_high")?,
        n: required_u64(&required_item(dict, "n")?)?,
        status: required_string(&required_item(dict, "status")?)?,
    })
}

fn extract_copying_positive_recall(
    value: &Bound<'_, PyAny>,
) -> Result<EvaluationCopyingPositiveRecall, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationCopyingPositiveRecall {
        value: optional_dict_f64(dict, "value")?,
        n: required_u64(&required_item(dict, "n")?)?,
        status: required_string(&required_item(dict, "status")?)?,
    })
}

fn extract_synthetic_accounting(
    value: &Bound<'_, PyAny>,
) -> Result<EvaluationSyntheticAccounting, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationSyntheticAccounting {
        supplied: required_bool(&required_item(dict, "supplied")?)?,
        synthetic: required_u64(&required_item(dict, "synthetic")?)?,
        real: optional_dict_u64(dict, "real")?,
        fraction_synthetic: optional_dict_f64(dict, "fraction_synthetic")?,
        adjudication_ids: optional_dict_u64(dict, "adjudication_ids")?,
    })
}

fn extract_compute_cost(value: &Bound<'_, PyAny>) -> Result<EvaluationComputeCost, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationComputeCost {
        examples_evaluated: required_u64(&required_item(dict, "examples_evaluated")?)?,
        examples_total: required_u64(&required_item(dict, "examples_total")?)?,
        bootstrap_resamples: required_u64(&required_item(dict, "bootstrap_resamples")?)?,
        bootstrap_metric_evaluations: required_u64(&required_item(
            dict,
            "bootstrap_metric_evaluations",
        )?)?,
        ablations_evaluated: required_u64(&required_item(dict, "ablations_evaluated")?)?,
    })
}

fn extract_precision_target(
    value: &Bound<'_, PyAny>,
) -> Result<EvaluationPrecisionTarget, DetectionError> {
    let dict = cast_dict(value)?;
    Ok(EvaluationPrecisionTarget {
        target_precision: required_f64(&required_item(dict, "target_precision")?)?,
        recall_at_target_precision: optional_dict_f64(dict, "recall_at_target_precision")?,
        status: required_string(&required_item(dict, "status")?)?,
        reason: optional_dict_string(dict, "reason")?,
        fallback_to: match dict.get_item("fallback_to").map_err(|_| report_invalid())? {
            Some(item) => extract_string_sequence(&item)?,
            None => Vec::new(),
        },
        fallback_output: optional_dict_string(dict, "fallback_output")?,
        raw_score_threshold: optional_dict_f64(dict, "raw_score_threshold")?,
        precision_at_target_precision: optional_dict_f64(dict, "precision_at_target_precision")?,
        calibration_artifact_id: optional_dict_string(dict, "calibration_artifact_id")?,
        calibration_artifact_sha256: optional_dict_string(dict, "calibration_artifact_sha256")?,
    })
}
