//! B-side frozen evaluation report wrapper aligned with the model-owned
//! `EvaluationReport` shape (REQ-065).
//!
//! The model evaluator computes metrics and ablations. This record packages
//! those aggregate outputs with B's version, provenance, limitations, public
//! summary, revision reason, and reproducibility manifest. It never embeds raw
//! submission content.

use std::collections::BTreeMap;

use crate::validation::{is_sha256_hex, require_present};
use crate::{DatasetError, EvaluationBundle, EvaluationRunPlan, EvaluationRunRecord};

const REQUIRED_ARTIFACT_VERSIONS: [&str; 9] = [
    "pipeline_version",
    "encoder_artifact_id",
    "encoder_artifact_sha256",
    "tokenizer_revision",
    "normalization_version",
    "chunking_version",
    "scorer_version",
    "calibration_version",
    "threshold_policy_version",
];
const REQUIRED_HASH_ARTIFACTS: [&str; 2] = ["encoder_artifact_sha256", "evaluator_sha256"];
const HARD_NEGATIVE_CLASS_NAMES: [&str; 6] = [
    "StarterFileOrTemplate",
    "CommonLibraryOrBoilerplate",
    "CitedOrLicensedMaterial",
    "PermittedGroupWork",
    "PriorYearAuthorizedReuse",
    "GeneratedCode",
];

/// Small dependency-free JSON-like value for aggregate evaluator report maps.
#[derive(Clone, Debug, PartialEq)]
pub enum ReportValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<ReportValue>),
    Object(BTreeMap<String, ReportValue>),
}

fn validate_report_value(value: &ReportValue, depth: usize) -> Result<(), DatasetError> {
    if depth > 64 {
        return Err(DatasetError::InvalidInput("report_value_too_deep"));
    }
    match value {
        ReportValue::Null | ReportValue::Bool(_) | ReportValue::String(_) => Ok(()),
        ReportValue::Number(number) => {
            if number.is_finite() {
                Ok(())
            } else {
                Err(DatasetError::InvalidInput("non_finite_report_number"))
            }
        }
        ReportValue::Array(items) => {
            for item in items {
                validate_report_value(item, depth + 1)?;
            }
            Ok(())
        }
        ReportValue::Object(entries) => {
            for (key, item) in entries {
                require_present(key, "empty_report_object_key")?;
                validate_report_value(item, depth + 1)?;
            }
            Ok(())
        }
    }
}

/// Report life-cycle stage: M4 draft or M5 final.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluationReportStatus {
    Draft,
    Final,
}

fn require_lower_sha256(value: &str, reason: &'static str) -> Result<(), DatasetError> {
    if is_sha256_hex(value)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(DatasetError::InvalidInput(reason))
    }
}

/// Frozen B-side evaluation report package.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationReport {
    pub report_id: String,
    pub report_version: String,
    /// Previous report version superseded by this report, if any.
    pub supersedes_report_id: Option<String>,
    /// Correction or version-change reason; required when superseding.
    pub revision_reason: Option<String>,
    pub status: EvaluationReportStatus,
    pub bundle_id: String,
    pub bundle_version: String,
    pub bundle_sha256: String,
    pub run_record_ids: Vec<String>,
    pub artifact_versions: BTreeMap<String, String>,
    pub evaluator_version: String,
    pub split: String,
    pub dataset: ReportValue,
    pub label_definitions: BTreeMap<String, String>,
    pub split_provenance: ReportValue,
    pub metrics: ReportValue,
    pub slices: ReportValue,
    pub hard_negative_fpr: ReportValue,
    pub calibration: ReportValue,
    pub evidence: ReportValue,
    pub groups: ReportValue,
    pub coverage: ReportValue,
    pub synthetic_accounting: ReportValue,
    pub ablations: ReportValue,
    pub ablation_matrix_missing: Vec<String>,
    pub compute_cost: ReportValue,
    pub provenance: BTreeMap<String, String>,
    pub exclusions: BTreeMap<String, u64>,
    pub limitations: Vec<String>,
    pub reproducibility_manifest: BTreeMap<String, String>,
    pub public_summary_zh: String,
}

