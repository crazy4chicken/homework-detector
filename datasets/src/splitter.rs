//! Deterministic leakage-safe grouped splitting for the typed dataset boundary.
//!
//! This follows the updated REQ-030 contract: examples are nodes of a leakage
//! graph (shared submission, `source_group_id`, any `LeakageUnit`, and — when
//! content digests are supplied — equal content SHA-256), and connected
//! components are atomic split units. Eligible components are allocated to the
//! 70/15/15 group-level target with forced constraints applied first, and the
//! calibration components are split deterministically into fit and check.

use std::collections::{BTreeMap, BTreeSet};

use crate::sha256::sha256_hex;
use crate::validation::validate_ingested;
use crate::{
    DatasetError, DatasetSplitExchange, DatasetSplitResult, ExampleMetadata, HardNegativeClass,
    HeldOutInput, HeldOutUnitKind, IngestedDataset, LabeledExample, LeakageSafeSplitter,
    LeakageUnitKind, Split, SplitExample, SplitPolicy, SplitProof,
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
/// metadata. Everything else is carried outside the six-field exchange and can
/// be copied into a `SplitProof` with [`GroupedSplitPlan::apply_to_proof`].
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
    pub calibration_fit_component_ids: Vec<String>,
    pub calibration_check_component_ids: Vec<String>,
    pub calibration_fit_group_count: u64,
    pub calibration_check_group_count: u64,
    pub calibration_fit_example_count: u64,
    pub calibration_check_example_count: u64,
    pub blocked_or_unsupported_strata: Vec<String>,
    /// Independent leakage-unit assignments by split. A unit is assigned once
    /// because every unit is contained in a single connected component.
    pub unit_assignments: BTreeMap<Split, Vec<crate::LeakageUnit>>,
    /// Number of near-duplicate edges crossing splits (must be zero).
    pub near_duplicate_edges_crossing_splits: u64,
}

impl GroupedSplitPlan {
    /// Copy the split-plan counters and calibration partition summary into a
    /// `SplitProof`, leaving artifact digests and sealing metadata to
    /// the sealing layer.
    pub fn apply_to_proof(&self, proof: &mut SplitProof) {
        proof.near_duplicate_version = crate::NEAR_DUPLICATE_VERSION.to_owned();
        proof.package_kind = crate::PackageKind::Full;
        proof.source_package_sha256 = None;
        proof.source_split_proof_sha256 = None;
        proof.target_group_counts = self.target_group_counts.clone();
        proof.actual_group_counts = self.actual_group_counts.clone();
        proof.counts_by_split =
            BTreeMap::from([(Split::Train, 0), (Split::Calibration, 0), (Split::Test, 0)]);
        for row in &self.result.exchange.examples {
            *proof.counts_by_split.entry(row.split).or_insert(0) += 1;
        }
        proof.unit_assignments = self.unit_assignments.clone();
        proof.near_duplicate_edges_crossing_splits = self.near_duplicate_edges_crossing_splits;
        let (zero_crossing_verified, synthetic_train_only_verified) =
            self.verify_proof_invariants();
        proof.zero_crossing_verified = zero_crossing_verified;
        proof.synthetic_train_only_verified = synthetic_train_only_verified;
        proof.target_example_counts = self.target_example_counts.clone();
        proof.group_count_deviations = self.group_count_deviations.clone();
        proof.forced_constraints = self.forced_constraints;
        let mut counts: BTreeMap<HardNegativeClass, BTreeMap<Split, u64>> = HardNegativeClass::ALL
            .into_iter()
            .map(|class| {
                (
                    class,
                    BTreeMap::from([(Split::Train, 0), (Split::Calibration, 0), (Split::Test, 0)]),
                )
            })
            .collect();
        for row in &self.result.exchange.examples {
            if let Some(class) = self
                .result
                .metadata
                .get(&row.example_id)
                .and_then(|metadata| metadata.hard_negative_class)
            {
                *counts
                    .get_mut(&class)
                    .expect("all classes initialized")
                    .get_mut(&row.split)
                    .expect("all splits initialized") += 1;
            }
        }
        proof.hard_negative_class_counts = counts;
        proof.held_out_unit_kind = self.held_out_unit_kind;
        proof.calibration_fit_component_ids = self.calibration_fit_component_ids.clone();
        proof.calibration_check_component_ids = self.calibration_check_component_ids.clone();
        proof.calibration_fit_group_count = self.calibration_fit_group_count;
        proof.calibration_check_group_count = self.calibration_check_group_count;
        proof.calibration_fit_example_count = self.calibration_fit_example_count;
        proof.calibration_check_example_count = self.calibration_check_example_count;
        proof.blocked_or_unsupported_strata = self.blocked_or_unsupported_strata.clone();
    }

