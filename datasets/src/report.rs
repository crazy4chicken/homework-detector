//! B-side frozen evaluation report wrapper aligned with the model-owned
//! `EvaluationReport` shape (REQ-065).
//!
//! The model evaluator computes metrics and ablations. This record packages
//! those aggregate outputs with B's version, provenance, limitations, public
//! summary, and cleanup reference. It never embeds raw submission content.

use std::collections::BTreeMap;

use crate::validation::{is_sha256_hex, require_present};
use crate::{CleanupRecord, DatasetError, EvaluationBundle, EvaluationRunRecord};

/// Small dependency-free JSON-like value for aggregate evaluator report maps.
/// Raw submission content must never be placed in these values.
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
    pub cleanup_record_reference: Option<String>,
    pub public_summary_zh: String,
}

impl EvaluationReport {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.report_id, "missing_report_id")?;
        require_present(&self.report_version, "missing_report_version")?;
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
        match &self.cleanup_record_reference {
            Some(reference) => require_present(reference, "empty_cleanup_record_reference")?,
            None if self.status == EvaluationReportStatus::Final => {
                return Err(DatasetError::InvalidInput(
                    "final_report_missing_cleanup_reference",
                ));
            }
            None => {}
        }
        Ok(())
    }

    /// Verify that this report's bundle identity/version/digest match a
    /// currently sealed, internally valid evaluation bundle.
    pub fn validate_for_bundle(&self, bundle: &EvaluationBundle) -> Result<(), DatasetError> {
        self.validate()?;
        bundle.verify_split_proof_hashes()?;
        if self.bundle_id != bundle.bundle_id || self.bundle_version != bundle.bundle_version {
            return Err(DatasetError::InvalidInput("report_bundle_mismatch"));
        }
        if self.bundle_sha256 != bundle.compute_bundle_sha256() {
            return Err(DatasetError::InvalidInput("report_bundle_sha256_mismatch"));
        }
        Ok(())
    }

    /// Verify that this report references and matches the frozen run record
    /// that produced it.
    pub fn validate_for_run_record(
        &self,
        record: &EvaluationRunRecord,
    ) -> Result<(), DatasetError> {
        self.validate()?;
        record.validate()?;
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

    /// Verify the report's cleanup reference names the supplied audit record
    /// and that the record's affected report versions include this report.
    pub fn validate_cleanup_reference(&self, cleanup: &CleanupRecord) -> Result<(), DatasetError> {
        cleanup.validate()?;
        let report_reference = format!("{}@{}", self.report_id, self.report_version);
        match &self.cleanup_record_reference {
            Some(reference) => {
                if reference != &cleanup.cleanup_id {
                    return Err(DatasetError::InvalidInput("cleanup_reference_mismatch"));
                }
                if !cleanup
                    .affected_report_versions
                    .iter()
                    .any(|version| version == &report_reference)
                {
                    return Err(DatasetError::InvalidInput(
                        "report_missing_from_cleanup_record",
                    ));
                }
                Ok(())
            }
            None if self.status == EvaluationReportStatus::Final => Err(
                DatasetError::InvalidInput("final_report_missing_cleanup_reference"),
            ),
            None => Ok(()),
        }
    }
}
