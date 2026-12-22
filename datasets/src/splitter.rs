//! Deterministic leakage-safe grouped splitting for the typed dataset boundary.
//!
//! This follows the REQ-030 contract: examples are nodes of a leakage graph
//! (shared submission, `source_group_id`, confirmed annotation `group_id`,
//! effective typed `LeakageUnit`s including automatic side-submission
//! `Author(author_key)` units, equal content SHA-256, and near-duplicate edges
//! recomputed from raw content), and connected components are atomic split
//! units. Eligible components are allocated to the 70/15/15 group-level target
//! with forced constraints applied first, and the calibration components are
//! split deterministically into fit and check.

use std::collections::{BTreeMap, BTreeSet};

use crate::near_duplicate::{NearDuplicateEdge, detect_near_duplicates};
use crate::sha256::sha256_hex;
use crate::validation::validate_ingested;
use crate::{
    DatasetError, DatasetSplitExchange, DatasetSplitResult, ExampleMetadata, HeldOutInput,
    HeldOutUnitKind, IngestedDataset, LabeledExample, LeakageSafeSplitter, LeakageUnit,
    LeakageUnitKind, PackageManifest, PackageSubmission, Split, SplitExample, SplitPolicy,
    SplitProof,
};

/// Calibration partition recorded outside the six-field exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CalibrationPart {
    Fit,
    Check,
}

/// Counts of components forced to a split by constraints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ForcedConstraints {
    pub synthetic_components_to_train: u64,
    pub held_out_components_to_test: u64,
}

/// Deterministic grouped splitter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeterministicGroupedSplitter;

/// Rich result of one deterministic splitting decision.
///
/// `result` is the unchanged trait-level split exchange plus companion
/// metadata. Everything else is carried outside the six-field exchange in
/// memory for validation and evaluation and can be copied into a lean
/// `SplitProof` with [`GroupedSplitPlan::apply_to_proof`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupedSplitPlan {
    pub result: DatasetSplitResult,
    pub calibration_partition: BTreeMap<String, CalibrationPart>,
    pub target_group_counts: BTreeMap<Split, u64>,
    pub actual_group_counts: BTreeMap<Split, u64>,
    pub target_example_counts: BTreeMap<Split, u64>,
    pub group_count_deviations: BTreeMap<Split, i64>,
    pub forced_constraints: ForcedConstraints,
    pub held_out_unit_kind: Option<HeldOutUnitKind>,
    pub held_out_example_ids: Option<Vec<String>>,
    pub calibration_fit_component_ids: Vec<String>,
    pub calibration_check_component_ids: Vec<String>,
    pub calibration_fit_group_count: u64,
    pub calibration_check_group_count: u64,
    pub calibration_fit_example_count: u64,
    pub calibration_check_example_count: u64,
    pub blocked_or_unsupported_strata: Vec<String>,
    /// Independent leakage-unit assignments by split. A unit is assigned once
    /// because every unit is contained in a single connected component.
    pub unit_assignments: BTreeMap<Split, Vec<LeakageUnit>>,
    /// Number of near-duplicate edges crossing splits (must be zero).
    pub near_duplicate_edges_crossing_splits: u64,
}

impl GroupedSplitPlan {
    /// Copy the retained split inputs into a `SplitProof`, leaving artifact
    /// digests and sealing metadata to the sealing layer.
    pub fn apply_to_proof(&self, proof: &mut SplitProof) {
        proof.policy_version = self.result.policy_version.clone();
        proof.seed = self.result.seed.clone();
        proof.near_duplicate_version = crate::NEAR_DUPLICATE_VERSION.to_owned();
        proof.package_kind = crate::PackageKind::Full;
        proof.source_package_sha256 = None;
        proof.source_split_proof_sha256 = None;
        proof.held_out_unit_kind = self.held_out_unit_kind;
        proof.held_out_example_ids = self.held_out_example_ids.clone();
    }
}

/// One grouping node for leakage-graph construction from package records or
/// ingested examples.
pub(crate) struct LeakageGraphExample<'a> {
    pub example_id: &'a str,
    pub left_id: &'a str,
    pub right_id: &'a str,
    pub source_group_id: &'a str,
    pub annotation_group_id: Option<&'a str>,
    /// Supplemental known units; automatic `Author(author_key)` units are
    /// derived from the referenced side submissions below.
    pub leakage_units: &'a [LeakageUnit],
    pub left_author_key: Option<&'a str>,
    pub right_author_key: Option<&'a str>,
    pub synthetic: bool,
}

/// One connected component of the leakage graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeakageGraphComponent {
    pub example_ids: Vec<String>,
    pub component_id: String,
    pub canonical_key: String,
    pub min_source_group_id: String,
    pub min_example_id: String,
    pub contains_synthetic: bool,
    pub leakage_units: Vec<LeakageUnit>,
}

impl LeakageGraphComponent {
    pub(crate) fn priority(&self, policy: &SplitPolicy) -> u64 {
        component_priority(policy, &self.canonical_key)
    }
}

/// Reusable leakage-graph recomputation result.
pub(crate) struct LeakageGraph {
    pub components: Vec<LeakageGraphComponent>,
    pub near_duplicate_edges: Vec<NearDuplicateEdge>,
}

