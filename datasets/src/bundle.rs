//! Offline evaluation bundle and split-proof records (REQ-065).
//!
//! These are content-addressed data contracts for B-controlled evaluation. They
//! never embed raw content in the six-field exchange or companion metadata and
//! they are not a runtime transport between `core/` and `model/`.

use std::collections::{BTreeMap, BTreeSet};

use crate::validation::component_id_for_members;
use crate::validation::{
    is_lower_sha256_hex, is_sha256_hex, require_present, validate_adjudication, validate_scope,
};
use crate::{
    Adjudication, CalibrationPart, DatasetError, DatasetScope, DatasetSplitExchange,
    ExampleMetadata, ForcedConstraints, HardNegativeClass, LeakageUnit, Side, Split,
};

/// Per-example slice tags carried beside the exchange, keyed by `example_id`.
///
/// An absent tag is allowed in the record but represents an unsupported slice;
/// callers must report it as unsupported instead of silently pooling it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExampleStratum {
    pub modality: Option<String>,
    pub language: Option<String>,
    pub length_regime: Option<String>,
    pub cohort_size_regime: Option<String>,
    pub group_size_regime: Option<String>,
    pub assignment_family: Option<String>,
}

impl ExampleStratum {
    /// Names of the slice tags that are absent for this example.
    pub fn unsupported_tags(&self) -> Vec<&'static str> {
        let mut unsupported = Vec::new();
        if self.modality.is_none() {
            unsupported.push("modality");
        }
        if self.language.is_none() {
            unsupported.push("language");
        }
        if self.length_regime.is_none() {
            unsupported.push("length_regime");
        }
        if self.cohort_size_regime.is_none() {
            unsupported.push("cohort_size_regime");
        }
        if self.group_size_regime.is_none() {
            unsupported.push("group_size_regime");
        }
        if self.assignment_family.is_none() {
            unsupported.push("assignment_family");
        }
        unsupported
    }
}

/// One content reference and its expected immutable digest.
///
/// `cohort_id` is the cohort of the referenced side's submission. It is stored
/// only in the manifest used by the authorized resolver, never in an exchange
/// row or companion metadata record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentManifestEntry {
    pub example_id: String,
    pub side: Side,
    pub file_id: String,
    pub cohort_id: String,
    pub content_sha256: String,
    pub byte_length: u64,
}

/// Content references and hashes resolved through `AuthorizedContentResolver`.
/// Raw content is deliberately not part of the manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentManifest {
    pub entries: Vec<ContentManifestEntry>,
}

/// Optional time- or offering-held-out unit kind recorded by a split proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HeldOutUnitKind {
    Time,
    Offering,
}

/// Hash-sealed proof carried alongside the exchange, never inside its rows.
///
/// `counts_by_split` counts examples. `unit_assignments` lists the independent
/// leakage units assigned to each split. The boolean and edge-count fields are
/// recorded verification results; a valid proof requires the zero-crossing and
/// synthetic-train-only checks to have passed and zero crossing
/// near-duplicate edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitProof {
    pub policy_version: String,
    pub seed: String,
    pub ontology_version: String,
    pub near_duplicate_version: String,
    pub counts_by_split: BTreeMap<Split, u64>,
    pub unit_assignments: BTreeMap<Split, Vec<LeakageUnit>>,
    pub target_group_counts: BTreeMap<Split, u64>,
    pub actual_group_counts: BTreeMap<Split, u64>,
    pub target_example_counts: BTreeMap<Split, u64>,
    pub group_count_deviations: BTreeMap<Split, i64>,
    pub forced_constraints: ForcedConstraints,
    pub hard_negative_class_counts: BTreeMap<HardNegativeClass, BTreeMap<Split, u64>>,
    pub calibration_fit_component_ids: Vec<String>,
    pub calibration_check_component_ids: Vec<String>,
    pub calibration_fit_group_count: u64,
    pub calibration_check_group_count: u64,
    pub calibration_fit_example_count: u64,
    pub calibration_check_example_count: u64,
    pub blocked_or_unsupported_strata: Vec<String>,
    pub zero_crossing_verified: bool,
    pub near_duplicate_edges_crossing_splits: u64,
    pub synthetic_train_only_verified: bool,
    pub held_out_unit_kind: Option<HeldOutUnitKind>,
    pub exchange_sha256: String,
    pub metadata_sha256: String,
    pub adjudication_sha256: String,
    pub content_manifest_sha256: String,
    pub immutable_version: String,
    pub package_kind: crate::PackageKind,
    pub source_package_sha256: Option<String>,
    pub source_split_proof_sha256: Option<String>,
}