    /// Re-derive the two recorded verification outcomes from the plan's own
    /// exchange, companion metadata, unit assignments, and crossing-edge
    /// count. `apply_to_proof` may only record `true` when the corresponding
    /// invariant holds here; a tampered or inconsistent plan leaves the flag
    /// false so `SplitProof::validate` fails closed.
    fn verify_proof_invariants(&self) -> (bool, bool) {
        fn register<'a>(map: &mut BTreeMap<&'a str, Split>, key: &'a str, split: Split) -> bool {
            match map.get(key) {
                Some(existing) if *existing != split => false,
                Some(_) => true,
                None => {
                    map.insert(key, split);
                    true
                }
            }
        }
        let mut submission_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut source_group_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut component_splits: BTreeMap<&str, Split> = BTreeMap::new();
        let mut component_members: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut zero_crossing_ok = self.near_duplicate_edges_crossing_splits == 0;
        let mut synthetic_train_only_ok = true;
        let rows = &self.result.exchange.examples;
        let mut seen_examples: BTreeSet<&str> = BTreeSet::new();
        if self.result.metadata.len() != rows.len() {
            zero_crossing_ok = false;
        }
        for row in rows {
            if !seen_examples.insert(row.example_id.as_str()) {
                zero_crossing_ok = false;
                synthetic_train_only_ok = false;
                continue;
            }
            let Some(metadata) = self.result.metadata.get(&row.example_id) else {
                zero_crossing_ok = false;
                synthetic_train_only_ok = false;
                continue;
            };
            if metadata.synthetic && row.split != Split::Train {
                synthetic_train_only_ok = false;
            }
            let left_ok = register(&mut submission_splits, &row.left_id, row.split);
            let right_ok = register(&mut submission_splits, &row.right_id, row.split);
            let group_ok = register(&mut source_group_splits, &row.source_group_id, row.split);
            let component_ok = register(&mut component_splits, &metadata.component_id, row.split);
            if !(left_ok && right_ok && group_ok && component_ok) {
                zero_crossing_ok = false;
            }
            component_members
                .entry(metadata.component_id.as_str())
                .or_default()
                .insert(row.example_id.as_str());
        }
        for (component_id, members) in &component_members {
            if crate::validation::component_id_for_members(members) != *component_id {
                zero_crossing_ok = false;
            }
        }
        if [Split::Train, Split::Calibration, Split::Test]
            .iter()
            .any(|split| !self.unit_assignments.contains_key(split))
        {
            zero_crossing_ok = false;
        }
        let mut unit_splits: BTreeMap<&crate::LeakageUnit, Split> = BTreeMap::new();
        for (split, units) in &self.unit_assignments {
            if units.windows(2).any(|pair| pair[0] >= pair[1]) {
                zero_crossing_ok = false;
            }
            for unit in units {
                match unit_splits.get(unit) {
                    Some(existing) if existing != split => zero_crossing_ok = false,
                    Some(_) => {}
                    None => {
                        unit_splits.insert(unit, *split);
                    }
                }
            }
        }
        (zero_crossing_ok, synthetic_train_only_ok)
    }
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