/// Reusable full `grouped-split/1` allocation output.
pub(crate) struct GroupedAllocation {
    pub ordered_example_ids: Vec<String>,
    pub split_by_example: BTreeMap<String, Split>,
    pub calibration_partition: BTreeMap<String, CalibrationPart>,
    pub forced_constraints: ForcedConstraints,
    pub target_group_counts: BTreeMap<Split, u64>,
    pub actual_group_counts: BTreeMap<Split, u64>,
    pub target_example_counts: BTreeMap<Split, u64>,
    pub group_count_deviations: BTreeMap<Split, i64>,
    pub calibration_fit_component_ids: Vec<String>,
    pub calibration_check_component_ids: Vec<String>,
    pub calibration_fit_group_count: u64,
    pub calibration_check_group_count: u64,
    pub calibration_fit_example_count: u64,
    pub calibration_check_example_count: u64,
    pub unit_assignments: BTreeMap<Split, Vec<LeakageUnit>>,
    pub near_duplicate_edges_crossing_splits: u64,
}

struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            rank: vec![0; len],
        }
    }

    fn find(&mut self, item: usize) -> usize {
        let parent = self.parent[item];
        if parent == item {
            item
        } else {
            let root = self.find(parent);
            self.parent[item] = root;
            root
        }
    }

    fn union(&mut self, left: usize, right: usize) {
        let mut left_root = self.find(left);
        let mut right_root = self.find(right);
        if left_root == right_root {
            return;
        }
        if self.rank[left_root] < self.rank[right_root] {
            std::mem::swap(&mut left_root, &mut right_root);
        }
        self.parent[right_root] = left_root;
        if self.rank[left_root] == self.rank[right_root] {
            self.rank[left_root] += 1;
        }
    }
}

fn union_first<K: Ord>(
    units: &mut DisjointSet,
    first_by_key: &mut BTreeMap<K, usize>,
    key: K,
    index: usize,
) {
    match first_by_key.get(&key) {
        Some(&first) => units.union(index, first),
        None => {
            first_by_key.insert(key, index);
        }
    }
}

struct Fnv1a64(u64);