impl SplitProof {
    /// Validate the proof's own required fields and recorded verification
    /// outcomes. Digest matching against serialized artifacts is the caller's
    /// content-addressing responsibility.
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.policy_version, "missing_policy_version")?;
        if self.policy_version != crate::GROUPED_SPLIT_POLICY_VERSION {
            return Err(DatasetError::InvalidInput("unsupported_policy_version"));
        }
        require_present(&self.seed, "missing_seed")?;
        require_present(&self.ontology_version, "missing_ontology_version")?;
        if self.near_duplicate_version != crate::NEAR_DUPLICATE_VERSION {
            return Err(DatasetError::InvalidInput("invalid_near_duplicate_version"));
        }
        require_present(&self.immutable_version, "missing_immutable_version")?;
        let included_splits: &[Split] = match self.package_kind {
            crate::PackageKind::Full => &[Split::Train, Split::Calibration, Split::Test],
            crate::PackageKind::DevelopmentSubset => &[Split::Train, Split::Calibration],
        };
        let has_exact_split_keys = |keys: BTreeSet<Split>| {
            keys == included_splits.iter().copied().collect::<BTreeSet<_>>()
        };
        for keys in [
            self.counts_by_split.keys().copied().collect(),
            self.target_group_counts.keys().copied().collect(),
            self.actual_group_counts.keys().copied().collect(),
            self.target_example_counts.keys().copied().collect(),
        ] {
            if !has_exact_split_keys(keys) {
                return Err(DatasetError::InvalidInput("split_proof_key_mismatch"));
            }
        }
        if self
            .group_count_deviations
            .keys()
            .copied()
            .collect::<BTreeSet<_>>()
            != included_splits.iter().copied().collect::<BTreeSet<_>>()
        {
            return Err(DatasetError::InvalidInput("split_proof_key_mismatch"));
        }
        if self
            .unit_assignments
            .keys()
            .copied()
            .collect::<BTreeSet<_>>()
            != included_splits.iter().copied().collect::<BTreeSet<_>>()
        {
            return Err(DatasetError::InvalidInput("split_proof_key_mismatch"));
        }
        let valid_source_hash = |value: &Option<String>| {
            value.as_deref().is_some_and(|digest| {
                is_sha256_hex(digest)
                    && digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        };
        match self.package_kind {
            crate::PackageKind::Full => {
                if self.source_package_sha256.is_some() || self.source_split_proof_sha256.is_some()
                {
                    return Err(DatasetError::InvalidInput(
                        "full_package_source_hash_present",
                    ));
                }
            }
            crate::PackageKind::DevelopmentSubset => {
                if !valid_source_hash(&self.source_package_sha256)
                    || !valid_source_hash(&self.source_split_proof_sha256)
                {
                    return Err(DatasetError::InvalidInput("invalid_package_source_hashes"));
                }
            }
        }
        for class in HardNegativeClass::ALL {
            let counts =
                self.hard_negative_class_counts
                    .get(&class)
                    .ok_or(DatasetError::InvalidInput(
                        "missing_hard_negative_class_counts",
                    ))?;
            for split in [Split::Train, Split::Calibration, Split::Test] {
                if self.package_kind == crate::PackageKind::DevelopmentSubset
                    && split == Split::Test
                {
                    continue;
                }
                if !counts.contains_key(&split) {
                    return Err(DatasetError::InvalidInput(
                        "missing_hard_negative_split_count",
                    ));
                }
            }
        }

        if !is_lower_sha256_hex(&self.exchange_sha256) {
            return Err(DatasetError::InvalidInput("invalid_exchange_sha256"));
        }
        if !is_lower_sha256_hex(&self.metadata_sha256) {
            return Err(DatasetError::InvalidInput("invalid_metadata_sha256"));
        }
        if !is_lower_sha256_hex(&self.adjudication_sha256) {
            return Err(DatasetError::InvalidInput("invalid_adjudication_sha256"));
        }
        if !is_lower_sha256_hex(&self.content_manifest_sha256) {
            return Err(DatasetError::InvalidInput(
                "invalid_content_manifest_sha256",
            ));
        }

        for split in included_splits {
            let target = self.target_group_counts[split];
            let actual = self.actual_group_counts[split];
            let deviation = self.group_count_deviations[split];
            if deviation != actual as i64 - target as i64 {
                return Err(DatasetError::InvalidInput("group_count_deviation_mismatch"));
            }
            if self.counts_by_split[split] == 0 && self.package_kind == crate::PackageKind::Full {
                return Err(DatasetError::SplitLeakage);
            }
        }
        if self.actual_group_counts[&included_splits[0]] == 0
            || self.actual_group_counts[&included_splits[1]] == 0
        {
            return Err(DatasetError::SplitLeakage);
        }
        if self.calibration_fit_group_count != self.calibration_fit_component_ids.len() as u64
            || self.calibration_check_group_count
                != self.calibration_check_component_ids.len() as u64
        {
            return Err(DatasetError::InvalidInput(
                "calibration_component_count_mismatch",
            ));
        }
        let calibration_ids_overlap = self
            .calibration_fit_component_ids
            .iter()
            .any(|id| self.calibration_check_component_ids.contains(id));
        if calibration_ids_overlap {
            return Err(DatasetError::InvalidInput("calibration_component_overlap"));
        }
        let mut calibration_ids_seen = BTreeSet::new();
        for id in self
            .calibration_fit_component_ids
            .iter()
            .chain(self.calibration_check_component_ids.iter())
        {
            if !is_component_id(id) {
                return Err(DatasetError::InvalidInput("invalid_component_id"));
            }
            if !calibration_ids_seen.insert(id.as_str()) {
                return Err(DatasetError::InvalidInput(
                    "duplicate_calibration_component",
                ));
            }
        }
        if self.calibration_fit_group_count != self.calibration_check_group_count
            && self.calibration_fit_group_count != self.calibration_check_group_count + 1
        {
            return Err(DatasetError::InvalidInput(
                "calibration_component_count_mismatch",
            ));
        }
        match self.held_out_unit_kind {
            Some(_) if self.forced_constraints.held_out_components_to_test == 0 => {
                return Err(DatasetError::InvalidInput(
                    "held_out_kind_without_held_out_components",
                ));
            }
            None if self.forced_constraints.held_out_components_to_test != 0 => {
                return Err(DatasetError::InvalidInput(
                    "held_out_components_without_kind",
                ));
            }
            _ => {}
        }

        if !self.zero_crossing_verified {
            return Err(DatasetError::InvalidInput("zero_crossing_not_verified"));
        }
        if self.near_duplicate_edges_crossing_splits != 0 {
            return Err(DatasetError::InvalidInput(
                "near_duplicate_edges_cross_splits",
            ));
        }
        if !self.synthetic_train_only_verified {
            return Err(DatasetError::InvalidInput(
                "synthetic_train_only_not_verified",
            ));
        }

        let mut assigned: BTreeMap<&LeakageUnit, Split> = BTreeMap::new();
        for (split, units) in &self.unit_assignments {
            if !included_splits.contains(split) {
                return Err(DatasetError::InvalidInput("unexpected_split_proof_key"));
            }
            if units.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(DatasetError::InvalidInput("unit_assignments_not_sorted"));
            }
            for unit in units {
                require_present(&unit.id, "empty_leakage_unit_id")?;
                match assigned.get(unit) {
                    Some(existing) if existing != split => {
                        return Err(DatasetError::SplitLeakage);
                    }
                    Some(_) => {}
                    None => {
                        assigned.insert(unit, *split);
                    }
                }
            }
        }
        Ok(())
    }

    /// Canonical `split_proof.json` bytes as a UTF-8 JSON string.
    pub fn to_json_string(&self) -> String {
        crate::canonical::split_proof_json(self)
    }
}

