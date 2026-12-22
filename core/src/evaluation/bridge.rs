//! In-process evaluator runner bridging the validated Core projection into the
//! real `homework_model.ModelEvaluator` via PyO3 (REQ-041–REQ-045, REQ-065,
//! REQ-066, REQ-067).
//!
//! The runner accepts only raw inputs (prepared snapshot, pipeline options,
//! sealed evaluation bundle, declared split, authorized resolver), preflights
//! split isolation before running the pipeline, constructs the trusted
//! projection internally, and converts the validated records into real Python
//! dataclasses. Authorized content is resolved once by the projection for
//! verified span file references and handed to Python through a callable that
//! only answers those exact verified references; bytes are dropped after the
//! call and never enter the projection or report. Python errors preserve
//! stable typed codes with redacted messages.

use std::collections::BTreeMap;

use homework_datasets::{
    AuthorizedContentResolver, EvaluationBundle, HeldOutUnitKind, LeakageUnitKind, PackageKind,
    Side as ExchangeSide, Split, SplitProof,
};
use pyo3::exceptions::{PyKeyboardInterrupt, PySystemExit};
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyBytes, PyDict, PyFloat, PyFrozenSet, PyInt, PyList, PyModule, PyString, PyTuple,
};

use crate::ComparisonMode;
use crate::detection::DetectionError;
use crate::evaluation::{
    EvaluationInput, EvaluationSpan, VerifiedContentKey, verify_evaluation_split_isolation,
};
use crate::input::ExclusionReason;
use crate::pipeline::{PipelineOptions, run_pipeline};
use crate::policy::{CalibrationInput, PlattParameters, ThresholdPolicyInput};
use crate::prepare::PreparedRun;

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

/// Run the real in-process evaluator over one declared split of a sealed
/// evaluation bundle.
///
/// Split isolation is verified before the pipeline runs. The trusted
/// projection is constructed internally; callers cannot pass a prebuilt or
/// mutable projection. `options.recall_reference` is bound by the pipeline and
/// projection identically. The Python evaluator receives frozen scores,
/// exclusions, coverage counts, scoped joins, file-aware gold/predicted spans,
/// split proof, provenance, and a strict resolver backed only by verified
/// evidence file references.
pub fn run_evaluation(
    prepared: &PreparedRun,
    options: PipelineOptions<'_>,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut dyn AuthorizedContentResolver,
) -> Result<EvaluationReport, DetectionError> {
    verify_evaluation_split_isolation(prepared, bundle, split)?;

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

    evaluate_with_python(&input, verified_content, calibration, threshold_policy)
}