impl Fnv1a64 {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

fn component_priority(policy: &SplitPolicy, canonical_key: &str) -> u64 {
    let mut hash = Fnv1a64::new();
    hash.write(b"homework-datasets/split/components/v1");
    hash.write(&[0]);
    hash.write(policy.policy_version.as_bytes());
    hash.write(&[0xff]);
    hash.write(policy.seed.as_bytes());
    hash.write(&[0xfe]);
    hash.write(canonical_key.as_bytes());
    hash.finish()
}

fn canonical_component_key_from_sorted(ids: &[&str]) -> String {
    let mut key = String::new();
    for id in ids {
        key.push_str(&id.len().to_string());
        key.push(':');
        key.push_str(id);
        key.push('|');
    }
    key
}

fn sorted_unique_supplemental_units(units: &[LeakageUnit]) -> Vec<LeakageUnit> {
    let mut filtered: Vec<LeakageUnit> = units
        .iter()
        .filter(|unit| unit.kind != LeakageUnitKind::NearDuplicateCluster)
        .cloned()
        .collect();
    filtered.sort();
    filtered.dedup();
    filtered
}

fn validate_policy(policy: &SplitPolicy) -> Result<(), DatasetError> {
    if policy.policy_version.trim().is_empty() {
        return Err(DatasetError::InvalidInput("missing_policy_version"));
    }
    if policy.policy_version != crate::GROUPED_SPLIT_POLICY_VERSION {
        return Err(DatasetError::InvalidInput("unsupported_policy_version"));
    }
    if policy.seed.trim().is_empty() {
        return Err(DatasetError::InvalidInput("missing_seed"));
    }
    Ok(())
}

/// Recompute the leakage graph from example payload, optional content SHA-256
/// sets, and optional original raw UTF-8 files.
///
/// When `documents` is supplied, near-duplicate edges and clusters are
/// recomputed from the raw bytes before components are finalized. The
/// documents map must cover exactly the supplied example ids with non-empty
/// file lists.
pub(crate) fn build_leakage_graph(
    examples: &[LeakageGraphExample<'_>],
    content_sha256_by_example: &BTreeMap<String, Vec<String>>,
    documents: Option<&BTreeMap<String, Vec<Vec<u8>>>>,
) -> Result<LeakageGraph, DatasetError> {
    let example_count = examples.len();
    let mut seen_ids: BTreeSet<&str> = BTreeSet::new();
    for example in examples {
        if !seen_ids.insert(example.example_id) {
            return Err(DatasetError::InvalidInput("duplicate_example_id"));
        }
    }
    let near_duplicates = if let Some(documents) = documents {
        for example_id in &seen_ids {
            if !documents.contains_key(*example_id) {
                return Err(DatasetError::InvalidInput("missing_example_files"));
            }
        }
        for example_id in documents.keys() {
            if !seen_ids.contains(example_id.as_str()) {
                return Err(DatasetError::InvalidInput("unknown_example"));
            }
        }
        Some(detect_near_duplicates(documents)?)
    } else {
        None
    };

    let mut units = DisjointSet::new(example_count);
    let mut first_by_submission: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_source_group: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_annotation_group: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_leakage_unit: BTreeMap<(LeakageUnitKind, &str), usize> = BTreeMap::new();
    let mut first_by_content_sha256: BTreeMap<&str, usize> = BTreeMap::new();
    let mut index_by_example_id: BTreeMap<&str, usize> = BTreeMap::new();

    for (index, example) in examples.iter().enumerate() {
        index_by_example_id.insert(example.example_id, index);
        for submission in [example.left_id, example.right_id] {
            union_first(&mut units, &mut first_by_submission, submission, index);
        }
        union_first(
            &mut units,
            &mut first_by_source_group,
            example.source_group_id,
            index,
        );
        if let Some(group_id) = example.annotation_group_id
            && !group_id.trim().is_empty()
        {
            union_first(
                &mut units,
                &mut first_by_annotation_group,
                group_id,
                index,
            );
        }
        for unit in example.leakage_units {
            union_first(
                &mut units,
                &mut first_by_leakage_unit,
                (unit.kind, unit.id.as_str()),
                index,
            );
        }
        for author_key in [example.left_author_key, example.right_author_key]
            .into_iter()
            .flatten()
        {
            if !author_key.trim().is_empty() {
                union_first(
                    &mut units,
                    &mut first_by_leakage_unit,
                    (LeakageUnitKind::Author, author_key),
                    index,
                );
            }
        }
        if let Some(digests) = content_sha256_by_example.get(example.example_id) {
            for digest in digests {
                if !crate::validation::is_lower_sha256_hex(digest) {
                    return Err(DatasetError::InvalidInput("invalid_content_sha256"));
                }
                union_first(
                    &mut units,
                    &mut first_by_content_sha256,
                    digest.as_str(),
                    index,
                );
            }
        }
    }

    let (near_duplicate_edges, near_duplicate_memberships) =
        if let Some(detection) = near_duplicates {
            for edge in &detection.edges {
                let left = index_by_example_id
                    .get(edge.left_example_id.as_str())
                    .copied()
                    .ok_or(DatasetError::InvalidInput("unknown_example"))?;
                let right = index_by_example_id
                    .get(edge.right_example_id.as_str())
                    .copied()
                    .ok_or(DatasetError::InvalidInput("unknown_example"))?;
                units.union(left, right);
            }
            (detection.edges, detection.memberships)
        } else {
            (Vec::new(), BTreeMap::new())
        };

    let mut grouped: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..example_count {
        let root = units.find(index);
        grouped.entry(root).or_default().push(index);
    }

    let mut components: Vec<LeakageGraphComponent> = grouped
        .into_values()
        .map(|indices| {
            let mut example_ids: Vec<&str> = indices
                .iter()
                .map(|index| examples[*index].example_id)
                .collect();
            example_ids.sort_unstable();
            let canonical_key = canonical_component_key_from_sorted(&example_ids);
            let members: BTreeSet<&str> = example_ids.iter().copied().collect();
            let component_id = crate::validation::component_id_for_members(&members);
            let contains_synthetic = indices
                .iter()
                .any(|index| examples[*index].synthetic);
            let min_source_group_id = indices
                .iter()
                .map(|index| examples[*index].source_group_id)
                .min()
                .unwrap_or_default()
                .to_owned();
            let min_example_id = example_ids.first().copied().unwrap_or_default().to_owned();
            let mut units_in_component: BTreeSet<LeakageUnit> = BTreeSet::new();
            for &index in &indices {
                let example = &examples[index];
                for unit in example.leakage_units {
                    units_in_component.insert(unit.clone());
                }
                for author_key in [example.left_author_key, example.right_author_key]
                    .into_iter()
                    .flatten()
                {
                    if !author_key.trim().is_empty() {
                        units_in_component.insert(LeakageUnit {
                            kind: LeakageUnitKind::Author,
                            id: author_key.to_owned(),
                        });
                    }
                }
                if let Some(unit_id) = near_duplicate_memberships.get(example.example_id) {
                    units_in_component.insert(LeakageUnit {
                        kind: LeakageUnitKind::NearDuplicateCluster,
                        id: unit_id.clone(),
                    });
                }
            }
            LeakageGraphComponent {
                example_ids: example_ids.into_iter().map(|id| id.to_owned()).collect(),
                component_id,
                canonical_key,
                min_source_group_id,
                min_example_id,
                contains_synthetic,
                leakage_units: units_in_component.into_iter().collect(),
            }
        })
        .collect();
    components.sort_by(|left, right| left.canonical_key.cmp(&right.canonical_key));
    Ok(LeakageGraph {
        components,
        near_duplicate_edges,
    })
}

/// Validate held-out input fields and resolve the known trigger id set.
///
/// `(None, None)` is the no-constraint input. Otherwise a kind and a nonempty,
/// strictly ascending, unique list of known original example ids must pair.
pub(crate) fn validate_held_out_input(
    unit_kind: Option<HeldOutUnitKind>,
    held_out_example_ids: Option<&[String]>,
    known_example_ids: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, DatasetError> {
    match (unit_kind, held_out_example_ids) {
        (None, None) => Ok(BTreeSet::new()),
        (None, Some(_)) => Err(DatasetError::InvalidInput(
            "held_out_example_ids_without_kind",
        )),
        (Some(_), None) => Err(DatasetError::InvalidInput(
            "held_out_kind_without_example_ids",
        )),
        (Some(_), Some(ids)) => {
            if ids.is_empty() {
                return Err(DatasetError::InvalidInput("empty_held_out_example_ids"));
            }
            for id in ids {
                if id.is_empty() {
                    return Err(DatasetError::InvalidInput("empty_held_out_example_id"));
                }
            }
            if ids.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(DatasetError::InvalidInput(
                    "held_out_example_ids_not_sorted",
                ));
            }
            for id in ids {
                if !known_example_ids.contains(id.as_str()) {
                    return Err(DatasetError::InvalidInput("unknown_held_out_example_id"));
                }
            }
            Ok(ids.iter().cloned().collect())
        }
    }
}

fn verify_allocation(
    graph: &LeakageGraph,
    component_split: &[Split],
    split_by_example: &BTreeMap<String, Split>,
    held_out_example_ids: &BTreeSet<String>,
) -> Result<(), DatasetError> {
    let mut unit_splits: BTreeMap<&LeakageUnit, Split> = BTreeMap::new();
    for (component_index, component) in graph.components.iter().enumerate() {
        let split = component_split[component_index];
        if component
            .example_ids
            .iter()
            .any(|id| split_by_example.get(id) != Some(&split))
        {
            return Err(DatasetError::SplitLeakage);
        }
        if component.contains_synthetic && split != Split::Train {
            return Err(DatasetError::SplitLeakage);
        }
        for unit in &component.leakage_units {
            match unit_splits.get(unit) {
                Some(existing) if *existing != split => return Err(DatasetError::SplitLeakage),
                Some(_) => {}
                None => {
                    unit_splits.insert(unit, split);
                }
            }
        }
    }
    for id in held_out_example_ids {
        if split_by_example.get(id) != Some(&Split::Test) {
            return Err(DatasetError::SplitLeakage);
        }
    }
    Ok(())
}

/// Replay the deterministic `grouped-split/1` allocation over recomputed
/// leakage components with forced synthetic/held-out constraints applied first.
pub(crate) fn allocate_grouped_split(
    graph: &LeakageGraph,
    policy: &SplitPolicy,
    held_out_example_ids: &BTreeSet<String>,
) -> Result<GroupedAllocation, DatasetError> {
    validate_policy(policy)?;
    let known_example_ids: BTreeSet<&str> = graph
        .components
        .iter()
        .flat_map(|component| {
            component
                .example_ids
                .iter()
                .map(|id| id.as_str())
        })
        .collect();
    for id in held_out_example_ids {
        if !known_example_ids.contains(id.as_str()) {
            return Err(DatasetError::InvalidInput("unknown_held_out_example_id"));
        }
    }
    let total_components = graph.components.len() as u64;
    if total_components < 3 {
        return Err(DatasetError::SplitLeakage);
    }
    let total_examples: u64 = graph
        .components
        .iter()
        .map(|component| component.example_ids.len() as u64)
        .sum();

    let mut eligible: Vec<(usize, &LeakageGraphComponent, u64)> = Vec::new();
    let mut forced_pairs: Vec<(usize, Split)> = Vec::new();
    let mut forced_train = 0u64;
    let mut forced_test = 0u64;
    for (component_index, component) in graph.components.iter().enumerate() {
        let is_held_out = component
            .example_ids
            .iter()
            .any(|id| held_out_example_ids.contains(id));
        if component.contains_synthetic && is_held_out {
            // A component cannot satisfy both train-only and held-out-test.
            return Err(DatasetError::SplitLeakage);
        }
        if component.contains_synthetic {
            forced_train += 1;
            forced_pairs.push((component_index, Split::Train));
        } else if is_held_out {
            forced_test += 1;
            forced_pairs.push((component_index, Split::Test));
        } else {
            let priority = component.priority(policy);
            eligible.push((component_index, component, priority));
        }
    }
    eligible.sort_by(|left, right| {
        left.2
            .cmp(&right.2)
            .then_with(|| left.1.min_source_group_id.cmp(&right.1.min_source_group_id))
            .then_with(|| left.1.min_example_id.cmp(&right.1.min_example_id))
    });

    let target_groups = apportion(total_components, [70, 15, 15]);
    let target_examples = apportion(total_examples, [70, 15, 15]);
    let eligible_count = eligible.len() as u64;
    let mut best: Option<([u64; 3], u64)> = None;
    // Iterate train and calibration extras descending so equal-deviation
    // ties prefer more train, then more calibration, then more test.
    for extra_train in (0..=eligible_count).rev() {
        for extra_calibration in (0..=eligible_count - extra_train).rev() {
            let extra_test = eligible_count - extra_train - extra_calibration;
            let actual = [
                forced_train + extra_train,
                extra_calibration,
                forced_test + extra_test,
            ];
            if actual.contains(&0) {
                continue;
            }
            let deviation: u64 = (0..3)
                .map(|index| (actual[index] as i64 - target_groups[index] as i64).unsigned_abs())
                .sum();
            if best.is_none_or(|(_, best_deviation)| deviation < best_deviation) {
                best = Some((actual, deviation));
            }
        }
    }
    let (actual_groups, _) = best.ok_or(DatasetError::SplitLeakage)?;

    let extra_train = actual_groups[0] - forced_train;
    let extra_calibration = actual_groups[1];
    let mut component_split = vec![Split::Train; graph.components.len()];
    for (component_index, split) in forced_pairs {
        component_split[component_index] = split;
    }
    for (position, (component_index, _, _)) in eligible.iter().enumerate() {
        let position = position as u64;
        let split = if position < extra_train {
            Split::Train
        } else if position < extra_train + extra_calibration {
            Split::Calibration
        } else {
            Split::Test
        };
        component_split[*component_index] = split;
    }

    let mut split_by_example: BTreeMap<String, Split> = BTreeMap::new();
    let mut ordered_example_ids = Vec::with_capacity(known_example_ids.len());
    for (component_index, component) in graph.components.iter().enumerate() {
        let split = component_split[component_index];
        for id in &component.example_ids {
            ordered_example_ids.push(id.clone());
            split_by_example.insert(id.clone(), split);
        }
    }
    ordered_example_ids.sort_unstable();
    verify_allocation(
        graph,
        &component_split,
        &split_by_example,
        held_out_example_ids,
    )?;

    let mut actual_group_counts = [0u64; 3];
    for split in &component_split {
        actual_group_counts[split_index(*split)] += 1;
    }
    let mut unit_assignments: BTreeMap<Split, Vec<LeakageUnit>> = BTreeMap::from([
        (Split::Train, Vec::new()),
        (Split::Calibration, Vec::new()),
        (Split::Test, Vec::new()),
    ]);
    for (component_index, component) in graph.components.iter().enumerate() {
        let split = component_split[component_index];
        unit_assignments
            .entry(split)
            .or_default()
            .extend(component.leakage_units.iter().cloned());
    }
    for units in unit_assignments.values_mut() {
        units.sort();
        units.dedup();
    }

    // Use the eligible canonical order for the calibration partition.
    let mut calibration_components: Vec<&LeakageGraphComponent> = Vec::new();
    for item in &eligible {
        let (component_index, component, _) = *item;
        if component_split[component_index] == Split::Calibration {
            calibration_components.push(component);
        }
    }
    let calibration_group_count = calibration_components.len() as u64;
    let fit_group_count = calibration_group_count.div_ceil(2);
    let check_group_count = calibration_group_count - fit_group_count;
    let mut calibration_partition: BTreeMap<String, CalibrationPart> = BTreeMap::new();
    let mut calibration_fit_component_ids = Vec::new();
    let mut calibration_check_component_ids = Vec::new();
    let mut calibration_fit_example_count = 0u64;
    let mut calibration_check_example_count = 0u64;
    for (position, component) in calibration_components.iter().enumerate() {
        let part = if (position as u64) < fit_group_count {
            CalibrationPart::Fit
        } else {
            CalibrationPart::Check
        };
        if part == CalibrationPart::Fit {
            calibration_fit_component_ids.push(component.component_id.clone());
            calibration_fit_example_count += component.example_ids.len() as u64;
        } else {
            calibration_check_component_ids.push(component.component_id.clone());
            calibration_check_example_count += component.example_ids.len() as u64;
        }
        for id in &component.example_ids {
            calibration_partition.insert(id.clone(), part);
        }
    }

    let group_count_deviations = BTreeMap::from([
        (
            Split::Train,
            actual_group_counts[0] as i64 - target_groups[0] as i64,
        ),
        (
            Split::Calibration,
            actual_group_counts[1] as i64 - target_groups[1] as i64,
        ),
        (
            Split::Test,
            actual_group_counts[2] as i64 - target_groups[2] as i64,
        ),
    ]);

    let mut near_duplicate_edges_crossing_splits = 0u64;
    for edge in &graph.near_duplicate_edges {
        if split_by_example.get(&edge.left_example_id)
            != split_by_example.get(&edge.right_example_id)
        {
            near_duplicate_edges_crossing_splits += 1;
        }
    }
    if near_duplicate_edges_crossing_splits != 0 {
        return Err(DatasetError::SplitLeakage);
    }

    Ok(GroupedAllocation {
        ordered_example_ids,
        split_by_example,
        calibration_partition,
        forced_constraints: ForcedConstraints {
            synthetic_components_to_train: forced_train,
            held_out_components_to_test: forced_test,
        },
        target_group_counts: counts_map(target_groups),
        actual_group_counts: counts_map(actual_group_counts),
        target_example_counts: counts_map(target_examples),
        group_count_deviations,
        calibration_fit_component_ids,
        calibration_check_component_ids,
        calibration_fit_group_count: fit_group_count,
        calibration_check_group_count: check_group_count,
        calibration_fit_example_count,
        calibration_check_example_count,
        unit_assignments,
        near_duplicate_edges_crossing_splits,
    })
}

/// Visible-only development-subset validation.
///
/// Rejects a component crossing visible splits, a test row/component, a
/// non-train synthetic component, or non-synthetic eligible components that do
/// not appear as a train prefix followed by calibration prefix in canonical
/// eligible order. Returns the expected calibration fit/check part for every
/// visible calibration example without replaying allocation or held-out
/// forcing.
pub(crate) fn visible_subset_calibration_partition(
    graph: &LeakageGraph,
    policy: &SplitPolicy,
    split_by_example: &BTreeMap<String, Split>,
) -> Result<BTreeMap<String, CalibrationPart>, DatasetError> {
    let mut visible_examples = 0usize;
    let mut eligible_visible: Vec<(&LeakageGraphComponent, Split, u64)> = Vec::new();
    for component in &graph.components {
        let mut component_split: Option<Split> = None;
        for id in &component.example_ids {
            visible_examples += 1;
            let Some(&split) = split_by_example.get(id) else {
                return Err(DatasetError::InvalidInput("split_assignment_mismatch"));
            };
            if split == Split::Test {
                return Err(DatasetError::InvalidInput(
                    "test_rows_in_development_subset",
                ));
            }
            if let Some(existing) = component_split {
                if existing != split {
                    return Err(DatasetError::SplitLeakage);
                }
            } else {
                component_split = Some(split);
            }
        }
        let split =
            component_split.ok_or(DatasetError::InvalidInput("split_assignment_mismatch"))?;
        if component.contains_synthetic {
            if split != Split::Train {
                return Err(DatasetError::SplitLeakage);
            }
        } else {
            eligible_visible.push((component, split, component.priority(policy)));
        }
    }
    if visible_examples != split_by_example.len() {
        return Err(DatasetError::InvalidInput("split_assignment_mismatch"));
    }
    eligible_visible.sort_by(|left, right| {
        left.2
            .cmp(&right.2)
            .then_with(|| left.0.min_source_group_id.cmp(&right.0.min_source_group_id))
            .then_with(|| left.0.min_example_id.cmp(&right.0.min_example_id))
    });
    let mut seen_calibration = false;
    let mut calibration_components: Vec<&LeakageGraphComponent> = Vec::new();
    for item in &eligible_visible {
        let (component, split, _) = *item;
        match split {
            Split::Train => {
                if seen_calibration {
                    return Err(DatasetError::SplitLeakage);
                }
            }
            Split::Calibration => {
                seen_calibration = true;
                calibration_components.push(component);
            }
            Split::Test => {
                return Err(DatasetError::InvalidInput(
                    "test_rows_in_development_subset",
                ));
            }
        }
    }
    let fit_count = (calibration_components.len() as u64).div_ceil(2);
    let mut calibration_partition = BTreeMap::new();
    for (position, component) in calibration_components.iter().enumerate() {
        let part = if (position as u64) < fit_count {
            CalibrationPart::Fit
        } else {
            CalibrationPart::Check
        };
        for id in &component.example_ids {
            calibration_partition.insert(id.clone(), part);
        }
    }
    Ok(calibration_partition)
}

fn split_index(split: Split) -> usize {
    match split {
        Split::Train => 0,
        Split::Calibration => 1,
        Split::Test => 2,
    }
}

fn counts_map(counts: [u64; 3]) -> BTreeMap<Split, u64> {
    BTreeMap::from([
        (Split::Train, counts[0]),
        (Split::Calibration, counts[1]),
        (Split::Test, counts[2]),
    ])
}

/// Deterministic largest-remainder apportionment with tie order train,
/// calibration, test (indices 0, 1, 2).
fn apportion(total: u64, weights: [u64; 3]) -> [u64; 3] {
    let mut result = [0u64; 3];
    let mut remainders = [0u64; 3];
    let mut assigned = 0u64;
    for index in 0..3 {
        let numerator = total * weights[index];
        result[index] = numerator / 100;
        remainders[index] = numerator % 100;
        assigned += result[index];
    }
    let mut leftover = total - assigned;
    while leftover > 0 {
        let mut best = 0usize;
        for index in 1..3 {
            if remainders[index] > remainders[best] {
                best = index;
            }
        }
        result[best] += 1;
        remainders[best] = 0;
        leftover -= 1;
    }
    result
}

fn graph_example_from_labeled<'a>(
    example: &'a LabeledExample,
    left_author_key: Option<&'a str>,
    right_author_key: Option<&'a str>,
) -> LeakageGraphExample<'a> {
    LeakageGraphExample {
        example_id: example.example_id.as_str(),
        left_id: example.left_id.as_str(),
        right_id: example.right_id.as_str(),
        source_group_id: example.source_group_id.as_str(),
        annotation_group_id: example.adjudication.group_id.as_deref(),
        leakage_units: &example.leakage_units,
        left_author_key,
        right_author_key,
        synthetic: example.synthetic,
    }
}