pub(crate) fn is_component_id(value: &str) -> bool {
    value
        .strip_prefix("component-")
        .is_some_and(is_lower_sha256_hex)
}

/// Offline, hash-sealed evaluation bundle for B-controlled evaluation.
///
/// The six-field exchange is unchanged. Companion metadata, adjudications/gold
/// spans, strata, split proof, and the content manifest travel alongside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationBundle {
    pub bundle_id: String,
    pub bundle_version: String,
    pub scope: DatasetScope,
    pub ontology_version: String,
    pub policy_version: String,
    pub seed: String,
    pub exchange: DatasetSplitExchange,
    pub metadata: BTreeMap<String, ExampleMetadata>,
    pub adjudications: BTreeMap<String, Adjudication>,
    pub strata: BTreeMap<String, ExampleStratum>,
    pub calibration_partition: BTreeMap<String, CalibrationPart>,
    pub split_proof: SplitProof,
    pub content_manifest: ContentManifest,
    /// Adapter provenance for a bundle projected from a fully validated
    /// canonical package. It binds the preserved original proof and original
    /// package identity to a separate domain-separated projection identity.
    /// `None` for directly sealed standalone fixture bundles.
    pub package_projection: Option<crate::PackageProjectionBinding>,
}

impl EvaluationBundle {
    /// Validate relational invariants that can be checked from the bundle
    /// alone: every row has metadata and strata, every adjudication resolves,
    /// gold spans resolve to manifest content and hashes, cohorts are covered
    /// by the authorization, and the split proof agrees with the exchange.
    ///
    /// Digest recomputation over serialized artifacts and actual custody of
    /// raw bytes remain the responsibility of the assembly/custody layer.
    pub fn validate(&self) -> Result<(), DatasetError> {
        require_present(&self.bundle_id, "missing_bundle_id")?;
        require_present(&self.bundle_version, "missing_bundle_version")?;
        require_present(&self.ontology_version, "missing_ontology_version")?;
        require_present(&self.policy_version, "missing_policy_version")?;
        require_present(&self.seed, "missing_seed")?;
        validate_scope(&self.scope)?;
        self.split_proof.validate()?;
        let included_splits: &[Split] =
            if self.split_proof.package_kind == crate::PackageKind::DevelopmentSubset {
                &[Split::Train, Split::Calibration]
            } else {
                &[Split::Train, Split::Calibration, Split::Test]
            };

        if self.split_proof.policy_version != self.policy_version {
            return Err(DatasetError::InvalidInput(
                "split_proof_policy_version_mismatch",
            ));
        }
        if self.split_proof.seed != self.seed {
            return Err(DatasetError::InvalidInput("split_proof_seed_mismatch"));
        }
        if self.split_proof.ontology_version != self.ontology_version {
            return Err(DatasetError::InvalidInput(
                "split_proof_ontology_version_mismatch",
            ));
        }
        if self.exchange.examples.is_empty() {
            return Err(DatasetError::InvalidInput("empty_exchange"));
        }

        // Adjudication map keys must match the record's own identifier and all
        // records must carry valid human-provenance fields.
        for (key, adjudication) in &self.adjudications {
            if key != &adjudication.adjudication_id {
                return Err(DatasetError::InvalidInput("adjudication_key_mismatch"));
            }
            validate_adjudication(adjudication)?;
        }

        let authorized_cohorts: BTreeSet<&str> =
            self.scope.cohort_ids.iter().map(String::as_str).collect();

        // Validate manifest entries and derive per-example left/right cohorts.
        let mut manifest_keys: BTreeSet<(String, Side, String)> = BTreeSet::new();
        let mut left_cohorts: BTreeMap<&str, &str> = BTreeMap::new();
        let mut right_cohorts: BTreeMap<&str, &str> = BTreeMap::new();
        for entry in &self.content_manifest.entries {
            require_present(&entry.example_id, "missing_content_example_id")?;
            require_present(&entry.file_id, "missing_content_file_id")?;
            require_present(&entry.cohort_id, "missing_content_cohort_id")?;
            if !is_lower_sha256_hex(&entry.content_sha256) {
                return Err(DatasetError::InvalidInput("invalid_content_sha256"));
            }
            if !manifest_keys.insert((entry.example_id.clone(), entry.side, entry.file_id.clone()))
            {
                return Err(DatasetError::InvalidInput("duplicate_content_reference"));
            }
            if !authorized_cohorts.contains(entry.cohort_id.as_str()) {
                return Err(DatasetError::Unauthorized);
            }
            let side_cohorts = match entry.side {
                Side::Left => &mut left_cohorts,
                Side::Right => &mut right_cohorts,
            };
            match side_cohorts.get(entry.example_id.as_str()) {
                Some(existing) if *existing != entry.cohort_id.as_str() => {
                    return Err(DatasetError::InvalidInput("inconsistent_cohort_id"));
                }
                Some(_) => {}
                None => {
                    side_cohorts.insert(entry.example_id.as_str(), entry.cohort_id.as_str());
                }
            }
        }

        let mut row_ids: BTreeSet<&str> = BTreeSet::new();
        let mut source_group_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut submission_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut component_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut component_members: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut actual_counts: BTreeMap<Split, u64> = BTreeMap::new();
        actual_counts.insert(Split::Train, 0);
        actual_counts.insert(Split::Calibration, 0);
        actual_counts.insert(Split::Test, 0);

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
            if !included_splits.contains(&row.split) {
                return Err(DatasetError::InvalidInput(
                    "test_rows_in_development_subset",
                ));
            }
            *actual_counts.entry(row.split).or_insert(0) += 1;

            let left_cohort = left_cohorts
                .get(row.example_id.as_str())
                .ok_or(DatasetError::InvalidInput("missing_content_reference"))?;
            let right_cohort = right_cohorts
                .get(row.example_id.as_str())
                .ok_or(DatasetError::InvalidInput("missing_content_reference"))?;
            if left_cohort != right_cohort && !self.scope.cross_cohort_authorized {
                return Err(DatasetError::Unauthorized);
            }

            if let Some(existing) =
                source_group_splits.insert(row.source_group_id.as_str(), row.split)
                && existing != row.split
            {
                return Err(DatasetError::SplitLeakage);
            }
            for submission in [row.left_id.as_str(), row.right_id.as_str()] {
                if let Some(existing) = submission_splits.insert(submission, row.split)
                    && existing != row.split
                {
                    return Err(DatasetError::SplitLeakage);
                }
            }

            let metadata = self
                .metadata
                .get(&row.example_id)
                .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
            require_present(&metadata.component_id, "missing_component_id")?;
            if !is_component_id(&metadata.component_id) {
                return Err(DatasetError::InvalidInput("invalid_component_id"));
            }
            if let Some(existing) = component_splits.insert(&metadata.component_id, row.split)
                && existing != row.split
            {
                return Err(DatasetError::SplitLeakage);
            }
            if metadata.synthetic && row.split != Split::Train {
                return Err(DatasetError::SplitLeakage);
            }
            if metadata.hard_negative_class.is_some()
                && matches!(
                    row.label,
                    crate::Label::CopyingPositive | crate::Label::Uncertain
                )
            {
                return Err(DatasetError::InvalidInput(
                    "hard_negative_on_positive_or_uncertain",
                ));
            }
            component_members
                .entry(metadata.component_id.as_str())
                .or_default()
                .insert(row.example_id.as_str());
            let adjudication = self
                .adjudications
                .get(&metadata.adjudication_id)
                .ok_or(DatasetError::InvalidInput("missing_adjudication"))?;
            if adjudication.definition_version != self.ontology_version {
                return Err(DatasetError::InvalidInput(
                    "adjudication_ontology_version_mismatch",
                ));
            }
            for span in &adjudication.supporting_spans {
                let resolved = self.content_manifest.entries.iter().find(|entry| {
                    entry.example_id == row.example_id
                        && entry.side == span.side
                        && entry.file_id == span.file_id
                        && entry.content_sha256 == span.content_sha256
                });
                let entry = resolved.ok_or(DatasetError::InvalidInput("unresolved_gold_span"))?;
                if span.end_byte > entry.byte_length {
                    return Err(DatasetError::InvalidInput("gold_span_out_of_bounds"));
                }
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
        for (component_id, members) in &component_members {
            if component_id_for_members(members) != **component_id {
                return Err(DatasetError::InvalidInput("component_id_mismatch"));
            }
        }
        if self.strata.len() != row_ids.len()
            || !self.strata.keys().all(|key| row_ids.contains(key.as_str()))
        {
            return Err(DatasetError::InvalidInput("strata_key_mismatch"));
        }
        let calibration_ids: BTreeSet<&str> = self
            .exchange
            .examples
            .iter()
            .filter(|row| row.split == Split::Calibration)
            .map(|row| row.example_id.as_str())
            .collect();
        if self.calibration_partition.len() != calibration_ids.len()
            || !self
                .calibration_partition
                .keys()
                .all(|key| calibration_ids.contains(key.as_str()))
        {
            return Err(DatasetError::InvalidInput(
                "calibration_partition_key_mismatch",
            ));
        }
        if self
            .content_manifest
            .entries
            .iter()
            .any(|entry| !row_ids.contains(entry.example_id.as_str()))
        {
            return Err(DatasetError::InvalidInput("orphan_content_reference"));
        }

        for split in [Split::Train, Split::Calibration, Split::Test] {
            if !included_splits.contains(&split) {
                continue;
            }
            let expected = self.split_proof.counts_by_split[&split];
            if expected != actual_counts[&split] {
                return Err(DatasetError::InvalidInput("split_proof_count_mismatch"));
            }
        }
        let mut expected_class_counts: BTreeMap<HardNegativeClass, BTreeMap<Split, u64>> =
            HardNegativeClass::ALL
                .into_iter()
                .map(|class| {
                    (
                        class,
                        included_splits.iter().map(|split| (*split, 0)).collect(),
                    )
                })
                .collect();
        for row in &self.exchange.examples {
            if let Some(class) = self
                .metadata
                .get(&row.example_id)
                .and_then(|metadata| metadata.hard_negative_class)
            {
                *expected_class_counts
                    .get_mut(&class)
                    .expect("all classes initialized")
                    .get_mut(&row.split)
                    .expect("all splits initialized") += 1;
            }
        }
        if self.split_proof.hard_negative_class_counts != expected_class_counts {
            return Err(DatasetError::InvalidInput(
                "hard_negative_class_count_mismatch",
            ));
        }
        let calibration_group_total = self
            .split_proof
            .calibration_fit_group_count
            .checked_add(self.split_proof.calibration_check_group_count)
            .ok_or(DatasetError::InvalidInput(
                "calibration_group_count_overflow",
            ))?;
        if calibration_group_total
            != self
                .split_proof
                .actual_group_counts
                .get(&Split::Calibration)
                .copied()
                .unwrap_or(0)
        {
            return Err(DatasetError::InvalidInput(
                "calibration_group_count_mismatch",
            ));
        }
        if self
            .split_proof
            .calibration_fit_example_count
            .checked_add(self.split_proof.calibration_check_example_count)
            != Some(actual_counts[&Split::Calibration])
        {
            return Err(DatasetError::InvalidInput(
                "calibration_example_count_mismatch",
            ));
        }
        if let Some(binding) = &self.package_projection {
            validate_package_projection_binding(self, binding)?;
        }
        Ok(())
    }

    /// Compute the canonical SHA-256 digests of the four artifacts recorded in
    /// `SplitProof` (`homework-datasets/canonical-json/v1`).
    pub fn compute_artifact_digests(&self) -> crate::EvaluationArtifactDigests {
        crate::canonical::artifact_digests(self)
    }

    /// Validate the bundle and verify that the digest fields recorded in its
    /// split proof match the canonical serialization of the current artifacts.
    pub fn verify_split_proof_hashes(&self) -> Result<(), DatasetError> {
        self.validate()?;
        if self.package_projection.is_some() {
            // `validate` already checked the preserved original proof binding
            // and the linked projection identity. Original proof digests stay
            // bound to the original package bytes and are never recomputed
            // over projected bundle maps.
            return Ok(());
        }
        let actual = self.compute_artifact_digests();
        if actual.exchange_sha256 != self.split_proof.exchange_sha256 {
            return Err(DatasetError::InvalidInput("exchange_sha256_mismatch"));
        }
        if actual.metadata_sha256 != self.split_proof.metadata_sha256 {
            return Err(DatasetError::InvalidInput("metadata_sha256_mismatch"));
        }
        if actual.adjudication_sha256 != self.split_proof.adjudication_sha256 {
            return Err(DatasetError::InvalidInput("adjudication_sha256_mismatch"));
        }
        if actual.content_manifest_sha256 != self.split_proof.content_manifest_sha256 {
            return Err(DatasetError::InvalidInput(
                "content_manifest_sha256_mismatch",
            ));
        }
        Ok(())
    }

    /// Compute SHA-256 over the entire canonical bundle
    /// (`homework-datasets/canonical-json/v1`), including authorization,
    /// ontology/policy/seed, exchange, metadata, adjudications, strata, split
    /// proof, and content manifest.
    pub fn compute_bundle_sha256(&self) -> String {
        if let Some(binding) = &self.package_projection {
            crate::canonical::package_projection_sha256(self, binding)
        } else {
            crate::canonical::bundle_sha256(self)
        }
    }

    /// Finish assembling a bundle by replacing the four artifact digests in its
    /// split proof with values recomputed from the current exchange, metadata,
    /// adjudications, and content manifest, then validate the complete result.
    ///
    /// The bundle is consumed so a failed sealing attempt cannot leave a
    /// half-sealed value behind. All other split-proof fields must already be
    /// correct. When content changes, the caller must assign a new
    /// `bundle_version` (and matching proof version).
    pub fn seal(mut self) -> Result<Self, DatasetError> {
        if self.package_projection.is_some() {
            return Err(DatasetError::InvalidInput(
                "cannot_seal_projected_package_bundle",
            ));
        }
        let digests = self.compute_artifact_digests();
        self.split_proof.exchange_sha256 = digests.exchange_sha256;
        self.split_proof.metadata_sha256 = digests.metadata_sha256;
        self.split_proof.adjudication_sha256 = digests.adjudication_sha256;
        self.split_proof.content_manifest_sha256 = digests.content_manifest_sha256;
        self.verify_split_proof_hashes()?;
        Ok(self)
    }
}

pub(crate) fn validate_package_projection_binding(
    bundle: &EvaluationBundle,
    binding: &crate::PackageProjectionBinding,
) -> Result<(), DatasetError> {
    if binding.projection_version != crate::PACKAGE_PROJECTION_VERSION {
        return Err(DatasetError::InvalidInput("invalid_projection_version"));
    }
    require_present(&binding.package_id, "missing_package_id")?;
    require_present(&binding.package_version, "missing_package_version")?;
    if bundle.bundle_id != binding.package_id || bundle.bundle_version != binding.package_version {
        return Err(DatasetError::InvalidInput(
            "projection_package_identity_mismatch",
        ));
    }
    if !is_lower_sha256_hex(&binding.package_sha256) {
        return Err(DatasetError::InvalidInput("invalid_package_sha256"));
    }
    if !is_lower_sha256_hex(&binding.split_proof_sha256) {
        return Err(DatasetError::InvalidInput("invalid_split_proof_sha256"));
    }
    let proof = &bundle.split_proof;
    let canonical_proof_sha256 = crate::sha256::sha256_hex(proof.to_json_string().as_bytes());
    if binding.split_proof_sha256 != canonical_proof_sha256 {
        return Err(DatasetError::InvalidInput(
            "projection_preserved_proof_mismatch",
        ));
    }
    if binding.package_kind != proof.package_kind {
        return Err(DatasetError::InvalidInput(
            "projection_package_kind_mismatch",
        ));
    }
    match (binding.projection_mode, binding.package_kind) {
        (crate::PackageProjectionMode::FullEvaluation, crate::PackageKind::Full) => {}
        (crate::PackageProjectionMode::DevelopmentOnly, crate::PackageKind::DevelopmentSubset) => {}
        _ => {
            return Err(DatasetError::InvalidInput(
                "projection_mode_package_kind_mismatch",
            ));
        }
    }
    if binding.source_package_sha256 != proof.source_package_sha256
        || binding.source_split_proof_sha256 != proof.source_split_proof_sha256
    {
        return Err(DatasetError::InvalidInput(
            "projection_source_hash_mismatch",
        ));
    }
    if binding.exchange_sha256 != proof.exchange_sha256
        || binding.metadata_sha256 != proof.metadata_sha256
        || binding.adjudication_sha256 != proof.adjudication_sha256
        || binding.content_manifest_sha256 != proof.content_manifest_sha256
    {
        return Err(DatasetError::InvalidInput(
            "projection_proof_digest_mismatch",
        ));
    }
    if proof.immutable_version != format!("split-proof/{}", binding.package_version) {
        return Err(DatasetError::InvalidInput(
            "projection_immutable_version_mismatch",
        ));
    }
    if binding.projection_mode == crate::PackageProjectionMode::DevelopmentOnly
        && bundle
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    {
        return Err(DatasetError::InvalidInput(
            "test_rows_not_allowed_in_development_projection",
        ));
    }
    let expected_projection = crate::canonical::package_projection_sha256(bundle, binding);
    if binding.projection_sha256 != expected_projection {
        return Err(DatasetError::InvalidInput("projection_identity_mismatch"));
    }
    Ok(())
}