struct Component {
    indices: Vec<usize>,
    canonical_key: String,
    component_id: String,
    min_source_group_id: String,
    min_example_id: String,
    contains_synthetic: bool,
    leakage_units: Vec<crate::LeakageUnit>,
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

fn component_priority(policy: &SplitPolicy, component: &Component) -> u64 {
    let mut hash = Fnv1a64::new();
    hash.write(b"homework-datasets/split/components/v1");
    hash.write(&[0]);
    hash.write(policy.policy_version.as_bytes());
    hash.write(&[0xff]);
    hash.write(policy.seed.as_bytes());
    hash.write(&[0xfe]);
    hash.write(component.canonical_key.as_bytes());
    hash.finish()
}

fn canonical_component_key(examples: &[LabeledExample], indices: &[usize]) -> String {
    let mut ids: Vec<&str> = indices
        .iter()
        .map(|index| examples[*index].example_id.as_str())
        .collect();
    ids.sort_unstable();
    let mut key = String::new();
    for id in ids {
        key.push_str(&id.len().to_string());
        key.push(':');
        key.push_str(id);
        key.push('|');
    }
    key
}

fn component_id(examples: &[LabeledExample], indices: &[usize]) -> String {
    let mut ids: Vec<&str> = indices
        .iter()
        .map(|index| examples[*index].example_id.as_str())
        .collect();
    ids.sort_unstable();
    let mut bytes = b"homework-datasets/component-id/v1\n".to_vec();
    for id in ids {
        bytes.extend_from_slice(id.len().to_string().as_bytes());
        bytes.push(b':');
        bytes.extend_from_slice(id.as_bytes());
        bytes.push(b'\n');
    }
    format!("component-{}", sha256_hex(&bytes))
}

fn build_components(
    examples: &[LabeledExample],
    content_sha256_by_example: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<Component>, DatasetError> {
    let example_count = examples.len();
    let mut units = DisjointSet::new(example_count);
    let mut first_by_submission: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_source_group: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_leakage_unit: BTreeMap<(LeakageUnitKind, &str), usize> = BTreeMap::new();
    let mut first_by_content_sha256: BTreeMap<&str, usize> = BTreeMap::new();

    for (index, example) in examples.iter().enumerate() {
        for submission in [example.left_id.as_str(), example.right_id.as_str()] {
            match first_by_submission.get(submission) {
                Some(&first) => units.union(index, first),
                None => {
                    first_by_submission.insert(submission, index);
                }
            }
        }
        match first_by_source_group.get(example.source_group_id.as_str()) {
            Some(&first) => units.union(index, first),
            None => {
                first_by_source_group.insert(example.source_group_id.as_str(), index);
            }
        }
        for unit in &example.leakage_units {
            match first_by_leakage_unit.get(&(unit.kind, unit.id.as_str())) {
                Some(&first) => units.union(index, first),
                None => {
                    first_by_leakage_unit.insert((unit.kind, unit.id.as_str()), index);
                }
            }
        }
        if let Some(digests) = content_sha256_by_example.get(&example.example_id) {
            for digest in digests {
                if !crate::validation::is_lower_sha256_hex(digest) {
                    return Err(DatasetError::InvalidInput("invalid_content_sha256"));
                }
                match first_by_content_sha256.get(digest.as_str()) {
                    Some(&first) => units.union(index, first),
                    None => {
                        first_by_content_sha256.insert(digest.as_str(), index);
                    }
                }
            }
        }
    }

    let mut grouped: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..example_count {
        let root = units.find(index);
        grouped.entry(root).or_default().push(index);
    }

    Ok(grouped
        .into_values()
        .map(|indices| {
            let contains_synthetic = indices.iter().any(|index| examples[*index].synthetic);
            let canonical_key = canonical_component_key(examples, &indices);
            let component_id = component_id(examples, &indices);
            let min_source_group_id = indices
                .iter()
                .map(|index| examples[*index].source_group_id.as_str())
                .min()
                .unwrap_or_default()
                .to_owned();
            let min_example_id = indices
                .iter()
                .map(|index| examples[*index].example_id.as_str())
                .min()
                .unwrap_or_default()
                .to_owned();
            Component {
                leakage_units: {
                    let mut units_in_component = BTreeSet::new();
                    for &index in &indices {
                        for unit in &examples[index].leakage_units {
                            units_in_component.insert(unit.clone());
                        }
                    }
                    units_in_component.into_iter().collect()
                },
                indices,
                canonical_key,
                component_id,
                min_source_group_id,
                min_example_id,
                contains_synthetic,
            }
        })
        .collect())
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

fn verify_assignment(
    examples: &[LabeledExample],
    assignment: &[Split],
    held_out_example_ids: &BTreeSet<String>,
) -> Result<(), DatasetError> {
    fn register<T: Ord>(
        seen: &mut BTreeMap<T, Split>,
        key: T,
        split: Split,
    ) -> Result<(), DatasetError> {
        match seen.get(&key) {
            Some(existing) if *existing != split => Err(DatasetError::SplitLeakage),
            Some(_) => Ok(()),
            None => {
                seen.insert(key, split);
                Ok(())
            }
        }
    }

    let mut submission_splits: BTreeMap<&str, Split> = BTreeMap::new();
    let mut source_group_splits: BTreeMap<&str, Split> = BTreeMap::new();
    let mut leakage_unit_splits: BTreeMap<(LeakageUnitKind, &str), Split> = BTreeMap::new();

    for (index, example) in examples.iter().enumerate() {
        let split = assignment[index];
        if example.synthetic && split != Split::Train {
            return Err(DatasetError::SplitLeakage);
        }
        if held_out_example_ids.contains(&example.example_id) && split != Split::Test {
            return Err(DatasetError::SplitLeakage);
        }
        register(&mut submission_splits, example.left_id.as_str(), split)?;
        register(&mut submission_splits, example.right_id.as_str(), split)?;
        register(
            &mut source_group_splits,
            example.source_group_id.as_str(),
            split,
        )?;
        for unit in &example.leakage_units {
            register(
                &mut leakage_unit_splits,
                (unit.kind, unit.id.as_str()),
                split,
            )?;
        }
    }
    Ok(())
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
        if policy.policy_version.trim().is_empty() {
            return Err(DatasetError::InvalidInput("missing_policy_version"));
        }
        if policy.policy_version != crate::GROUPED_SPLIT_POLICY_VERSION {
            return Err(DatasetError::InvalidInput("unsupported_policy_version"));
        }
        if policy.seed.trim().is_empty() {
            return Err(DatasetError::InvalidInput("missing_seed"));
        }
        let examples = &dataset.examples;
        let components = build_components(examples, content_sha256_by_example)?;
        let total_components = components.len() as u64;
        if total_components < 3 {
            return Err(DatasetError::SplitLeakage);
        }

        let mut eligible: Vec<&Component> = Vec::new();
        let mut forced_train = 0u64;
        let mut forced_test = 0u64;
        let mut component_forced: Vec<(usize, Split)> = Vec::new();
        for (component_index, component) in components.iter().enumerate() {
            let is_held_out = component
                .indices
                .iter()
                .any(|index| held_out_example_ids.contains(&examples[*index].example_id));
            if component.contains_synthetic && is_held_out {
                // A component cannot satisfy both train-only and held-out-test.
                return Err(DatasetError::SplitLeakage);
            }
            if component.contains_synthetic {
                forced_train += 1;
                component_forced.push((component_index, Split::Train));
            } else if is_held_out {
                forced_test += 1;
                component_forced.push((component_index, Split::Test));
            } else {
                eligible.push(component);
            }
        }
        eligible.sort_by(|left, right| {
            component_priority(policy, left)
                .cmp(&component_priority(policy, right))
                .then_with(|| left.min_source_group_id.cmp(&right.min_source_group_id))
                .then_with(|| left.min_example_id.cmp(&right.min_example_id))
        });

        let target_groups = apportion(total_components, [70, 15, 15]);
        let target_examples = apportion(examples.len() as u64, [70, 15, 15]);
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
                    .map(|index| {
                        (actual[index] as i64 - target_groups[index] as i64).unsigned_abs()
                    })
                    .sum();
                if best.is_none_or(|(_, best_deviation)| deviation < best_deviation) {
                    best = Some((actual, deviation));
                }
            }
        }
        let (actual_groups, _) = best.ok_or(DatasetError::SplitLeakage)?;

        let extra_train = actual_groups[0] - forced_train;
        let extra_calibration = actual_groups[1];
        let mut assignment = vec![Split::Train; examples.len()];
        for (component_index, split) in component_forced {
            for &index in &components[component_index].indices {
                assignment[index] = split;
            }
        }
        for (position, component) in eligible.iter().enumerate() {
            let position = position as u64;
            let split = if position < extra_train {
                Split::Train
            } else if position < extra_train + extra_calibration {
                Split::Calibration
            } else {
                Split::Test
            };
            for &index in &component.indices {
                assignment[index] = split;
            }
        }
        verify_assignment(examples, &assignment, held_out_example_ids)?;

        let mut actual_example_counts = [0u64; 3];
        for split in &assignment {
            actual_example_counts[split_index(*split)] += 1;
        }
        let mut unit_assignments: BTreeMap<Split, Vec<crate::LeakageUnit>> = BTreeMap::from([
            (Split::Train, Vec::new()),
            (Split::Calibration, Vec::new()),
            (Split::Test, Vec::new()),
        ]);
        for (component_index, component) in components.iter().enumerate() {
            let split = assignment[component.indices[0]];
            let _ = component_index;
            unit_assignments
                .entry(split)
                .or_default()
                .extend(component.leakage_units.iter().cloned());
        }
        for units in unit_assignments.values_mut() {
            units.sort();
            units.dedup();
        }
        let mut actual_group_counts = [0u64; 3];
        let mut calibration_components: Vec<&Component> = Vec::new();
        for component in &components {
            let split = assignment[component.indices[0]];
            actual_group_counts[split_index(split)] += 1;
        }
        // Use the eligible canonical order for the calibration partition.
        for component in &eligible {
            if assignment[component.indices[0]] == Split::Calibration {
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
                calibration_fit_example_count += component.indices.len() as u64;
            } else {
                calibration_check_component_ids.push(component.component_id.clone());
                calibration_check_example_count += component.indices.len() as u64;
            }
            for &index in &component.indices {
                calibration_partition.insert(examples[index].example_id.clone(), part);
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

        let mut exchange_rows: Vec<SplitExample> = examples
            .iter()
            .enumerate()
            .map(|(index, example)| SplitExample {
                example_id: example.example_id.clone(),
                left_id: example.left_id.clone(),
                right_id: example.right_id.clone(),
                label: example.label,
                split: assignment[index],
                source_group_id: example.source_group_id.clone(),
            })
            .collect();
        exchange_rows.sort_by(|left, right| left.example_id.cmp(&right.example_id));
        let exchange = DatasetSplitExchange {
            examples: exchange_rows,
        };
        let mut metadata = BTreeMap::new();
        let component_id_by_example: BTreeMap<&str, &str> = components
            .iter()
            .flat_map(|component| {
                component.indices.iter().map(move |index| {
                    (
                        examples[*index].example_id.as_str(),
                        component.component_id.as_str(),
                    )
                })
            })
            .collect();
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
                },
            );
        }