fn validate_dataset_manifest_scope(
    dataset: &IngestedDataset,
    manifest: &PackageManifest,
) -> Result<(), DatasetError> {
    let dataset_cohorts: BTreeSet<&str> = dataset
        .scope
        .cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    if dataset.scope.assignment_id != manifest.scope.assignment_id
        || manifest
            .scope
            .cohort_ids
            .iter()
            .any(|cohort| !dataset_cohorts.contains(cohort.as_str()))
    {
        return Err(DatasetError::Unauthorized);
    }
    let mut submissions_by_id: BTreeMap<&str, &PackageSubmission> = BTreeMap::new();
    for submission in &manifest.submissions {
        submissions_by_id.insert(submission.submission_id.as_str(), submission);
    }
    for example in &dataset.examples {
        let left = submissions_by_id
            .get(example.left_id.as_str())
            .ok_or(DatasetError::InvalidInput("unknown_exchange_submission"))?;
        let right = submissions_by_id
            .get(example.right_id.as_str())
            .ok_or(DatasetError::InvalidInput("unknown_exchange_submission"))?;
        if left.cohort_id != example.left_cohort_id
            || right.cohort_id != example.right_cohort_id
        {
            return Err(DatasetError::Unauthorized);
        }
    }
    Ok(())
}

fn plan_from_allocation(
    examples: &[LabeledExample],
    policy: &SplitPolicy,
    graph: &LeakageGraph,
    allocation: GroupedAllocation,
    held_out_example_ids: &BTreeSet<String>,
) -> GroupedSplitPlan {
    let mut exchange_rows: Vec<SplitExample> = examples
        .iter()
        .map(|example| SplitExample {
            example_id: example.example_id.clone(),
            left_id: example.left_id.clone(),
            right_id: example.right_id.clone(),
            label: example.label,
            split: allocation.split_by_example[&example.example_id],
            source_group_id: example.source_group_id.clone(),
        })
        .collect();
    exchange_rows.sort_by(|left, right| left.example_id.cmp(&right.example_id));
    let exchange = DatasetSplitExchange {
        examples: exchange_rows,
    };
    let mut component_id_by_example: BTreeMap<&str, &str> = BTreeMap::new();
    for component in &graph.components {
        for id in &component.example_ids {
            component_id_by_example.insert(id.as_str(), component.component_id.as_str());
        }
    }
    let mut metadata = BTreeMap::new();
    for example in examples {
        metadata.insert(
            example.example_id.clone(),
            ExampleMetadata {
                hard_negative_class: example.hard_negative,
                synthetic: example.synthetic,
                adjudication_id: example.adjudication.adjudication_id.clone(),
                component_id: component_id_by_example
                    .get(example.example_id.as_str())
                    .expect("every example belongs to a component")
                    .to_string(),
                leakage_units: sorted_unique_supplemental_units(&example.leakage_units),
            },
        );
    }

    GroupedSplitPlan {
        result: DatasetSplitResult {
            exchange,
            policy_version: policy.policy_version.clone(),
            seed: policy.seed.clone(),
            metadata,
        },
        calibration_partition: allocation.calibration_partition,
        target_group_counts: allocation.target_group_counts,
        actual_group_counts: allocation.actual_group_counts,
        target_example_counts: allocation.target_example_counts,
        group_count_deviations: allocation.group_count_deviations,
        forced_constraints: allocation.forced_constraints,
        held_out_unit_kind: None,
        held_out_example_ids: if held_out_example_ids.is_empty() {
            None
        } else {
            Some(held_out_example_ids.iter().cloned().collect())
        },
        calibration_fit_component_ids: allocation.calibration_fit_component_ids,
        calibration_check_component_ids: allocation.calibration_check_component_ids,
        calibration_fit_group_count: allocation.calibration_fit_group_count,
        calibration_check_group_count: allocation.calibration_check_group_count,
        calibration_fit_example_count: allocation.calibration_fit_example_count,
        calibration_check_example_count: allocation.calibration_check_example_count,
        blocked_or_unsupported_strata: Vec::new(),
        unit_assignments: allocation.unit_assignments,
        near_duplicate_edges_crossing_splits: allocation.near_duplicate_edges_crossing_splits,
    }
}