impl EvaluationReport {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.report_id, "missing_report_id")?;
        require_present(&self.report_version, "missing_report_version")?;
        match (&self.supersedes_report_id, &self.revision_reason) {
            (Some(previous), Some(reason)) => {
                require_present(previous, "empty_supersedes_report_id")?;
                require_present(reason, "empty_revision_reason")?;
                if previous == &self.report_id {
                    return Err(DatasetError::InvalidInput("report_supersedes_itself"));
                }
            }
            (Some(_), None) => {
                return Err(DatasetError::InvalidInput("missing_revision_reason"));
            }
            (None, Some(_)) => {
                return Err(DatasetError::InvalidInput(
                    "revision_reason_without_superseded_report",
                ));
            }
            (None, None) => {}
        }
        require_present(&self.bundle_id, "missing_bundle_id")?;
        require_present(&self.bundle_version, "missing_bundle_version")?;
        require_lower_sha256(&self.bundle_sha256, "invalid_bundle_sha256")?;
        require_present(&self.evaluator_version, "missing_evaluator_version")?;
        require_present(&self.split, "missing_report_split")?;
        require_present(&self.public_summary_zh, "missing_public_summary_zh")?;

        if self.run_record_ids.is_empty() {
            return Err(DatasetError::InvalidInput("missing_run_record_reference"));
        }
        for id in &self.run_record_ids {
            require_present(id, "empty_run_record_reference")?;
        }
        if self.artifact_versions.is_empty() {
            return Err(DatasetError::InvalidInput("missing_artifact_versions"));
        }
        for (name, version) in &self.artifact_versions {
            require_present(name, "empty_artifact_version_key")?;
            require_present(version, "empty_artifact_version_value")?;
        }
        for name in REQUIRED_ARTIFACT_VERSIONS {
            if !self.artifact_versions.contains_key(name) {
                return Err(DatasetError::InvalidInput("missing_artifact_version"));
            }
        }
        if self.artifact_versions.get("evaluator_version") != Some(&self.evaluator_version) {
            return Err(DatasetError::InvalidInput("report_evaluator_mismatch"));
        }
        for name in REQUIRED_HASH_ARTIFACTS {
            let Some(value) = self.artifact_versions.get(name) else {
                return Err(DatasetError::InvalidInput("missing_artifact_version"));
            };
            require_lower_sha256(value, "invalid_artifact_sha256")?;
        }
        for label in [
            "copying_positive",
            "shared_source_negative",
            "permitted_collaboration_negative",
            "unrelated_negative",
            "uncertain",
        ] {
            if !self.label_definitions.contains_key(label) {
                return Err(DatasetError::InvalidInput("missing_label_definition"));
            }
        }
        for (label, definition) in &self.label_definitions {
            require_present(label, "empty_label_definition_key")?;
            require_present(definition, "empty_label_definition_value")?;
        }
        for value in [
            &self.dataset,
            &self.split_provenance,
            &self.metrics,
            &self.slices,
            &self.hard_negative_fpr,
            &self.calibration,
            &self.evidence,
            &self.groups,
            &self.coverage,
            &self.synthetic_accounting,
            &self.ablations,
            &self.compute_cost,
        ] {
            validate_report_value(value, 0)?;
        }
        for gap in &self.ablation_matrix_missing {
            require_present(gap, "empty_ablation_gap")?;
        }
        validate_hard_negative_gaps(&self.hard_negative_fpr)?;
        if self.provenance.is_empty() {
            return Err(DatasetError::InvalidInput("missing_report_provenance"));
        }
        for (name, value) in &self.provenance {
            require_present(name, "empty_report_provenance_key")?;
            require_present(value, "empty_report_provenance_value")?;
        }
        for reason in self.exclusions.keys() {
            require_present(reason, "empty_exclusion_reason")?;
        }
        if self.limitations.is_empty() {
            return Err(DatasetError::InvalidInput("missing_report_limitations"));
        }
        for limitation in &self.limitations {
            require_present(limitation, "empty_report_limitation")?;
        }
        if self.reproducibility_manifest.is_empty() {
            return Err(DatasetError::InvalidInput(
                "missing_reproducibility_manifest",
            ));
        }
        for (name, value) in &self.reproducibility_manifest {
            require_present(name, "empty_reproducibility_key")?;
            require_present(value, "empty_reproducibility_value")?;
        }
        Ok(())
    }

    /// Verify that this report's bundle identity/version/digest match an
    /// already validated evaluation bundle.
    fn validate_bundle_identity(&self, bundle: &EvaluationBundle) -> Result<(), DatasetError> {
        if self.split != "test" {
            return Err(DatasetError::InvalidInput("report_split_must_be_test"));
        }
        if self.bundle_id != bundle.bundle_id || self.bundle_version != bundle.bundle_version {
            return Err(DatasetError::InvalidInput("report_bundle_mismatch"));
        }
        if self.bundle_sha256 != bundle.compute_bundle_sha256() {
            return Err(DatasetError::InvalidInput("report_bundle_sha256_mismatch"));
        }
        Ok(())
    }

    /// Verify that this report references and matches an already validated
    /// frozen run record.
    fn validate_run_record_identity(
        &self,
        record: &EvaluationRunRecord,
    ) -> Result<(), DatasetError> {
        let plan = &record.plan;
        if self.bundle_id != plan.bundle_id
            || self.bundle_version != plan.bundle_version
            || self.bundle_sha256 != plan.bundle_sha256
        {
            return Err(DatasetError::InvalidInput("report_run_bundle_mismatch"));
        }
        if self.evaluator_version != plan.evaluator_version {
            return Err(DatasetError::InvalidInput("report_evaluator_mismatch"));
        }
        validate_artifact_versions_against_plan(&self.artifact_versions, plan)?;
        if !self
            .run_record_ids
            .iter()
            .any(|id| id == &record.immutable_run_id)
        {
            return Err(DatasetError::InvalidInput(
                "report_missing_run_record_reference",
            ));
        }
        Ok(())
    }

    /// Verify that this report's bundle identity/version/digest match a
    /// currently sealed, internally valid evaluation bundle.
    pub fn validate_for_bundle(&self, bundle: &EvaluationBundle) -> Result<(), DatasetError> {
        self.validate()?;
        bundle.verify_split_proof_hashes()?;
        self.validate_bundle_identity(bundle)
    }

    /// Verify that this report references and matches the frozen run record
    /// that produced it.
    pub fn validate_for_run_record(
        &self,
        record: &EvaluationRunRecord,
    ) -> Result<(), DatasetError> {
        self.validate()?;
        record.validate()?;
        self.validate_run_record_identity(record)
    }
}