macro_rules! py_try {
    ($py:expr, $base:expr, $expr:expr) => {
        match $expr {
            Ok(value) => value,
            Err(error) => return Err(map_python_error($py, error, $base)),
        }
    };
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
    calibration: CalibrationInput<'_>,
    threshold_policy: ThresholdPolicyInput<'_>,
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
        let pair_joins_dict = build_pair_joins(py, base, &module, input)?;
        let gold_spans_dict = build_spans(py, base, &module, &input.gold_spans)?;
        let predicted_spans_dict = build_spans(py, base, &module, &input.predicted_spans)?;
        let raw_scores_dict = build_raw_scores(py, base, input)?;
        let input_exclusions_dict = build_input_exclusions(py, base, input)?;
        let coverage_ledger_dict = build_coverage_ledger(py, base, input)?;
        let split_proof_dict = build_split_proof(py, base, input.split_proof)?;

        let replay_provenance = replay_provenance_strings(input);
        let replay_dict = build_string_map(py, base, &replay_provenance)?;
        let evaluator_provenance =
            evaluator_provenance_strings(input, calibration, threshold_policy);
        let provenance_dict = build_string_map(py, base, &evaluator_provenance)?;
        let calibrator = build_calibrator(py, base, &module, calibration)?;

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
        if let Some(calibrator) = &calibrator {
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
) -> Result<Bound<'py, PyDict>, DetectionError> {
    let evidence_span_class = py_try!(py, base, module.getattr("EvidenceSpan"));
    let spans_dict = PyDict::new(py);
    for (&example_id, spans) in spans_map {
        if spans.is_empty() {
            continue;
        }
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
    Ok(ledger)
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
    provenance
}

fn build_calibrator<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    module: &Bound<'py, PyModule>,
    calibration: CalibrationInput<'_>,
) -> Result<Option<Bound<'py, PyAny>>, DetectionError> {
    let CalibrationInput::Supplied {
        artifact,
        provenance,
    } = calibration
    else {
        return Ok(None);
    };
    let platt_class = py_try!(py, base, module.getattr("PlattParameters"));
    let support_class = py_try!(py, base, module.getattr("SupportRecord"));
    let artifact_class = py_try!(py, base, module.getattr("CalibrationArtifact"));
    let calibrator_class = py_try!(py, base, module.getattr("Calibrator"));

    let artifact_kwargs = PyDict::new(py);
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("schema", artifact.schema.as_str())
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("artifact_id", artifact.artifact_id.as_str())
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("version", artifact.version.as_str())
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("target", artifact.target.as_str())
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item(
            "reference_population",
            artifact.reference_population.as_str()
        )
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("base_rate", artifact.base_rate)
    );
    match &artifact.global_params {
        Some(params) => {
            let global = build_platt_parameters(py, base, &platt_class, params)?;
            py_try!(py, base, artifact_kwargs.set_item("global_params", &global));
        }
        None => {
            py_try!(
                py,
                base,
                artifact_kwargs.set_item("global_params", py.None())
            );
        }
    }
    let mut strata_params: Vec<Bound<'py, PyAny>> =
        Vec::with_capacity(artifact.strata_params.len());
    for (key, params) in &artifact.strata_params {
        let key_obj = PyString::new(py, key.as_str()).into_any();
        let params_obj = build_platt_parameters(py, base, &platt_class, params)?;
        let pair = py_try!(py, base, PyTuple::new(py, [key_obj, params_obj]));
        strata_params.push(pair.into_any());
    }
    let strata_params = py_try!(py, base, PyTuple::new(py, strata_params));
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("strata_params", &strata_params)
    );

    let mut support_records: Vec<Bound<'py, PyAny>> =
        Vec::with_capacity(artifact.support_records.len());
    for record in &artifact.support_records {
        let kwargs = PyDict::new(py);
        py_try!(py, base, kwargs.set_item("key", record.key.as_str()));
        py_try!(
            py,
            base,
            kwargs.set_item("fit_positives", record.fit_positives)
        );
        py_try!(
            py,
            base,
            kwargs.set_item("fit_negatives", record.fit_negatives)
        );
        py_try!(py, base, kwargs.set_item("fit_groups", record.fit_groups));
        py_try!(
            py,
            base,
            kwargs.set_item("check_positives", record.check_positives)
        );
        py_try!(
            py,
            base,
            kwargs.set_item("check_negatives", record.check_negatives)
        );
        py_try!(
            py,
            base,
            kwargs.set_item("check_groups", record.check_groups)
        );
        py_try!(py, base, kwargs.set_item("supported", record.supported));
        match &record.reason {
            Some(reason) => {
                py_try!(py, base, kwargs.set_item("reason", reason.as_str()));
            }
            None => {
                py_try!(py, base, kwargs.set_item("reason", py.None()));
            }
        }
        let instance = call_with_kwargs(py, base, &support_class, &kwargs)?;
        support_records.push(instance);
    }
    let support_records = py_try!(py, base, PyTuple::new(py, support_records));
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("support_records", &support_records)
    );

    let mut stratum_names: Vec<Bound<'py, PyAny>> =
        Vec::with_capacity(artifact.stratum_names.len());
    for name in &artifact.stratum_names {
        stratum_names.push(PyString::new(py, name.as_str()).into_any());
    }
    let stratum_names = py_try!(py, base, PyTuple::new(py, stratum_names));
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("stratum_names", &stratum_names)
    );

    let mut applicability: Vec<Bound<'py, PyAny>> =
        Vec::with_capacity(artifact.applicability.len());
    for (key, range) in &artifact.applicability {
        let key_obj = PyString::new(py, key.as_str()).into_any();
        let low_obj = PyFloat::new(py, range.lower).into_any();
        let high_obj = PyFloat::new(py, range.upper).into_any();
        let bounds = py_try!(py, base, PyTuple::new(py, [key_obj, low_obj, high_obj]));
        applicability.push(bounds.into_any());
    }
    let applicability = py_try!(py, base, PyTuple::new(py, applicability));
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("applicability", &applicability)
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("min_positives", artifact.min_positives)
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("min_negatives", artifact.min_negatives)
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("min_groups", artifact.min_groups)
    );
    py_try!(
        py,
        base,
        artifact_kwargs.set_item("uncertainty_z", artifact.uncertainty_z)
    );
    let artifact_instance = call_with_kwargs(py, base, &artifact_class, &artifact_kwargs)?;

    let calibrator_kwargs = PyDict::new(py);
    py_try!(
        py,
        base,
        calibrator_kwargs.set_item("artifact", &artifact_instance)
    );
    py_try!(
        py,
        base,
        calibrator_kwargs.set_item("artifact_sha256", provenance.artifact_sha256.as_str())
    );
    let calibrator = call_with_kwargs(py, base, &calibrator_class, &calibrator_kwargs)?;
    Ok(Some(calibrator))
}

fn build_platt_parameters<'py>(
    py: Python<'py>,
    base: &Bound<'py, PyAny>,
    platt_class: &Bound<'py, PyAny>,
    params: &PlattParameters,
) -> Result<Bound<'py, PyAny>, DetectionError> {
    let kwargs = PyDict::new(py);
    py_try!(py, base, kwargs.set_item("slope", params.slope));
    py_try!(py, base, kwargs.set_item("intercept", params.intercept));
    call_with_kwargs(py, base, platt_class, &kwargs)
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
    Ok(EvaluationCoverageReport {
        mode: required_string(&required_item(dict, "mode")?)?,
        status: required_string(&required_item(dict, "status")?)?,
        ledger: extract_u64_map(&required_item(dict, "ledger")?)?,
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