impl DeterministicGroupedSplitter {
    /// Full deterministic split plan with optional explicit content digests
    /// (for exact-duplicate content edges) and held-out-test example ids.
    ///
    /// `content_sha256_by_example` is keyed by `example_id`; equal SHA-256
    /// values join examples into one connected component without merging their
    /// distinct submission/example ids. Every id in `held_out_example_ids`
    /// forces its whole component to `test`.
    pub fn assign_splits_with_plan(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        content_sha256_by_example: &BTreeMap<String, String>,
        held_out_example_ids: &BTreeSet<String>,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        let content_hashes: BTreeMap<String, Vec<String>> = content_sha256_by_example
            .iter()
            .map(|(example_id, digest)| (example_id.clone(), vec![digest.clone()]))
            .collect();
        self.assign_splits_with_content_hashes(
            dataset,
            policy,
            &content_hashes,
            held_out_example_ids,
        )
    }

    /// Deterministic grouped assignment with the full per-example file hash
    /// set. An example with several files contributes every file digest, so
    /// sharing any one digest joins the two examples.
    pub fn assign_splits_with_content_hashes(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        content_sha256_by_example: &BTreeMap<String, Vec<String>>,
        held_out_example_ids: &BTreeSet<String>,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        validate_ingested(dataset)?;
        validate_policy(policy)?;
        let graph_examples: Vec<LeakageGraphExample<'_>> = dataset
            .examples
            .iter()
            .map(|example| graph_example_from_labeled(example, None, None))
            .collect();
        let graph = build_leakage_graph(&graph_examples, content_sha256_by_example, None)?;
        let allocation = allocate_grouped_split(&graph, policy, held_out_example_ids)?;
        Ok(plan_from_allocation(
            &dataset.examples,
            policy,
            &graph,
            allocation,
            held_out_example_ids,
        ))
    }

