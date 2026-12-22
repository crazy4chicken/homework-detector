use std::collections::BTreeMap;

use homework_datasets::{
    Adjudication, DatasetError, DatasetIngestor, DatasetScope, DefaultDatasetIngestor,
    DeterministicGroupedSplitter, HeldOutInput, HeldOutUnitKind, IngestionBatch, Label,
    LabeledExample, LeakageUnit, LeakageUnitKind, Side, Split, SplitPolicy, SupportingSpan,
    detect_near_duplicates,
};

const ONTOLOGY: &str = "homework-ontology/1";
const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn scope() -> DatasetScope {
    DatasetScope {
        scope_id: "scope-conformance-1".to_owned(),
        assignment_id: "assignment-conformance-1".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned()],
        cross_cohort_authorized: false,
    }
}

fn example(index: usize, label: Label) -> LabeledExample {
    LabeledExample {
        example_id: format!("conf-ex-{index:02}"),
        left_id: format!("conf-left-{index:02}"),
        right_id: format!("conf-right-{index:02}"),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        label,
        hard_negative: None,
        adjudication: Adjudication {
            adjudication_id: format!("conf-adj-{index:02}"),
            adjudicator: "conformance-annotator".to_owned(),
            adjudicated_on: "2026-12-22".to_owned(),
            definition_version: ONTOLOGY.to_owned(),
            rationale: "Synthetic in-memory fixture for conformance tests.".to_owned(),
            supporting_spans: vec![SupportingSpan {
                side: Side::Left,
                file_id: format!("conf-file-{index:02}"),
                content_sha256: HASH_A.to_owned(),
                start_byte: 0,
                end_byte: 4,
            }],
            group_id: None,
        },
        source_group_id: format!("conf-group-{index:02}"),
        leakage_units: Vec::new(),
        synthetic: false,
    }
}

fn ingest(examples: Vec<LabeledExample>) -> homework_datasets::IngestedDataset {
    DefaultDatasetIngestor
        .ingest(
            &scope(),
            IngestionBatch {
                ontology_version: ONTOLOGY.to_owned(),
                examples,
            },
        )
        .expect("valid fixture should ingest")
}

fn policy() -> SplitPolicy {
    SplitPolicy {
        policy_version: "grouped-split/1".to_owned(),
        seed: "conformance-seed".to_owned(),
    }
}

