//! Typed cleanup and retention audit records (REQ-065).

use std::collections::BTreeSet;

use crate::DatasetError;
use crate::validation::{is_sha256_hex, require_present};

/// One removed, invalidated, or retained object in a cleanup record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupObject {
    pub object_reference: String,
    pub object_sha256: String,
    pub operator: String,
    pub date: String,
    pub verification_result: String,
}

impl CleanupObject {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.object_reference, "missing_cleanup_object_reference")?;
        if !is_sha256_hex(&self.object_sha256) {
            return Err(DatasetError::InvalidInput("invalid_cleanup_object_sha256"));
        }
        require_present(&self.operator, "missing_cleanup_operator")?;
        require_present(&self.date, "missing_cleanup_date")?;
        require_present(
            &self.verification_result,
            "missing_cleanup_verification_result",
        )?;
        Ok(())
    }
}

/// Audit record for a completed cleanup or withdrawal action.
///
/// The three object lists cover working copies, caches, temporary extracts,
/// content-bearing logs, and withdrawn-data derived artifacts as required by
/// the authorized retention policy. An object reference may appear in only one
/// list, so it cannot be both removed and retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupRecord {
    pub cleanup_id: String,
    pub affected_bundle_versions: Vec<String>,
    pub affected_run_versions: Vec<String>,
    pub affected_report_versions: Vec<String>,
    pub removed: Vec<CleanupObject>,
    pub invalidated: Vec<CleanupObject>,
    pub retained: Vec<CleanupObject>,
}

impl CleanupRecord {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.cleanup_id, "missing_cleanup_id")?;

        let mut has_affected_reference = false;
        for references in [
            &self.affected_bundle_versions,
            &self.affected_run_versions,
            &self.affected_report_versions,
        ] {
            for reference in references {
                require_present(reference, "empty_affected_version_reference")?;
                has_affected_reference = true;
            }
        }
        if !has_affected_reference {
            return Err(DatasetError::InvalidInput(
                "missing_affected_version_reference",
            ));
        }

        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut object_count = 0usize;
        for objects in [&self.removed, &self.invalidated, &self.retained] {
            for object in objects {
                object.validate()?;
                if !seen.insert(object.object_reference.as_str()) {
                    return Err(DatasetError::InvalidInput("duplicate_cleanup_object"));
                }
                object_count += 1;
            }
        }
        if object_count == 0 {
            return Err(DatasetError::InvalidInput("empty_cleanup_record"));
        }
        Ok(())
    }
}