    /// Split with held-out components forced to `test` and record whether the
    /// held-out unit is time- or offering-based. A kind without any forced
    /// held-out component is rejected.
    pub fn assign_splits_with_plan_and_held_out_kind(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        content_sha256_by_example: &BTreeMap<String, String>,
        held_out_example_ids: &BTreeSet<String>,
        held_out_unit_kind: Option<HeldOutUnitKind>,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        let mut plan = self.assign_splits_with_plan(
            dataset,
            policy,
            content_sha256_by_example,
            held_out_example_ids,
        )?;
        if held_out_unit_kind.is_some() && plan.forced_constraints.held_out_components_to_test == 0
        {
            return Err(DatasetError::InvalidInput(
                "held_out_kind_without_held_out_components",
            ));
        }
        plan.held_out_unit_kind = held_out_unit_kind;
        Ok(plan)
    }

    /// Explicit held-out input wrapper using the unit kind and example ids.
    pub fn assign_splits_with_plan_and_held_out_input(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        content_sha256_by_example: &BTreeMap<String, String>,
        held_out: &HeldOutInput,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        self.assign_splits_with_plan_and_held_out_kind(
            dataset,
            policy,
            content_sha256_by_example,
            &held_out.example_ids,
            Some(held_out.unit_kind),
        )
    }