fn validate_artifact_versions_against_plan(
    versions: &BTreeMap<String, String>,
    plan: &EvaluationRunPlan,
) -> Result<(), DatasetError> {
    let expected = [
        ("pipeline_version", plan.pipeline_version.as_str()),
        ("encoder_artifact_id", plan.encoder_artifact_id.as_str()),
        (
            "encoder_artifact_sha256",
            plan.encoder_artifact_sha256.as_str(),
        ),
        ("tokenizer_revision", plan.tokenizer_revision.as_str()),
        ("normalization_version", plan.normalization_version.as_str()),
        ("chunking_version", plan.chunking_version.as_str()),
        ("scorer_version", plan.scorer_version.as_str()),
        ("calibration_version", plan.calibration_version.as_str()),
        (
            "threshold_policy_version",
            plan.threshold_policy_version.as_str(),
        ),
        ("evaluator_version", plan.evaluator_version.as_str()),
        ("evaluator_sha256", plan.evaluator_sha256.as_str()),
    ];
    for (name, value) in expected {
        if versions.get(name).map(String::as_str) != Some(value) {
            return Err(DatasetError::InvalidInput(
                "report_artifact_traceability_mismatch",
            ));
        }
    }
    Ok(())
}

fn validate_hard_negative_gaps(value: &ReportValue) -> Result<(), DatasetError> {
    let ReportValue::Object(classes) = value else {
        return Err(DatasetError::InvalidInput(
            "hard_negative_fpr_must_be_object",
        ));
    };
    for (class, estimate) in classes {
        if !HARD_NEGATIVE_CLASS_NAMES.contains(&class.as_str()) {
            return Err(DatasetError::InvalidInput("unknown_hard_negative_class"));
        }
        let ReportValue::Object(fields) = estimate else {
            return Err(DatasetError::InvalidInput(
                "hard_negative_estimate_must_be_object",
            ));
        };
        let numeric_value = matches!(fields.get("value"), Some(ReportValue::Number(_)));
        let n = match fields.get("n") {
            Some(ReportValue::Number(number)) if *number >= 0.0 => *number,
            _ => {
                return Err(DatasetError::InvalidInput(
                    "hard_negative_estimate_missing_count",
                ));
            }
        };
        let status_is_unavailable = match fields.get("status") {
            Some(ReportValue::String(status)) => {
                matches!(status.as_str(), "insufficient_data" | "unavailable")
            }
            _ => false,
        };
        if numeric_value {
            if n == 0.0 || status_is_unavailable {
                return Err(DatasetError::InvalidInput(
                    "hard_negative_fpr_claimed_without_support",
                ));
            }
            let Some(ReportValue::Number(value)) = fields.get("value") else {
                return Err(DatasetError::InvalidInput(
                    "hard_negative_estimate_must_be_object",
                ));
            };
            if !(0.0..=1.0).contains(value) || status_is_unavailable {
                return Err(DatasetError::InvalidInput("hard_negative_fpr_out_of_range"));
            }
        } else if !status_is_unavailable {
            return Err(DatasetError::InvalidInput(
                "hard_negative_estimate_must_be_object",
            ));
        }
    }
    Ok(())
}

/// Validate the report against both a sealed bundle and the frozen run record
/// that produced it, including artifact-version traceability.
pub fn validate_report_bundle_and_run(
    report: &EvaluationReport,
    bundle: &EvaluationBundle,
    record: &EvaluationRunRecord,
) -> Result<(), DatasetError> {
    report.validate()?;
    bundle.verify_split_proof_hashes()?;
    report.validate_bundle_identity(bundle)?;
    record.validate()?;
    report.validate_run_record_identity(record)?;
    Ok(())
}
