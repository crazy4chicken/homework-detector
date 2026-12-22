//! Typed development-fixture record for the M1 model handoff (REQ-065).
//!
//! A fixture is either a real-content fixture (with a declared scope
//! and no locked-test rows) or an explicitly synthetic development-only fixture
//! with recorded generation provenance. It carries the six-field exchange and
//! companion metadata only; adjudications and resolver access are not part of
//! this record.

use std::collections::{BTreeMap, BTreeSet};

use crate::validation::{is_iso_date, is_lower_sha256_hex, require_present, validate_scope};
use crate::{DatasetError, DatasetScope, DatasetSplitExchange, ExampleMetadata, Split};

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
        if !is_lower_sha256_hex(&self.generator_source_sha256) {
            return Err(DatasetError::InvalidInput(
                "invalid_generator_source_sha256",
            ));
        }
        require_present(&self.command, "missing_generator_command")?;
        require_present(&self.generated_on, "missing_generated_on")?;
        if !is_iso_date(&self.generated_on) {
            return Err(DatasetError::InvalidInput("invalid_generated_on"));
        }
        require_present(&self.method, "missing_generation_method")?;
        if let Some(seed) = &self.seed {
            require_present(seed, "empty_generation_seed")?;
        }
        Ok(())
    }
}

/// Minimal manifest identity expected from a standalone development fixture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureManifest {
    pub package_id: String,
    pub package_version: String,
    pub schema_version: String,
    pub package_kind: crate::PackageKind,
    pub ontology_version: String,
}

/// Versioned M1 development fixture handed to the model subproject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopmentFixture {
    pub fixture_id: String,
    pub fixture_version: String,
    pub ontology_version: String,
    pub scope: Option<DatasetScope>,
    /// Manifest identity carried by the standalone M1 sample.
    pub manifest: FixtureManifest,
    /// Explicit expected fixture properties exercised by consumers.
    pub expected_properties: BTreeMap<String, String>,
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
        crate::validation::validate_token(&self.fixture_id, "missing_fixture_id")?;
        crate::validation::validate_token(&self.fixture_version, "missing_fixture_version")?;
        crate::validation::validate_token(&self.ontology_version, "missing_ontology_version")?;
        if self.manifest.package_id != self.fixture_id
            || self.manifest.package_version != self.fixture_version
            || self.manifest.ontology_version != self.ontology_version
            || self.manifest.schema_version != "1"
            || self.manifest.package_kind != crate::PackageKind::Full
        {
            return Err(DatasetError::InvalidInput("fixture_manifest_mismatch"));
        }
        if self.expected_properties.is_empty() {
            return Err(DatasetError::InvalidInput("missing_expected_properties"));
        }
        for (property, value) in &self.expected_properties {
            require_present(property, "empty_expected_property_key")?;
            require_present(value, "empty_expected_property_value")?;
        }

        if self.synthetic {
            if self.scope.is_some() {
                return Err(DatasetError::InvalidInput("synthetic_fixture_has_scope"));
            }
            let provenance = self
                .generation_provenance
                .as_ref()
                .ok_or(DatasetError::InvalidInput("missing_generation_provenance"))?;
            provenance.validate()?;
        } else {
            let scope = self
                .scope
                .as_ref()
                .ok_or(DatasetError::InvalidInput("real_fixture_missing_scope"))?;
            validate_scope(scope)?;
            if let Some(provenance) = &self.generation_provenance {
                provenance.validate()?;
            }
        }

        if self.content_hashes.is_empty() {
            return Err(DatasetError::InvalidInput("missing_content_hashes"));
        }
        for (reference, hash) in &self.content_hashes {
            require_present(reference, "missing_content_hash_reference")?;
            if !is_lower_sha256_hex(hash) {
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