    /// Full REQ-030 assignment from original UTF-8 file bytes: compute each
    /// example's file SHA-256 set, run the content-only near-duplicate detector
    /// before assignment, attach cluster units, and then perform the grouped
    /// split. Both exact-duplicate content and near-duplicate clusters are
    /// therefore enforced by construction.
    pub fn assign_splits_with_plan_and_content(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        documents: &BTreeMap<String, Vec<Vec<u8>>>,
        held_out: Option<&HeldOutInput>,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        validate_ingested(dataset)?;
        validate_policy(policy)?;
        self.assign_splits_with_content_resolved(dataset, policy, documents, held_out, None)
    }

    /// Full REQ-030 assignment from original UTF-8 file bytes plus the package
    /// manifest's automatic `Author(author_key)` grouping relations.
    ///
    /// The manifest is validated and its scope must cover the dataset examples:
    /// assignment ids match, manifest cohorts are authorized by the dataset
    /// scope, and each referenced side submission exists with matching cohort.
    /// Derived author units affect grouping and in-memory plan outputs only;
    /// `result.metadata.leakage_units` stays supplemental-only.
    pub fn assign_splits_with_manifest_and_content(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        documents: &BTreeMap<String, Vec<Vec<u8>>>,
        held_out: Option<&HeldOutInput>,
        manifest: &PackageManifest,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        validate_ingested(dataset)?;
        validate_policy(policy)?;
        manifest.validate()?;
        validate_dataset_manifest_scope(dataset, manifest)?;
        let author_keys = crate::package::manifest_author_key_lookup(manifest);
        self.assign_splits_with_content_resolved(
            dataset,
            policy,
            documents,
            held_out,
            Some(&author_keys),
        )
    }