fn proof_from_plan(plan: &homework_datasets::GroupedSplitPlan) -> homework_datasets::SplitProof {
    let mut proof = homework_datasets::SplitProof {
        policy_version: String::new(),
        seed: String::new(),
        ontology_version: String::new(),
        near_duplicate_version: String::new(),
        counts_by_split: BTreeMap::new(),
        unit_assignments: BTreeMap::new(),
        target_group_counts: BTreeMap::new(),
        actual_group_counts: BTreeMap::new(),
        target_example_counts: BTreeMap::new(),
        group_count_deviations: BTreeMap::new(),
        forced_constraints: Default::default(),
        hard_negative_class_counts: BTreeMap::new(),
        calibration_fit_component_ids: Vec::new(),
        calibration_check_component_ids: Vec::new(),
        calibration_fit_group_count: 0,
        calibration_check_group_count: 0,
        calibration_fit_example_count: 0,
        calibration_check_example_count: 0,
        blocked_or_unsupported_strata: Vec::new(),
        zero_crossing_verified: false,
        near_duplicate_edges_crossing_splits: 99,
        synthetic_train_only_verified: false,
        held_out_unit_kind: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: String::new(),
        package_kind: homework_datasets::PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    proof.policy_version = plan.result.policy_version.clone();
    proof.seed = plan.result.seed.clone();
    proof.ontology_version = ONTOLOGY.to_owned();
    plan.apply_to_proof(&mut proof);
    proof.immutable_version = "split-proof/1.0.0".to_owned();
    proof
}

#[test]
fn ingestion_rejects_non_iso_dates_wrong_definition_version_and_duplicate_adjudications() {
    let mut bad_date = example(1, Label::UnrelatedNegative);
    bad_date.adjudication.adjudicated_on = "2026-02-30".to_owned();
    assert_eq!(
        DefaultDatasetIngestor
            .ingest(
                &scope(),
                IngestionBatch {
                    ontology_version: ONTOLOGY.to_owned(),
                    examples: vec![bad_date],
                }
            )
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_adjudicated_on")
    );
    let mut wrong_definition = example(2, Label::UnrelatedNegative);
    wrong_definition.adjudication.definition_version = "other-ontology/9".to_owned();
    assert_eq!(
        DefaultDatasetIngestor
            .ingest(
                &scope(),
                IngestionBatch {
                    ontology_version: ONTOLOGY.to_owned(),
                    examples: vec![wrong_definition],
                }
            )
            .unwrap_err(),
        DatasetError::InvalidInput("adjudication_definition_version_mismatch")
    );
    let first = example(3, Label::UnrelatedNegative);
    let mut second = example(4, Label::UnrelatedNegative);
    second.adjudication.adjudication_id = first.adjudication.adjudication_id.clone();
    assert_eq!(
        DefaultDatasetIngestor
            .ingest(
                &scope(),
                IngestionBatch {
                    ontology_version: ONTOLOGY.to_owned(),
                    examples: vec![first, second],
                }
            )
            .unwrap_err(),
        DatasetError::InvalidInput("duplicate_adjudication_id")
    );
    let mut uppercase_span = example(5, Label::UnrelatedNegative);
    uppercase_span.adjudication.supporting_spans[0].content_sha256 = HASH_A.to_uppercase();
    assert_eq!(
        DefaultDatasetIngestor
            .ingest(
                &scope(),
                IngestionBatch {
                    ontology_version: ONTOLOGY.to_owned(),
                    examples: vec![uppercase_span],
                }
            )
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_span_content_hash")
    );
}

#[test]
fn splitter_rejects_unpinned_policy_version_and_keeps_all_split_units() {
    let examples: Vec<LabeledExample> = (0..6)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let mut arbitrary = policy();
    arbitrary.policy_version = "grouped-split/999".to_owned();
    assert_eq!(
        DeterministicGroupedSplitter
            .assign_splits_with_plan(&dataset, &arbitrary, &BTreeMap::new(), &Default::default())
            .unwrap_err(),
        DatasetError::InvalidInput("unsupported_policy_version")
    );
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan(&dataset, &policy(), &BTreeMap::new(), &Default::default())
        .expect("six components should split");
    let proof = proof_from_plan(&plan);
    assert_eq!(proof.validate(), Ok(()));
    assert_eq!(proof.counts_by_split.len(), 3);
    assert_eq!(proof.unit_assignments.len(), 3);
    assert!(proof.zero_crossing_verified);
    assert!(proof.synthetic_train_only_verified);
    assert_eq!(proof.near_duplicate_edges_crossing_splits, 0);
}

#[test]
fn apply_to_proof_refuses_to_record_unverified_zero_crossing_or_synthetic_flags() {
    let examples: Vec<LabeledExample> = (0..6)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan(&dataset, &policy(), &BTreeMap::new(), &Default::default())
        .expect("six components should split");
    assert_eq!(proof_from_plan(&plan).validate(), Ok(()));

    let mut crossing_edges = plan.clone();
    crossing_edges.near_duplicate_edges_crossing_splits = 1;
    let crossing_proof = proof_from_plan(&crossing_edges);
    assert!(!crossing_proof.zero_crossing_verified);
    assert!(crossing_proof.synthetic_train_only_verified);
    assert_eq!(
        crossing_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("zero_crossing_not_verified")
    );

    let mut misplaced_synthetic = plan.clone();
    let non_train_id = misplaced_synthetic
        .result
        .exchange
        .examples
        .iter()
        .find(|row| row.split != Split::Train)
        .expect("six components yield calibration and test rows")
        .example_id
        .clone();
    misplaced_synthetic
        .result
        .metadata
        .get_mut(&non_train_id)
        .unwrap()
        .synthetic = true;
    let synthetic_proof = proof_from_plan(&misplaced_synthetic);
    assert!(synthetic_proof.zero_crossing_verified);
    assert!(!synthetic_proof.synthetic_train_only_verified);
    assert_eq!(
        synthetic_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("synthetic_train_only_not_verified")
    );

    let mut crossing_unit = plan.clone();
    let shared_unit = LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "splitter-proof-verification-author".to_owned(),
    };
    crossing_unit
        .unit_assignments
        .get_mut(&Split::Train)
        .unwrap()
        .push(shared_unit.clone());
    crossing_unit
        .unit_assignments
        .get_mut(&Split::Calibration)
        .unwrap()
        .push(shared_unit);
    let unit_proof = proof_from_plan(&crossing_unit);
    assert!(!unit_proof.zero_crossing_verified);
    assert!(unit_proof.synthetic_train_only_verified);
    assert_eq!(
        unit_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("zero_crossing_not_verified")
    );

    let mut linked_examples: Vec<LabeledExample> = (0..6)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let shared_group = linked_examples[0].source_group_id.clone();
    linked_examples[1].source_group_id = shared_group.clone();
    let linked_dataset = ingest(linked_examples);
    let linked_plan = DeterministicGroupedSplitter
        .assign_splits_with_plan(
            &linked_dataset,
            &policy(),
            &BTreeMap::new(),
            &Default::default(),
        )
        .expect("linked examples should still split as one component");
    let linked_ids: Vec<String> = linked_plan
        .result
        .exchange
        .examples
        .iter()
        .filter(|row| row.source_group_id == shared_group)
        .map(|row| row.example_id.clone())
        .collect();
    assert_eq!(linked_ids.len(), 2);
    let original_split = linked_plan
        .result
        .exchange
        .examples
        .iter()
        .find(|row| row.example_id == linked_ids[0])
        .unwrap()
        .split;
    let mut crossing_group = linked_plan.clone();
    let changed_split = [Split::Train, Split::Calibration, Split::Test]
        .into_iter()
        .find(|split| *split != original_split)
        .unwrap();
    crossing_group
        .result
        .exchange
        .examples
        .iter_mut()
        .find(|row| row.example_id == linked_ids[0])
        .unwrap()
        .split = changed_split;
    let group_proof = proof_from_plan(&crossing_group);
    assert!(!group_proof.zero_crossing_verified);
    assert!(group_proof.synthetic_train_only_verified);
    assert_eq!(
        group_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("zero_crossing_not_verified")
    );
}

