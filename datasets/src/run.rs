//! Frozen evaluation run plan and immutable run record (REQ-065).
//!
//! These records describe a single frozen execution against a locked bundle.
//! They never carry test content or metric/ablation computations; the
//! model-owned evaluator computes those and `datasets/` records the run.

use std::collections::BTreeMap;

use crate::validation::{is_lower_sha256_hex, require_present};
use crate::{DatasetError, EvaluationBundle};

/// Run plan frozen before any held-out test execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationRunPlan {
    pub run_id: String,
    pub bundle_id: String,
    pub bundle_version: String,
    pub bundle_sha256: String,
    pub pipeline_version: String,
    pub encoder_artifact_id: String,
    pub encoder_artifact_sha256: String,
    pub tokenizer_revision: String,
    pub normalization_version: String,
    pub chunking_version: String,
    pub scorer_version: String,
    pub calibration_version: String,
    pub threshold_policy_version: String,
    pub evaluator_version: String,
    pub evaluator_sha256: String,
    pub configuration: BTreeMap<String, String>,
    pub seeds: BTreeMap<String, String>,
    pub runtime_environment_summary: String,
}

fn validate_named_values(
    values: &BTreeMap<String, String>,
    missing_key: &'static str,
    missing_value: &'static str,
) -> Result<(), DatasetError> {
    for (key, value) in values {
        require_present(key, missing_key)?;
        require_present(value, missing_value)?;
    }
    Ok(())
}

impl EvaluationRunPlan {
    pub fn validate(&self) -> Result<(), DatasetError> {
        crate::validation::validate_token(&self.run_id, "missing_run_id")?;
        require_present(&self.bundle_id, "missing_bundle_id")?;
        require_present(&self.bundle_version, "missing_bundle_version")?;
        if !is_lower_sha256_hex(&self.bundle_sha256) {
            return Err(DatasetError::InvalidInput("invalid_bundle_sha256"));
        }
        require_present(&self.pipeline_version, "missing_pipeline_version")?;
        require_present(&self.encoder_artifact_id, "missing_encoder_artifact_id")?;
        if !is_lower_sha256_hex(&self.encoder_artifact_sha256) {
            return Err(DatasetError::InvalidInput(
                "invalid_encoder_artifact_sha256",
            ));
        }
        require_present(&self.tokenizer_revision, "missing_tokenizer_revision")?;
        require_present(&self.normalization_version, "missing_normalization_version")?;
        require_present(&self.chunking_version, "missing_chunking_version")?;
        require_present(&self.scorer_version, "missing_scorer_version")?;
        require_present(&self.calibration_version, "missing_calibration_version")?;
        require_present(
            &self.threshold_policy_version,
            "missing_threshold_policy_version",
        )?;
        require_present(&self.evaluator_version, "missing_evaluator_version")?;
        if !is_lower_sha256_hex(&self.evaluator_sha256) {
            return Err(DatasetError::InvalidInput("invalid_evaluator_sha256"));
        }
        validate_named_values(
            &self.configuration,
            "missing_configuration_key",
            "missing_configuration_value",
        )?;
        if self.configuration.is_empty() {
            return Err(DatasetError::InvalidInput("missing_configuration"));
        }
        validate_named_values(&self.seeds, "missing_seed_key", "missing_seed_value")?;
        if self.seeds.is_empty() {
            return Err(DatasetError::InvalidInput("missing_seeds"));
        }
        require_present(
            &self.runtime_environment_summary,
            "missing_runtime_environment_summary",
        )?;
        Ok(())
    }

    /// Validate the plan and check that it targets the same bundle identity and
    /// version as the supplied bundle. The bundle digest itself is checked by
    /// the content-addressing layer that froze the bundle bytes.
    pub fn validate_for_bundle(&self, bundle: &EvaluationBundle) -> Result<(), DatasetError> {
        self.validate()?;
        bundle.verify_split_proof_hashes()?;
        if self.bundle_id != bundle.bundle_id || self.bundle_version != bundle.bundle_version {
            return Err(DatasetError::InvalidInput("run_plan_bundle_mismatch"));
        }
        if self.bundle_sha256 != bundle.compute_bundle_sha256() {
            return Err(DatasetError::InvalidInput(
                "run_plan_bundle_sha256_mismatch",
            ));
        }
        Ok(())
    }
}

/// Status recorded for one immutable evaluation run record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluationRunStatus {
    Completed,
    Failed,
    Incomplete,
}

/// Frozen record of a single independent evaluation execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationRunRecord {
    pub immutable_run_id: String,
    pub run_version: String,
    pub plan: EvaluationRunPlan,
    pub status: EvaluationRunStatus,
    pub result_sha256: Option<String>,
    pub report_sha256: Option<String>,
    pub coverage_notes: Option<String>,
    pub error_notes: Option<String>,
    pub rerun_reason: Option<String>,
    pub supersedes_run_record_id: Option<String>,
}

impl EvaluationRunRecord {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.immutable_run_id, "missing_immutable_run_id")?;
        require_present(&self.run_version, "missing_run_version")?;
        self.plan.validate()?;

        if let Some(hash) = &self.result_sha256
            && !is_lower_sha256_hex(hash)
        {
            return Err(DatasetError::InvalidInput("invalid_result_sha256"));
        }
        if let Some(hash) = &self.report_sha256
            && !is_lower_sha256_hex(hash)
        {
            return Err(DatasetError::InvalidInput("invalid_report_sha256"));
        }
        if self.status == EvaluationRunStatus::Completed && self.result_sha256.is_none() {
            return Err(DatasetError::InvalidInput(
                "completed_run_missing_result_sha256",
            ));
        }
        if let Some(previous) = &self.supersedes_run_record_id {
            require_present(previous, "empty_supersedes_run_record_id")?;
            match &self.rerun_reason {
                Some(reason) if !reason.trim().is_empty() => {}
                _ => return Err(DatasetError::InvalidInput("missing_rerun_reason")),
            }
        }
        Ok(())
    }
}