    fn assign_splits_with_content_resolved(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
        documents: &BTreeMap<String, Vec<Vec<u8>>>,
        held_out: Option<&HeldOutInput>,
        author_keys: Option<&BTreeMap<&str, &str>>,
    ) -> Result<GroupedSplitPlan, DatasetError> {
        let expected_example_ids: BTreeSet<&str> = dataset
            .examples
            .iter()
            .map(|example| example.example_id.as_str())
            .collect();
        for example_id in &expected_example_ids {
            if !documents.contains_key(*example_id) {
                return Err(DatasetError::InvalidInput("missing_example_files"));
            }
        }
        for example_id in documents.keys() {
            if !expected_example_ids.contains(example_id.as_str()) {
                return Err(DatasetError::InvalidInput("unknown_example"));
            }
        }
        let mut content_hashes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (example_id, files) in documents {
            content_hashes.insert(
                example_id.clone(),
                files.iter().map(|bytes| sha256_hex(bytes)).collect(),
            );
        }
        let mut graph_examples: Vec<LeakageGraphExample<'_>> =
            Vec::with_capacity(dataset.examples.len());
        for example in &dataset.examples {
            let left_author_key = author_keys
                .and_then(|keys| keys.get(example.left_id.as_str()).copied());
            let right_author_key = author_keys
                .and_then(|keys| keys.get(example.right_id.as_str()).copied());
            graph_examples.push(graph_example_from_labeled(
                example,
                left_author_key,
                right_author_key,
            ));
        }
        let graph = build_leakage_graph(&graph_examples, &content_hashes, Some(documents))?;
        let empty_held_out: BTreeSet<String> = BTreeSet::new();
        let held_out_example_ids = held_out
            .map(|input| &input.example_ids)
            .unwrap_or(&empty_held_out);
        let allocation = allocate_grouped_split(&graph, policy, held_out_example_ids)?;
        let mut plan = plan_from_allocation(
            &dataset.examples,
            policy,
            &graph,
            allocation,
            held_out_example_ids,
        );
        if let Some(input) = held_out {
            if plan.forced_constraints.held_out_components_to_test == 0 {
                return Err(DatasetError::InvalidInput(
                    "held_out_kind_without_held_out_components",
                ));
            }
            plan.held_out_unit_kind = Some(input.unit_kind);
        }
        Ok(plan)
    }
}

impl LeakageSafeSplitter for DeterministicGroupedSplitter {
    fn assign_splits(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
    ) -> Result<DatasetSplitResult, DatasetError> {
        self.assign_splits_with_plan(dataset, policy, &BTreeMap::new(), &BTreeSet::new())
            .map(|plan| plan.result)
    }
}