#[test]
fn content_only_assignment_forces_exact_and_near_duplicate_examples_into_one_split() {
    let examples: Vec<LabeledExample> = (0..12)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let mut dataset = ingest(examples);
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for ex in &dataset.examples {
        documents.insert(
            ex.example_id.clone(),
            vec![format!("unique original content for {}", ex.example_id).into_bytes()],
        );
    }
    // Two examples have identical bytes, and two more are near duplicates.
    let first_id = dataset.examples[0].example_id.clone();
    let second_id = dataset.examples[3].example_id.clone();
    let first_bytes = b"alpha beta gamma delta epsilon zeta eta theta iota kappa".to_vec();
    documents.insert(first_id.clone(), vec![first_bytes.clone()]);
    documents.insert(second_id.clone(), vec![first_bytes]);
    let near_left = "the quick brown fox jumps over the lazy dog and keeps running far away";
    let near_right = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG AND KEEPS RUNNING FAR AWAY";
    let near_a = dataset.examples[1].example_id.clone();
    let near_b = dataset.examples[5].example_id.clone();
    documents.insert(near_a.clone(), vec![near_left.as_bytes().to_vec()]);
    documents.insert(near_b.clone(), vec![near_right.as_bytes().to_vec()]);
    // An explicit duplicate leakage unit must also be honored.
    let unit = LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "shared-author".to_owned(),
    };
    dataset.examples[2].leakage_units.push(unit.clone());
    dataset.examples[4].leakage_units.push(unit);
    let held_out = HeldOutInput {
        unit_kind: HeldOutUnitKind::Offering,
        example_ids: std::collections::BTreeSet::from([dataset.examples[7].example_id.clone()]),
    };
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_content(&dataset, &policy(), &documents, Some(&held_out))
        .expect("content-aware plan should succeed");
    let split_of = |id: &str| {
        plan.result
            .exchange
            .examples
            .iter()
            .find(|row| row.example_id == id)
            .map(|row| row.split)
            .unwrap()
    };
    assert_eq!(split_of(&first_id), split_of(&second_id));
    assert_eq!(split_of(&near_a), split_of(&near_b));
    let detection = detect_near_duplicates(&documents).unwrap();
    assert!(
        detection
            .edges
            .iter()
            .any(|edge| edge.left_example_id == near_a && edge.right_example_id == near_b)
    );
    assert_eq!(plan.near_duplicate_edges_crossing_splits, 0);
    let plan_value = plan.result.metadata_for(&first_id).unwrap();
    assert_eq!(
        plan.result.metadata_for(&second_id).unwrap().component_id,
        plan_value.component_id
    );
    assert_eq!(split_of(&dataset.examples[7].example_id), Split::Test);
}

