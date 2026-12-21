//! Typed development-fixture record for the M1 model handoff (REQ-065).
//!
//! A fixture is either an authorized real-content fixture (with authorization
//! and no locked-test rows) or an explicitly synthetic development-only fixture
//! with recorded generation provenance. It carries the six-field exchange and
//! companion metadata only; adjudications and resolver access are not part of
//! this record.

use std::collections::{BTreeMap, BTreeSet};

use crate::validation::{is_sha256_hex, require_present, validate_authorization};
use crate::{DatasetError, DatasetSplitExchange, ExampleMetadata, IngestionAuthorization, Split};

/// Recorded origin of a synthetic fixture. Raw content is never stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationProvenance {
    pub generator_name: String,
    pub generator_source: String,
    pub generator_source_sha256: String,
    pub command: String,
    pub deterministic: bool,
    pub seed: Option<String>,
    pub generated_on: String,
    pub method: String,
}

impl GenerationProvenance {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.generator_name, "missing_generator_name")?;
        require_present(&self.generator_source, "missing_generator_source")?;
        if !is_sha256_hex(&self.generator_source_sha256) {
            return Err(DatasetError::InvalidInput(
                "invalid_generator_source_sha256",
            ));
        }
        require_present(&self.command, "missing_generator_command")?;
        require_present(&self.generated_on, "missing_generated_on")?;
        require_present(&self.method, "missing_generation_method")?;
        if let Some(seed) = &self.seed {
            require_present(seed, "empty_generation_seed")?;
        }
        Ok(())
    }
}

/// Versioned M1 development fixture handed to the model subproject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopmentFixture {
    pub fixture_id: String,
    pub fixture_version: String,
    pub ontology_version: String,
    pub authorization: Option<IngestionAuthorization>,
    pub synthetic: bool,
    pub generation_provenance: Option<GenerationProvenance>,
    /// Opaque content reference (for example file ID or relative path) to the
    /// expected SHA-256 of its immutable bytes.
    pub content_hashes: BTreeMap<String, String>,
    pub exchange: DatasetSplitExchange,
    pub metadata: BTreeMap<String, ExampleMetadata>,
}

impl DevelopmentFixture {
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.fixture_id, "missing_fixture_id")?;
        require_present(&self.fixture_version, "missing_fixture_version")?;
        require_present(&self.ontology_version, "missing_ontology_version")?;

        if self.synthetic {
            if self.authorization.is_some() {
                return Err(DatasetError::InvalidInput(
                    "synthetic_fixture_has_authorization",
                ));
            }
            let provenance = self
                .generation_provenance
                .as_ref()
                .ok_or(DatasetError::InvalidInput("missing_generation_provenance"))?;
            provenance.validate()?;
        } else {
            let authorization = self
                .authorization
                .as_ref()
                .ok_or(DatasetError::InvalidInput(
                    "real_fixture_missing_authorization",
                ))?;
            validate_authorization(authorization)?;
            if let Some(provenance) = &self.generation_provenance {
                provenance.validate()?;
            }
        }

        if self.content_hashes.is_empty() {
            return Err(DatasetError::InvalidInput("missing_content_hashes"));
        }
        for (reference, hash) in &self.content_hashes {
            require_present(reference, "missing_content_hash_reference")?;
            if !is_sha256_hex(hash) {
                return Err(DatasetError::InvalidInput("invalid_content_sha256"));
            }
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
            if self.synthetic && row.split != Split::Train {
                return Err(DatasetError::InvalidInput(
                    "synthetic_fixture_outside_train",
                ));
            }

            let metadata = self
                .metadata
                .get(&row.example_id)
                .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
            if self.synthetic && !metadata.synthetic {
                return Err(DatasetError::InvalidInput(
                    "synthetic_fixture_row_not_marked_synthetic",
                ));
            }
            if metadata.synthetic && row.split != Split::Train {
                return Err(DatasetError::InvalidInput("synthetic_row_outside_train"));
            }
            require_present(&metadata.adjudication_id, "missing_adjudication_id")?;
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
