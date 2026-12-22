//! Typed development-fixture record for the M1 model handoff (REQ-065).
//!
//! A fixture carries the six-field exchange, fixture-format companion
//! metadata, and fixture adjudications only. Adjudicator/date provenance,
//! historical description/status notes, computed statistics, check booleans,
//! and README files are not part of this record.

use std::collections::{BTreeMap, BTreeSet};

use crate::validation::{
    is_lower_sha256_hex, require_present, validate_adjudication, validate_token,
};
use crate::{Adjudication, DatasetError, DatasetSplitExchange, HardNegativeClass, Split};

/// Manifest identity of a standalone development fixture (schema version "2").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureManifest {
    pub schema_version: String,
    pub fixture_version: String,
    pub ontology_version: String,
    pub artifact_sha256: BTreeMap<String, String>,
}

/// Per-example fixture companion metadata retained beside the exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureMetadata {
    pub hard_negative_class: Option<HardNegativeClass>,
    pub synthetic: bool,
    pub adjudication_id: String,
}

/// Versioned M1 development fixture handed to the model subproject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopmentFixture {
    pub manifest: FixtureManifest,
    pub exchange: DatasetSplitExchange,
    pub metadata: BTreeMap<String, FixtureMetadata>,
    pub adjudications: BTreeMap<String, Adjudication>,
}

impl DevelopmentFixture {
    pub fn validate(&self) -> Result<(), DatasetError> {
        validate_token(
            &self.manifest.fixture_version,
            "missing_fixture_version",
        )?;
        validate_token(
            &self.manifest.ontology_version,
            "missing_ontology_version",
        )?;
        if self.manifest.schema_version != "2" {
            return Err(DatasetError::InvalidInput("fixture_manifest_mismatch"));
        }
        if self.manifest.artifact_sha256.is_empty() {
            return Err(DatasetError::InvalidInput("missing_artifact_sha256"));
        }
        for path in [
            "adjudications.json",
            "companion_metadata.json",
            "content_manifest.json",
            "exchange.json",
        ] {
            if !self.manifest.artifact_sha256.contains_key(path) {
                return Err(DatasetError::InvalidInput(
                    "missing_artifact_sha256_entry",
                ));
            }
        }
        for (path, hash) in &self.manifest.artifact_sha256 {
            if !matches!(
                path.as_str(),
                "adjudications.json"
                    | "companion_metadata.json"
                    | "content_manifest.json"
                    | "exchange.json"
                    | "strata.json"
            ) {
                return Err(DatasetError::InvalidInput(
                    "unexpected_artifact_sha256_entry",
                ));
            }
            if !is_lower_sha256_hex(hash) {
                return Err(DatasetError::InvalidInput("invalid_artifact_sha256"));
            }
        }

        for (key, adjudication) in &self.adjudications {
            require_present(key, "missing_adjudication_id")?;
            if adjudication.adjudication_id != *key {
                return Err(DatasetError::InvalidInput("adjudication_key_mismatch"));
            }
            if adjudication.definition_version != self.manifest.ontology_version {
                return Err(DatasetError::InvalidInput(
                    "adjudication_definition_version_mismatch",
                ));
            }
            validate_adjudication(adjudication)?;
        }

        if self.exchange.examples.is_empty() {
            return Err(DatasetError::InvalidInput("empty_exchange"));
        }
        let mut row_ids: BTreeSet<&str> = BTreeSet::new();
        for row in &self.exchange.examples {
            require_present(&row.example_id, "missing_example_id")?;
            require_present(&row.left_id, "missing_left_id")?;
            require_present(&row.right_id, "missing_right_id")?;
            require_present(&row.source_group_id, "missing_source_group_id")?;
            if row.left_id == row.right_id {
                return Err(DatasetError::InvalidInput("self_pair"));
            }
            if !row_ids.insert(row.example_id.as_str()) {
                return Err(DatasetError::InvalidInput("duplicate_example_id"));
            }
            if row.split == Split::Test {
                return Err(DatasetError::InvalidInput(
                    "fixture_contains_locked_test_rows",
                ));
            }

            let metadata = self
                .metadata
                .get(&row.example_id)
                .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
            if metadata.synthetic && row.split != Split::Train {
                return Err(DatasetError::InvalidInput("synthetic_row_outside_train"));
            }
            require_present(&metadata.adjudication_id, "missing_adjudication_id")?;
            if !self.adjudications.contains_key(&metadata.adjudication_id) {
                return Err(DatasetError::InvalidInput("missing_adjudication_record"));
            }
        }

        if self.metadata.len() != row_ids.len()
            || !self
                .metadata
                .keys()
                .all(|key| row_ids.contains(key.as_str()))
        {
            return Err(DatasetError::InvalidInput("metadata_key_mismatch"));
        }
        Ok(())
    }
}