#[test]
fn splitter_accepts_multi_file_content_hash_sets_for_one_example() {
    let examples: Vec<LabeledExample> = (0..8)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let mut hashes: BTreeMap<String, Vec<String>> = dataset
        .examples
        .iter()
        .enumerate()
        .map(|(index, example)| {
            (
                example.example_id.clone(),
                vec![format!("{:064x}", 100 + index)],
            )
        })
        .collect();
    hashes
        .get_mut(&dataset.examples[1].example_id)
        .unwrap()
        .push(HASH_B.to_owned());
    hashes
        .get_mut(&dataset.examples[6].example_id)
        .unwrap()
        .push(HASH_B.to_owned());
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_content_hashes(&dataset, &policy(), &hashes, &Default::default())
        .unwrap();
    let split_of = |index: usize| {
        let id = &dataset.examples[index].example_id;
        plan.result
            .exchange
            .examples
            .iter()
            .find(|row| &row.example_id == id)
            .unwrap()
            .split
    };
    assert_eq!(split_of(1), split_of(6));
    let mut uppercase = hashes.clone();
    uppercase.get_mut(&dataset.examples[0].example_id).unwrap()[0] = HASH_A.to_uppercase();
    assert_eq!(
        DeterministicGroupedSplitter
            .assign_splits_with_content_hashes(&dataset, &policy(), &uppercase, &Default::default())
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_content_sha256")
    );
}

#[test]
fn content_aware_splitter_requires_complete_documents_and_rejects_unknown_ids() {
    let examples: Vec<LabeledExample> = (0..8)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let documents: BTreeMap<String, Vec<Vec<u8>>> = dataset
        .examples
        .iter()
        .map(|ex| {
            (
                ex.example_id.clone(),
                vec![format!("unique content for {}", ex.example_id).into_bytes()],
            )
        })
        .collect();
    let missing_id = dataset.examples[0].example_id.clone();
    let mut missing = documents.clone();
    missing.remove(&missing_id);
    assert_eq!(
        DeterministicGroupedSplitter
            .assign_splits_with_plan_and_content(&dataset, &policy(), &missing, None)
            .unwrap_err(),
        DatasetError::InvalidInput("missing_example_files")
    );
    let mut unknown = documents.clone();
    unknown.insert(
        "unknown-example".to_owned(),
        vec![b"unknown content".to_vec()],
    );
    assert_eq!(
        DeterministicGroupedSplitter
            .assign_splits_with_plan_and_content(&dataset, &policy(), &unknown, None)
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
}

#[test]
fn content_aware_splitter_preserves_multifile_overlap_and_empty_content() {
    let examples: Vec<LabeledExample> = (0..10)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = dataset
        .examples
        .iter()
        .map(|ex| {
            (
                ex.example_id.clone(),
                vec![format!("distinct document body for {}", ex.example_id).into_bytes()],
            )
        })
        .collect();
    let shared_bytes = b"shared exact content across two examples".to_vec();
    let shared_a = dataset.examples[0].example_id.clone();
    let shared_b = dataset.examples[1].example_id.clone();
    documents.insert(
        shared_a.clone(),
        vec![
            b"first file only in example zero".to_vec(),
            shared_bytes.clone(),
        ],
    );
    documents.insert(
        shared_b.clone(),
        vec![shared_bytes, b"second file only in example one".to_vec()],
    );
    let empty_a = dataset.examples[2].example_id.clone();
    let empty_b = dataset.examples[3].example_id.clone();
    documents.insert(empty_a.clone(), vec![Vec::new()]);
    documents.insert(empty_b.clone(), vec![Vec::new()]);
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_content(&dataset, &policy(), &documents, None)
        .expect("legitimate content shapes should split");
    let split_of = |id: &str| {
        plan.result
            .exchange
            .examples
            .iter()
            .find(|row| row.example_id == id)
            .map(|row| row.split)
            .unwrap()
    };
    assert_eq!(plan.result.exchange.examples.len(), dataset.examples.len());
    assert_eq!(split_of(&shared_a), split_of(&shared_b));
    assert_eq!(split_of(&empty_a), split_of(&empty_b));
    assert_eq!(
        plan.result.metadata_for(&shared_a).unwrap().component_id,
        plan.result.metadata_for(&shared_b).unwrap().component_id
    );
    assert_eq!(
        plan.result.metadata_for(&empty_a).unwrap().component_id,
        plan.result.metadata_for(&empty_b).unwrap().component_id
    );
}
