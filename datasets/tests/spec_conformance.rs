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
        assignment_id: "assignment-conformance-1".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned()],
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
        policy_version: plan.result.policy_version.clone(),
        seed: plan.result.seed.clone(),
        ontology_version: ONTOLOGY.to_owned(),
        near_duplicate_version: String::new(),
        held_out_unit_kind: None,
        held_out_example_ids: None,
        immutable_version: "split-proof/1.0.0".to_owned(),
        package_kind: homework_datasets::PackageKind::Full,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    plan.apply_to_proof(&mut proof);
    proof
}

fn distinct_body(index: usize) -> Vec<u8> {
    let letter = char::from(b'a' + index as u8);
    letter.to_string().repeat(40).into_bytes()
}

#[test]
fn ingestion_rejects_wrong_definition_version_duplicate_adjudications_and_invalid_span_hash() {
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
fn splitter_rejects_unpinned_policy_version_and_keeps_shared_units_together() {
    let mut examples: Vec<LabeledExample> = (0..6)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let shared_unit = LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "shared-conformance-author".to_owned(),
    };
    examples[0].leakage_units.push(shared_unit.clone());
    examples[1].leakage_units.push(shared_unit.clone());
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
        .expect("six examples with one shared unit should split");
    let split_of = |id: &str| {
        plan.result
            .exchange
            .examples
            .iter()
            .find(|row| row.example_id == id)
            .map(|row| row.split)
            .unwrap()
    };
    assert_eq!(split_of("conf-ex-00"), split_of("conf-ex-01"));
    assert_eq!(
        plan.result
            .metadata_for("conf-ex-00")
            .unwrap()
            .component_id,
        plan.result
            .metadata_for("conf-ex-01")
            .unwrap()
            .component_id
    );
    assert_eq!(
        plan.result.metadata_for("conf-ex-00").unwrap().leakage_units,
        vec![shared_unit]
    );
    let proof = proof_from_plan(&plan);
    assert_eq!(proof.validate(), Ok(()));
    assert_eq!(proof.near_duplicate_version, "homework-datasets/near-duplicate/v1");
    assert_eq!(proof.policy_version, "grouped-split/1");
    assert_eq!(proof.seed, "conformance-seed");
    assert_eq!(proof.held_out_unit_kind, None);
    assert_eq!(proof.held_out_example_ids, None);
    assert_eq!(proof.package_kind, homework_datasets::PackageKind::Full);
    assert_eq!(proof.source_package_sha256, None);
    assert_eq!(proof.source_split_proof_sha256, None);
}

#[test]
fn apply_to_proof_records_only_retained_split_inputs() {
    let examples: Vec<LabeledExample> = (0..6)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let dataset = ingest(examples);
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for (index, ex) in dataset.examples.iter().enumerate() {
        documents.insert(ex.example_id.clone(), vec![distinct_body(index)]);
    }
    let held_out = HeldOutInput {
        unit_kind: HeldOutUnitKind::Offering,
        example_ids: std::collections::BTreeSet::from(["conf-ex-03".to_owned()]),
    };
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_content(&dataset, &policy(), &documents, Some(&held_out))
        .expect("held-out trigger and five eligible components should split");
    assert_eq!(
        plan.held_out_example_ids,
        Some(vec!["conf-ex-03".to_owned()])
    );

    let mut proof = proof_from_plan(&plan);
    assert_eq!(proof.held_out_unit_kind, Some(HeldOutUnitKind::Offering));
    assert_eq!(proof.held_out_example_ids, Some(vec!["conf-ex-03".to_owned()]));
    assert_eq!(proof.validate(), Ok(()));

    let sentinel = "a".repeat(64);
    proof.near_duplicate_version = "stale-detector".to_owned();
    proof.exchange_sha256 = sentinel.clone();
    proof.metadata_sha256 = sentinel.clone();
    proof.adjudication_sha256 = sentinel.clone();
    proof.content_manifest_sha256 = sentinel.clone();
    proof.immutable_version = "split-proof/7.0.0".to_owned();
    proof.held_out_unit_kind = None;
    proof.held_out_example_ids = None;
    plan.apply_to_proof(&mut proof);
    assert_eq!(
        proof.near_duplicate_version,
        "homework-datasets/near-duplicate/v1"
    );
    assert_eq!(proof.held_out_unit_kind, Some(HeldOutUnitKind::Offering));
    assert_eq!(proof.held_out_example_ids, Some(vec!["conf-ex-03".to_owned()]));
    assert_eq!(proof.package_kind, homework_datasets::PackageKind::Full);
    assert_eq!(proof.source_package_sha256, None);
    assert_eq!(proof.source_split_proof_sha256, None);
    // apply_to_proof copies retained split inputs only; the artifact digests
    // and immutable version are owned by the sealing layer.
    assert_eq!(proof.exchange_sha256, sentinel);
    assert_eq!(proof.metadata_sha256, "a".repeat(64));
    assert_eq!(proof.adjudication_sha256, "a".repeat(64));
    assert_eq!(proof.content_manifest_sha256, "a".repeat(64));
    assert_eq!(proof.immutable_version, "split-proof/7.0.0");
    assert_eq!(proof.validate(), Ok(()));
}

#[test]
fn content_only_assignment_forces_exact_and_near_duplicate_examples_into_one_split() {
    let examples: Vec<LabeledExample> = (0..12)
        .map(|index| example(index, Label::UnrelatedNegative))
        .collect();
    let mut dataset = ingest(examples);
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for (index, ex) in dataset.examples.iter().enumerate() {
        documents.insert(ex.example_id.clone(), vec![distinct_body(index)]);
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
    dataset.examples[4].leakage_units.push(unit.clone());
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
    assert_eq!(
        split_of(&dataset.examples[2].example_id),
        split_of(&dataset.examples[4].example_id)
    );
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
    assert_eq!(
        plan.result
            .metadata_for(&dataset.examples[2].example_id)
            .unwrap()
            .leakage_units,
        vec![unit]
    );
    assert!(
        plan.result
            .metadata_for(&near_a)
            .unwrap()
            .leakage_units
            .is_empty()
    );
    assert_eq!(plan.held_out_unit_kind, Some(HeldOutUnitKind::Offering));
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
        .enumerate()
        .map(|(index, ex)| (ex.example_id.clone(), vec![distinct_body(index)]))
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
    // Content-derived near-duplicate clusters group rows without being
    // persisted as supplemental leakage units.
    assert!(
        plan.result
            .metadata_for(&shared_a)
            .unwrap()
            .leakage_units
            .is_empty()
    );
    assert!(
        plan.result
            .metadata_for(&empty_a)
            .unwrap()
            .leakage_units
            .is_empty()
    );
}