        Ok(GroupedSplitPlan {
            result: DatasetSplitResult {
                exchange,
                policy_version: policy.policy_version.clone(),
                seed: policy.seed.clone(),
                metadata,
            },
            calibration_partition,
            target_group_counts: counts_map(target_groups),
            actual_group_counts: counts_map(actual_group_counts),
            target_example_counts: counts_map(target_examples),
            group_count_deviations,
            forced_constraints: ForcedConstraints {
                synthetic_components_to_train: forced_train,
                held_out_components_to_test: forced_test,
            },
            held_out_unit_kind: None,
            calibration_fit_component_ids,
            calibration_check_component_ids,
            calibration_fit_group_count: fit_group_count,
            calibration_check_group_count: check_group_count,
            calibration_fit_example_count,
            calibration_check_example_count,
            blocked_or_unsupported_strata: Vec::new(),
            unit_assignments,
            near_duplicate_edges_crossing_splits: 0,
        })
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
        if policy.policy_version != crate::GROUPED_SPLIT_POLICY_VERSION {
            return Err(DatasetError::InvalidInput("unsupported_policy_version"));
        }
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
        let mut annotated = dataset.clone();
        let detection = crate::detect_near_duplicates(documents)?;
        detection.attach_to_dataset(&mut annotated);
        let mut content_hashes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (example_id, files) in documents {
            content_hashes.insert(
                example_id.clone(),
                files.iter().map(|bytes| sha256_hex(bytes)).collect(),
            );
        }
        let mut plan = self.assign_splits_with_content_hashes(
            &annotated,
            policy,
            &content_hashes,
            held_out
                .map(|input| &input.example_ids)
                .unwrap_or(&BTreeSet::new()),
        )?;
        let split_by_id: BTreeMap<&str, Split> = plan
            .result
            .exchange
            .examples
            .iter()
            .map(|row| (row.example_id.as_str(), row.split))
            .collect();
        let crossing = detection
            .edges
            .iter()
            .filter(|edge| {
                split_by_id.get(edge.left_example_id.as_str())
                    != split_by_id.get(edge.right_example_id.as_str())
            })
            .count() as u64;
        if crossing != 0 {
            return Err(DatasetError::SplitLeakage);
        }
        plan.near_duplicate_edges_crossing_splits = crossing;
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
