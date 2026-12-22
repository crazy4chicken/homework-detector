use std::collections::{BTreeMap, BTreeSet};

use homework_datasets::{
    Adjudication, CalibrationPart, DatasetError, DatasetIngestor, DatasetScope, DatasetSplitResult,
    DefaultDatasetIngestor, DeterministicGroupedSplitter, ExampleMetadata, HardNegativeClass,
    HeldOutInput, HeldOutUnitKind, IngestedDataset, IngestionBatch, Label, LabeledExample,
    LeakageSafeSplitter, LeakageUnit, LeakageUnitKind, Side, Split, SplitPolicy, SupportingSpan,
};

const ONTOLOGY: &str = "homework-ontology/1";
const POLICY_VERSION: &str = "grouped-split/1";

fn sha256_hex() -> String {
    "0123456789abcdef".repeat(4)
}

fn authorization() -> DatasetScope {
    DatasetScope {
        assignment_id: "fixture-assignment".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned(), "cohort-b".to_owned()],
    }
}

fn adjudication(id: &str) -> Adjudication {
    Adjudication {
        adjudication_id: id.to_owned(),
        definition_version: ONTOLOGY.to_owned(),
        rationale: "Synthetic test fixture adjudication.".to_owned(),
        supporting_spans: vec![SupportingSpan {
            side: Side::Left,
            file_id: "fixture-file-left".to_owned(),
            content_sha256: sha256_hex(),
            start_byte: 0,
            end_byte: 12,
        }],
        group_id: None,
    }
}

fn example(id: &str, left_id: &str, right_id: &str, label: Label) -> LabeledExample {
    LabeledExample {
        example_id: id.to_owned(),
        left_id: left_id.to_owned(),
        right_id: right_id.to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        label,
        hard_negative: None,
        adjudication: adjudication(&format!("adjudication-{id}")),
        source_group_id: format!("group-{id}"),
        leakage_units: Vec::new(),
        synthetic: false,
    }
}

fn policy(seed: &str) -> SplitPolicy {
    SplitPolicy {
        policy_version: POLICY_VERSION.to_owned(),
        seed: seed.to_owned(),
    }
}

fn ingest_result(examples: Vec<LabeledExample>) -> Result<IngestedDataset, DatasetError> {
    DefaultDatasetIngestor.ingest(
        &authorization(),
        IngestionBatch {
            ontology_version: ONTOLOGY.to_owned(),
            examples,
        },
    )
}

fn ingest_ok(examples: Vec<LabeledExample>) -> IngestedDataset {
    ingest_result(examples).expect("the fixture batch should be accepted")
}

fn assign_result(
    dataset: &IngestedDataset,
    policy: &SplitPolicy,
) -> Result<DatasetSplitResult, DatasetError> {
    DeterministicGroupedSplitter.assign_splits(dataset, policy)
}

fn assign_ok(dataset: &IngestedDataset, seed: &str) -> DatasetSplitResult {
    assign_result(dataset, &policy(seed)).expect("the fixture dataset should be split")
}

fn splits_by_example(result: &DatasetSplitResult) -> BTreeMap<String, Split> {
    result
        .exchange
        .examples
        .iter()
        .map(|record| (record.example_id.clone(), record.split))
        .collect()
}

fn assert_zero_crossing(examples: &[LabeledExample], result: &DatasetSplitResult) {
    let by_example = splits_by_example(result);
    assert_eq!(by_example.len(), examples.len());

    let mut submission_splits: BTreeMap<&str, Split> = BTreeMap::new();
    let mut source_group_splits: BTreeMap<&str, Split> = BTreeMap::new();
    let mut unit_splits: BTreeMap<(LeakageUnitKind, &str), Split> = BTreeMap::new();

    for example in examples {
        let split = by_example[&example.example_id];
        for submission in [example.left_id.as_str(), example.right_id.as_str()] {
            if let Some(existing) = submission_splits.insert(submission, split) {
                assert_eq!(existing, split, "a submission crossed splits");
            }
        }
        if let Some(existing) = source_group_splits.insert(example.source_group_id.as_str(), split)
        {
            assert_eq!(existing, split, "a source_group_id crossed splits");
        }
        for unit in &example.leakage_units {
            let key = (unit.kind, unit.id.as_str());
            if let Some(existing) = unit_splits.insert(key, split) {
                assert_eq!(existing, split, "a leakage unit crossed splits");
            }
        }

        let metadata = result
            .metadata_for(&example.example_id)
            .expect("every exchange row needs companion metadata");
        assert_eq!(metadata.synthetic, example.synthetic);
        assert_eq!(
            metadata.adjudication_id,
            example.adjudication.adjudication_id
        );
        assert_eq!(metadata.hard_negative_class, example.hard_negative);
        if example.synthetic {
            assert_eq!(split, Split::Train, "synthetic data left train");
        }
    }

    assert_eq!(result.metadata.len(), examples.len());
    assert!(result.metadata_for("not-an-example").is_none());
}

#[test]
fn accepts_complete_traceable_labels_and_preserves_them_exactly() {
    let labels = [
        Label::CopyingPositive,
        Label::SharedSourceNegative,
        Label::PermittedCollaborationNegative,
        Label::UnrelatedNegative,
        Label::Uncertain,
    ];
    let mut examples: Vec<LabeledExample> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            example(
                &format!("ex-{index}"),
                &format!("left-{index}"),
                &format!("right-{index}"),
                *label,
            )
        })
        .collect();
    examples[1].hard_negative = Some(HardNegativeClass::StarterFileOrTemplate);
    examples[2].hard_negative = Some(HardNegativeClass::PermittedGroupWork);
    examples[4].adjudication.group_id = Some("adjudication-group-1".to_owned());
    examples[4]
        .adjudication
        .supporting_spans
        .push(SupportingSpan {
            side: Side::Right,
            file_id: "fixture-file-right".to_owned(),
            content_sha256: "0123456789abcdef".repeat(4),
            start_byte: 4,
            end_byte: 9,
        });
    let submitted = examples.clone();

    let accepted = DefaultDatasetIngestor
        .ingest(
            &authorization(),
            IngestionBatch {
                ontology_version: ONTOLOGY.to_owned(),
                examples,
            },
        )
        .expect("complete adjudicated labels should be accepted");

    assert_eq!(accepted.examples, submitted);
    assert_eq!(accepted.scope, authorization());
    assert_eq!(accepted.ontology_version, ONTOLOGY);
    assert_eq!(accepted.examples[1].label, Label::SharedSourceNegative);
    assert_eq!(
        accepted.examples[2].label,
        Label::PermittedCollaborationNegative
    );
    assert_eq!(
        accepted.examples[1].hard_negative,
        Some(HardNegativeClass::StarterFileOrTemplate)
    );
    assert_eq!(accepted.examples[4].label, Label::Uncertain);
}

#[test]
fn rejects_missing_or_blank_adjudication_fields_with_typed_codes() {
    let base = example("a", "left-a", "right-a", Label::CopyingPositive);

    let mut missing_id = base.clone();
    missing_id.adjudication.adjudication_id.clear();
    assert_eq!(
        ingest_result(vec![missing_id]),
        Err(DatasetError::InvalidInput("missing_adjudication_id"))
    );

    let mut missing_definition = base.clone();
    missing_definition.adjudication.definition_version.clear();
    assert_eq!(
        ingest_result(vec![missing_definition]),
        Err(DatasetError::InvalidInput("missing_definition_version"))
    );

    let mut missing_rationale = base.clone();
    missing_rationale.adjudication.rationale.clear();
    assert_eq!(
        ingest_result(vec![missing_rationale]),
        Err(DatasetError::InvalidInput("missing_rationale"))
    );

    let mut missing_spans = base;
    missing_spans.adjudication.supporting_spans.clear();
    assert_eq!(
        ingest_result(vec![missing_spans]),
        Err(DatasetError::InvalidInput("missing_supporting_spans"))
    );
}

#[test]
fn rejects_invalid_supporting_spans_with_typed_codes() {
    let base = example("span", "left-span", "right-span", Label::CopyingPositive);

    let mut missing_file = base.clone();
    missing_file.adjudication.supporting_spans[0]
        .file_id
        .clear();
    assert_eq!(
        ingest_result(vec![missing_file]),
        Err(DatasetError::InvalidInput("missing_span_file_id"))
    );

    let mut short_hash = base.clone();
    short_hash.adjudication.supporting_spans[0].content_sha256 = "abc".to_owned();
    assert_eq!(
        ingest_result(vec![short_hash]),
        Err(DatasetError::InvalidInput("invalid_span_content_hash"))
    );

    let mut non_hex_hash = base.clone();
    non_hex_hash.adjudication.supporting_spans[0].content_sha256 = "z".repeat(64);
    assert_eq!(
        ingest_result(vec![non_hex_hash]),
        Err(DatasetError::InvalidInput("invalid_span_content_hash"))
    );

    let mut empty_range = base.clone();
    empty_range.adjudication.supporting_spans[0].start_byte = 5;
    empty_range.adjudication.supporting_spans[0].end_byte = 5;
    assert_eq!(
        ingest_result(vec![empty_range]),
        Err(DatasetError::InvalidInput("invalid_span_offsets"))
    );

    let mut reversed_range = base;
    reversed_range.adjudication.supporting_spans[0].start_byte = 9;
    reversed_range.adjudication.supporting_spans[0].end_byte = 4;
    assert_eq!(
        ingest_result(vec![reversed_range]),
        Err(DatasetError::InvalidInput("invalid_span_offsets"))
    );
}

#[test]
fn rejects_unauthorized_and_out_of_scope_cohorts() {
    let mut outside_left = example("outside-left", "left-o", "right-o", Label::CopyingPositive);
    outside_left.left_cohort_id = "cohort-not-covered".to_owned();
    assert_eq!(
        ingest_result(vec![outside_left]),
        Err(DatasetError::Unauthorized)
    );

    let mut outside_right = example("outside-right", "left-r", "right-r", Label::CopyingPositive);
    outside_right.right_cohort_id = "cohort-not-covered".to_owned();
    assert_eq!(
        ingest_result(vec![outside_right]),
        Err(DatasetError::Unauthorized)
    );

    let mut cross = example("cross", "left-c", "right-c", Label::CopyingPositive);
    cross.left_cohort_id = "cohort-a".to_owned();
    cross.right_cohort_id = "cohort-b".to_owned();
    // Cross-cohort pairs are grouping keys, not authorization: both side
    // cohorts are covered by scope.cohort_ids, so the pair is accepted.
    assert!(ingest_result(vec![cross]).is_ok());

    let mut same_other_cohort = example("same-b", "left-b", "right-b", Label::CopyingPositive);
    same_other_cohort.left_cohort_id = "cohort-b".to_owned();
    same_other_cohort.right_cohort_id = "cohort-b".to_owned();
    assert!(ingest_result(vec![same_other_cohort]).is_ok());

    for mutate in [
        (|value: &mut DatasetScope| value.assignment_id.clear()) as fn(&mut DatasetScope),
        |value: &mut DatasetScope| value.cohort_ids.clear(),
        |value: &mut DatasetScope| value.cohort_ids.push(" ".to_owned()),
    ] {
        let mut incomplete = authorization();
        mutate(&mut incomplete);
        assert_eq!(
            DefaultDatasetIngestor.ingest(
                &incomplete,
                IngestionBatch {
                    ontology_version: ONTOLOGY.to_owned(),
                    examples: vec![example("x", "left-x", "right-x", Label::CopyingPositive)],
                }
            ),
            Err(DatasetError::Unauthorized)
        );
    }
}

#[test]
fn rejects_conflicting_labels_for_the_same_pair_or_group() {
    let positive = example("p1", "left-pair", "right-pair", Label::CopyingPositive);
    let mut reversed_conflict =
        example("p2", "right-pair", "left-pair", Label::SharedSourceNegative);
    reversed_conflict.hard_negative = Some(HardNegativeClass::CommonLibraryOrBoilerplate);
    assert_eq!(
        ingest_result(vec![positive.clone(), reversed_conflict]),
        Err(DatasetError::InvalidInput("conflicting_pair_labels"))
    );

    let reversed_same = example("p3", "right-pair", "left-pair", Label::CopyingPositive);
    assert!(ingest_result(vec![positive, reversed_same]).is_ok());

    let mut group_a = example("g1", "left-g1", "right-g1", Label::CopyingPositive);
    group_a.adjudication.group_id = Some("shared-adjudication-group".to_owned());
    let mut group_b = example("g2", "left-g2", "right-g2", Label::UnrelatedNegative);
    group_b.adjudication.group_id = Some("shared-adjudication-group".to_owned());
    assert_eq!(
        ingest_result(vec![group_a.clone(), group_b]),
        Err(DatasetError::InvalidInput("conflicting_group_labels"))
    );

    let mut group_c = example("g3", "left-g3", "right-g3", Label::CopyingPositive);
    group_c.adjudication.group_id = Some("shared-adjudication-group".to_owned());
    assert!(ingest_result(vec![group_a, group_c]).is_ok());
}

#[test]
fn rejects_structurally_invalid_examples() {
    let mut self_pair = example(
        "self",
        "same-submission",
        "same-submission",
        Label::UnrelatedNegative,
    );
    assert_eq!(
        ingest_result(vec![self_pair.clone()]),
        Err(DatasetError::InvalidInput("self_pair"))
    );
    self_pair.example_id.clear();
    assert_eq!(
        ingest_result(vec![self_pair]),
        Err(DatasetError::InvalidInput("missing_example_id"))
    );

    let first = example("dup", "left-1", "right-1", Label::CopyingPositive);
    let second = example("dup", "left-2", "right-2", Label::CopyingPositive);
    assert_eq!(
        ingest_result(vec![first, second]),
        Err(DatasetError::InvalidInput("duplicate_example_id"))
    );

    let mut missing_group = example("nog", "left-g", "right-g", Label::UnrelatedNegative);
    missing_group.source_group_id.clear();
    assert_eq!(
        ingest_result(vec![missing_group]),
        Err(DatasetError::InvalidInput("missing_source_group_id"))
    );

    let mut blank_unit = example("unit", "left-u", "right-u", Label::UnrelatedNegative);
    blank_unit.leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "  ".to_owned(),
    });
    assert_eq!(
        ingest_result(vec![blank_unit]),
        Err(DatasetError::InvalidInput("empty_leakage_unit_id"))
    );

    let mut missing_right = example("noright", "left-r", "right-r", Label::UnrelatedNegative);
    missing_right.right_id.clear();
    assert_eq!(
        ingest_result(vec![missing_right]),
        Err(DatasetError::InvalidInput("missing_right_id"))
    );

    assert_eq!(
        DefaultDatasetIngestor.ingest(
            &authorization(),
            IngestionBatch {
                ontology_version: " ".to_owned(),
                examples: vec![example("o", "left-o", "right-o", Label::UnrelatedNegative)],
            }
        ),
        Err(DatasetError::InvalidInput("missing_ontology_version"))
    );
    assert_eq!(
        ingest_result(vec![]),
        Err(DatasetError::InvalidInput("empty_examples"))
    );
}

#[test]
fn invalid_span_offsets_fail_with_typed_reason() {
    let mut example = example(
        "offset-example",
        "offset-left",
        "offset-right",
        Label::CopyingPositive,
    );
    example.adjudication.supporting_spans[0].start_byte = 20;
    example.adjudication.supporting_spans[0].end_byte = 10;

    assert_eq!(
        ingest_result(vec![example]),
        Err(DatasetError::InvalidInput("invalid_span_offsets"))
    );
}

#[test]
fn assigns_whole_units_and_preserves_exchange_and_companion_metadata() {
    let labels = [
        Label::CopyingPositive,
        Label::SharedSourceNegative,
        Label::PermittedCollaborationNegative,
        Label::UnrelatedNegative,
        Label::Uncertain,
    ];
    let hard_negatives = [
        Some(HardNegativeClass::StarterFileOrTemplate),
        Some(HardNegativeClass::CommonLibraryOrBoilerplate),
        Some(HardNegativeClass::CitedOrLicensedMaterial),
        Some(HardNegativeClass::PermittedGroupWork),
        Some(HardNegativeClass::PriorYearAuthorizedReuse),
        Some(HardNegativeClass::GeneratedCode),
    ];

    // Ten independent source groups, with two examples in every other group.
    let mut examples = Vec::new();
    for unit in 0..10 {
        for member in 0..2 {
            let id = format!("ex-{unit}-{member}");
            let mut record = example(
                &id,
                &format!("left-{unit}-{member}"),
                &format!("right-{unit}-{member}"),
                labels[(unit * 2 + member) % labels.len()],
            );
            record.source_group_id = format!("source-group-{unit}");
            if unit % 2 == 0
                && matches!(
                    record.label,
                    Label::SharedSourceNegative
                        | Label::PermittedCollaborationNegative
                        | Label::UnrelatedNegative
                )
            {
                record.hard_negative = hard_negatives[(unit + member) % hard_negatives.len()];
            }
            if id == "ex-3-1" {
                record.synthetic = true;
            }
            examples.push(record);
        }
    }

    let dataset = ingest_ok(examples.clone());
    let result = assign_ok(&dataset, "seed-contract");

    assert_eq!(result.policy_version, POLICY_VERSION);
    assert_eq!(result.seed, "seed-contract");
    assert_eq!(result.exchange.examples.len(), examples.len());

    for (output, original) in result.exchange.examples.iter().zip(examples.iter()) {
        assert_eq!(output.example_id, original.example_id);
        assert_eq!(output.left_id, original.left_id);
        assert_eq!(output.right_id, original.right_id);
        assert_eq!(output.label, original.label);
        assert_eq!(output.source_group_id, original.source_group_id);
    }

    let observed_splits: BTreeSet<Split> = result
        .exchange
        .examples
        .iter()
        .map(|record| record.split)
        .collect();
    assert_eq!(
        observed_splits,
        BTreeSet::from([Split::Train, Split::Calibration, Split::Test])
    );

    for original in &examples {
        let metadata = result
            .metadata_for(&original.example_id)
            .expect("companion metadata must exist for every example");
        assert_eq!(
            *metadata,
            ExampleMetadata {
                hard_negative_class: original.hard_negative,
                synthetic: original.synthetic,
                adjudication_id: original.adjudication.adjudication_id.clone(),
                component_id: metadata.component_id.clone(),
                leakage_units: original.leakage_units.clone(),
            }
        );
        assert!(metadata.component_id.starts_with("component-"));
        let output = result
            .exchange
            .examples
            .iter()
            .find(|record| record.example_id == original.example_id)
            .expect("every input example must be present once");
        assert_eq!(output.label, original.label);
        if original.label == Label::SharedSourceNegative {
            assert_ne!(output.label, Label::CopyingPositive);
        }
        if original.label == Label::PermittedCollaborationNegative {
            assert_ne!(output.label, Label::CopyingPositive);
        }
    }

    // Every component has two examples, so the zero-crossing helper must also
    // report both members in one split.
    let split_by_example = splits_by_example(&result);
    for unit in 0..10 {
        assert_eq!(
            split_by_example[&format!("ex-{unit}-0")],
            split_by_example[&format!("ex-{unit}-1")]
        );
    }
    assert_zero_crossing(&examples, &result);

    let synthetic_split = split_by_example["ex-3-1"];
    assert_eq!(synthetic_split, Split::Train);
    assert_eq!(split_by_example["ex-3-0"], Split::Train);
}

#[test]
fn bridges_all_declared_leakage_units_and_submissions_transitively() {
    let mut examples = vec![
        example("e1", "left-e1", "right-e1", Label::CopyingPositive),
        example("e2", "left-e2", "right-e2", Label::CopyingPositive),
        example("e3", "left-e3", "right-e3", Label::CopyingPositive),
        example("e4", "left-e4", "right-e4", Label::CopyingPositive),
        example("e5", "left-e5", "right-e5", Label::CopyingPositive),
        example("e6", "left-e6", "right-e6", Label::CopyingPositive),
        example("e7", "left-e7", "right-e7", Label::CopyingPositive),
    ];
    examples[0].source_group_id = "chain-source-group".to_owned();
    examples[1].source_group_id = "chain-source-group".to_owned();
    examples[1].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "author-1".to_owned(),
    });
    examples[2].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "author-1".to_owned(),
    });
    examples[2].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "copy-cluster-1".to_owned(),
    });
    examples[3].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "copy-cluster-1".to_owned(),
    });
    examples[3].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::NearDuplicateCluster,
        id: "near-duplicate-1".to_owned(),
    });
    examples[4].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::NearDuplicateCluster,
        id: "near-duplicate-1".to_owned(),
    });
    examples[4].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::SharedSourceTemplate,
        id: "template-1".to_owned(),
    });
    examples[5].leakage_units.push(LeakageUnit {
        kind: LeakageUnitKind::SharedSourceTemplate,
        id: "template-1".to_owned(),
    });
    examples[5].right_id = "shared-submission".to_owned();
    examples[6].left_id = "shared-submission".to_owned();

    for index in 8..14 {
        examples.push(example(
            &format!("e{index}"),
            &format!("left-e{index}"),
            &format!("right-e{index}"),
            Label::CopyingPositive,
        ));
    }

    let dataset = ingest_ok(examples.clone());
    let result = assign_ok(&dataset, "seed-bridge");
    let split_by_example = splits_by_example(&result);

    let chain_split = split_by_example["e1"];
    for id in ["e2", "e3", "e4", "e5", "e6", "e7"] {
        assert_eq!(
            split_by_example[id], chain_split,
            "{id} must stay in the same split as the rest of the chain"
        );
    }

    let observed_splits: BTreeSet<Split> = result
        .exchange
        .examples
        .iter()
        .map(|record| record.split)
        .collect();
    assert_eq!(
        observed_splits,
        BTreeSet::from([Split::Train, Split::Calibration, Split::Test])
    );
    assert_eq!(
        result.metadata_for("e3").unwrap().leakage_units,
        vec![
            LeakageUnit {
                kind: LeakageUnitKind::Author,
                id: "author-1".to_owned(),
            },
            LeakageUnit {
                kind: LeakageUnitKind::CopyingCluster,
                id: "copy-cluster-1".to_owned(),
            },
        ]
    );
    // NearDuplicateCluster units are derived from raw content, never persisted
    // in companion metadata.
    assert_eq!(
        result.metadata_for("e4").unwrap().leakage_units,
        vec![LeakageUnit {
            kind: LeakageUnitKind::CopyingCluster,
            id: "copy-cluster-1".to_owned(),
        }]
    );
    assert_zero_crossing(&examples, &result);
}

#[test]
fn split_is_reproducible_order_independent_and_seed_sensitive() {
    let examples: Vec<LabeledExample> = (0..30)
        .map(|index| {
            example(
                &format!("replay-example-{index:02}"),
                &format!("replay-left-{index:02}"),
                &format!("replay-right-{index:02}"),
                Label::CopyingPositive,
            )
        })
        .collect();
    let dataset = ingest_ok(examples);
    let first_policy = policy("seed-alpha");
    let first = assign_result(&dataset, &first_policy).expect("the fixture should split");
    let replay = assign_result(&dataset, &first_policy).expect("replay should succeed");
    assert_eq!(first, replay);

    let mut reversed_dataset = dataset.clone();
    reversed_dataset.examples.reverse();
    let reversed = assign_result(&reversed_dataset, &first_policy)
        .expect("reordered input with the same policy should split");
    assert_eq!(splits_by_example(&first), splits_by_example(&reversed));
    assert_eq!(first.exchange.examples, reversed.exchange.examples);
    assert_eq!(first.metadata, reversed.metadata);
    assert!(
        first
            .exchange
            .examples
            .windows(2)
            .all(|pair| { pair[0].example_id.as_bytes() <= pair[1].example_id.as_bytes() })
    );

    let other_seed =
        assign_result(&dataset, &policy("seed-beta")).expect("the other fixture seed should split");
    assert_ne!(splits_by_example(&first), splits_by_example(&other_seed));
}

#[test]
fn synthetic_examples_are_train_only_and_pin_their_whole_unit() {
    let mut examples: Vec<LabeledExample> = (0..10)
        .map(|index| {
            example(
                &format!("synthetic-base-{index}"),
                &format!("synthetic-left-{index}"),
                &format!("synthetic-right-{index}"),
                Label::CopyingPositive,
            )
        })
        .collect();
    let mut linked_synthetic = example(
        "synthetic-linked",
        "synthetic-linked-left",
        "synthetic-linked-right",
        Label::CopyingPositive,
    );
    linked_synthetic.synthetic = true;
    linked_synthetic.source_group_id = examples[0].source_group_id.clone();
    examples.push(linked_synthetic);

    let mut isolated_synthetic = example(
        "synthetic-isolated",
        "synthetic-isolated-left",
        "synthetic-isolated-right",
        Label::SharedSourceNegative,
    );
    isolated_synthetic.synthetic = true;
    isolated_synthetic.hard_negative = Some(HardNegativeClass::GeneratedCode);
    examples.push(isolated_synthetic);

    let dataset = ingest_ok(examples.clone());
    let result = assign_ok(&dataset, "seed-synthetic");
    let split_by_example = splits_by_example(&result);

    assert_eq!(split_by_example["synthetic-linked"], Split::Train);
    assert_eq!(split_by_example["synthetic-base-0"], Split::Train);
    assert_eq!(split_by_example["synthetic-isolated"], Split::Train);

    for original in &examples {
        if original.synthetic {
            assert_eq!(split_by_example[&original.example_id], Split::Train);
        }
    }
    let observed_splits: BTreeSet<Split> = result
        .exchange
        .examples
        .iter()
        .map(|record| record.split)
        .collect();
    assert_eq!(
        observed_splits,
        BTreeSet::from([Split::Train, Split::Calibration, Split::Test])
    );
    assert_zero_crossing(&examples, &result);
}

#[test]
fn fewer_than_three_components_fail_with_split_leakage_and_emit_no_result() {
    let examples = vec![
        example("few-1", "left-f1", "right-f1", Label::CopyingPositive),
        example("few-2", "left-f2", "right-f2", Label::CopyingPositive),
    ];
    let dataset = ingest_ok(examples);
    assert_eq!(
        assign_result(&dataset, &policy("seed-few")),
        Err(DatasetError::SplitLeakage)
    );

    let mut synthetic_only = example("few-syn", "left-s", "right-s", Label::CopyingPositive);
    synthetic_only.synthetic = true;
    let dataset = ingest_ok(vec![synthetic_only]);
    assert_eq!(
        assign_result(&dataset, &policy("seed-few")),
        Err(DatasetError::SplitLeakage)
    );
}

#[test]
fn splitter_revalidates_directly_constructed_datasets_and_policy() {
    let base_examples = vec![
        example("direct-1", "left-d1", "right-d1", Label::CopyingPositive),
        example("direct-2", "right-d1", "left-d1", Label::CopyingPositive),
        example("direct-3", "left-d3", "right-d3", Label::UnrelatedNegative),
        example("direct-4", "left-d4", "right-d4", Label::UnrelatedNegative),
        example("direct-5", "left-d5", "right-d5", Label::UnrelatedNegative),
    ];
    let dataset = IngestedDataset {
        scope: authorization(),
        ontology_version: ONTOLOGY.to_owned(),
        examples: base_examples,
    };
    assert!(assign_result(&dataset, &policy("seed-direct")).is_ok());

    let mut conflicted = dataset.clone();
    conflicted.examples[1].label = Label::UnrelatedNegative;
    assert_eq!(
        assign_result(&conflicted, &policy("seed-direct")),
        Err(DatasetError::InvalidInput("conflicting_pair_labels"))
    );

    let mut missing_adjudication = dataset.clone();
    missing_adjudication.examples[0]
        .adjudication
        .rationale
        .clear();
    assert_eq!(
        assign_result(&missing_adjudication, &policy("seed-direct")),
        Err(DatasetError::InvalidInput("missing_rationale"))
    );

    let mut outside_scope = dataset.clone();
    outside_scope.examples[0].left_cohort_id = "cohort-not-covered".to_owned();
    assert_eq!(
        assign_result(&outside_scope, &policy("seed-direct")),
        Err(DatasetError::Unauthorized)
    );

    let mut missing_policy_version = policy("seed-direct");
    missing_policy_version.policy_version.clear();
    assert_eq!(
        assign_result(&dataset, &missing_policy_version),
        Err(DatasetError::InvalidInput("missing_policy_version"))
    );

    let mut missing_seed = policy("seed-direct");
    missing_seed.seed = " ".to_owned();
    assert_eq!(
        assign_result(&dataset, &missing_seed),
        Err(DatasetError::InvalidInput("missing_seed"))
    );
}

#[test]
fn split_plan_allocates_70_15_15_by_component_and_partitions_calibration() {
    let examples: Vec<LabeledExample> = (0..20)
        .map(|index| {
            example(
                &format!("plan-ex-{index:02}"),
                &format!("plan-left-{index:02}"),
                &format!("plan-right-{index:02}"),
                Label::CopyingPositive,
            )
        })
        .collect();
    let dataset = ingest_ok(examples);
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan(
            &dataset,
            &policy("seed-plan"),
            &BTreeMap::new(),
            &BTreeSet::new(),
        )
        .expect("20 eligible components should satisfy the new split policy");

    assert_eq!(plan.target_group_counts[&Split::Train], 14);
    assert_eq!(plan.target_group_counts[&Split::Calibration], 3);
    assert_eq!(plan.target_group_counts[&Split::Test], 3);
    assert_eq!(plan.actual_group_counts, plan.target_group_counts);
    assert_eq!(plan.result.exchange.examples.len(), 20);
    assert!(
        plan.group_count_deviations
            .values()
            .all(|deviation| *deviation == 0)
    );
    assert_eq!(plan.calibration_partition.len(), 3);
    assert_eq!(plan.calibration_fit_group_count, 2);
    assert_eq!(plan.calibration_check_group_count, 1);
    assert_eq!(plan.calibration_fit_example_count, 2);
    assert_eq!(plan.calibration_check_example_count, 1);
    assert_eq!(plan.calibration_fit_component_ids.len(), 2);
    assert_eq!(plan.calibration_check_component_ids.len(), 1);
    assert_eq!(
        plan.calibration_partition
            .values()
            .filter(|part| **part == CalibrationPart::Fit)
            .count(),
        2
    );
    assert_eq!(
        plan.calibration_partition
            .values()
            .filter(|part| **part == CalibrationPart::Check)
            .count(),
        1
    );
    assert!(
        plan.calibration_fit_component_ids
            .iter()
            .all(|id| !plan.calibration_check_component_ids.contains(id))
    );
    // Calibration partition applies only to calibration-split rows.
    for row in &plan.result.exchange.examples {
        assert_eq!(
            plan.calibration_partition.contains_key(&row.example_id),
            row.split == Split::Calibration
        );
    }
}

#[test]
fn split_plan_adds_exact_duplicate_content_hash_edges() {
    let examples: Vec<LabeledExample> = (0..6)
        .map(|index| {
            example(
                &format!("dup-plan-ex-{index}"),
                &format!("dup-plan-left-{index}"),
                &format!("dup-plan-right-{index}"),
                Label::SharedSourceNegative,
            )
        })
        .collect();
    let ids: Vec<String> = examples
        .iter()
        .map(|item| item.example_id.clone())
        .collect();
    let mut content_hashes = BTreeMap::new();
    for (index, id) in ids.iter().enumerate() {
        let digest = if index == 0 || index == 3 {
            format!("{:064x}", 77u8)
        } else {
            format!("{:064x}", 80 + index as u8)
        };
        content_hashes.insert(id.clone(), digest);
    }
    let dataset = ingest_ok(examples);
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan(
            &dataset,
            &policy("seed-content-hash"),
            &content_hashes,
            &BTreeSet::new(),
        )
        .expect("five connected components should be feasible");
    let by_id = splits_by_example(&plan.result);
    assert_eq!(by_id[&ids[0]], by_id[&ids[3]]);
    assert_eq!(plan.actual_group_counts.values().sum::<u64>(), 5);
}

#[test]
fn split_plan_forces_synthetic_to_train_and_held_out_to_test_and_rejects_conflicts() {
    let mut examples: Vec<LabeledExample> = (0..10)
        .map(|index| {
            example(
                &format!("forced-ex-{index}"),
                &format!("forced-left-{index}"),
                &format!("forced-right-{index}"),
                Label::UnrelatedNegative,
            )
        })
        .collect();
    examples[0].synthetic = true;
    let held_out = BTreeSet::from(["forced-ex-1".to_owned()]);
    let dataset = ingest_ok(examples.clone());
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_held_out_kind(
            &dataset,
            &policy("seed-forced"),
            &BTreeMap::new(),
            &held_out,
            Some(HeldOutUnitKind::Offering),
        )
        .expect("forced constraints should remain feasible");
    let by_id = splits_by_example(&plan.result);
    assert_eq!(by_id["forced-ex-0"], Split::Train);
    assert_eq!(by_id["forced-ex-1"], Split::Test);
    assert_eq!(plan.forced_constraints.synthetic_components_to_train, 1);
    assert_eq!(plan.forced_constraints.held_out_components_to_test, 1);
    assert_eq!(plan.held_out_unit_kind, Some(HeldOutUnitKind::Offering));
    assert_eq!(
        plan.held_out_example_ids,
        Some(vec!["forced-ex-1".to_owned()])
    );
    assert!(plan.actual_group_counts.values().all(|count| *count > 0));
    let explicit_input = HeldOutInput {
        unit_kind: HeldOutUnitKind::Offering,
        example_ids: held_out.clone(),
    };
    let explicit_plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_held_out_input(
            &dataset,
            &policy("seed-forced"),
            &BTreeMap::new(),
            &explicit_input,
        )
        .expect("explicit held-out input should plan");
    assert_eq!(explicit_plan, plan);
    let kind_without_held_out = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_held_out_kind(
            &dataset,
            &policy("seed-forced"),
            &BTreeMap::new(),
            &BTreeSet::new(),
            Some(HeldOutUnitKind::Time),
        );
    assert_eq!(
        kind_without_held_out.unwrap_err(),
        DatasetError::InvalidInput("held_out_kind_without_held_out_components")
    );

    let mut conflicting_examples = examples;
    conflicting_examples[0].synthetic = true;
    let dataset = ingest_ok(conflicting_examples);
    let conflict = DeterministicGroupedSplitter.assign_splits_with_plan(
        &dataset,
        &policy("seed-conflict"),
        &BTreeMap::new(),
        &BTreeSet::from(["forced-ex-0".to_owned()]),
    );
    assert_eq!(conflict, Err(DatasetError::SplitLeakage));
}

#[test]
fn shared_confirmed_annotation_group_joins_components() {
    let mut examples: Vec<LabeledExample> = (0..8)
        .map(|index| {
            example(
                &format!("group-join-ex-{index}"),
                &format!("group-join-left-{index}"),
                &format!("group-join-right-{index}"),
                Label::CopyingPositive,
            )
        })
        .collect();
    examples[0].adjudication.group_id = Some("shared-confirmed-group".to_owned());
    examples[4].adjudication.group_id = Some("shared-confirmed-group".to_owned());

    let dataset = ingest_ok(examples);
    let result = assign_ok(&dataset, "seed-group-join");
    let split_by_example = splits_by_example(&result);
    assert_eq!(
        split_by_example["group-join-ex-0"],
        split_by_example["group-join-ex-4"]
    );
    assert_eq!(
        result
            .metadata_for("group-join-ex-0")
            .unwrap()
            .component_id,
        result
            .metadata_for("group-join-ex-4")
            .unwrap()
            .component_id
    );
}

#[test]
fn unknown_held_out_example_ids_fail_closed() {
    let examples: Vec<LabeledExample> = (0..10)
        .map(|index| {
            example(
                &format!("held-out-ex-{index}"),
                &format!("held-out-left-{index}"),
                &format!("held-out-right-{index}"),
                Label::UnrelatedNegative,
            )
        })
        .collect();
    let dataset = ingest_ok(examples);
    let unknown = BTreeSet::from(["not-a-known-example".to_owned()]);
    assert_eq!(
        DeterministicGroupedSplitter.assign_splits_with_plan(
            &dataset,
            &policy("seed-unknown-held-out"),
            &BTreeMap::new(),
            &unknown,
        ),
        Err(DatasetError::InvalidInput("unknown_held_out_example_id"))
    );
    let explicit_input = HeldOutInput {
        unit_kind: HeldOutUnitKind::Time,
        example_ids: unknown,
    };
    assert_eq!(
        DeterministicGroupedSplitter.assign_splits_with_plan_and_held_out_input(
            &dataset,
            &policy("seed-unknown-held-out"),
            &BTreeMap::new(),
            &explicit_input,
        ),
        Err(DatasetError::InvalidInput("unknown_held_out_example_id"))
    );
}

#[test]
fn ingestion_rejects_hard_negative_class_on_positive_or_uncertain_examples() {
    for label in [Label::CopyingPositive, Label::Uncertain] {
        let mut record = example("hard-negative-guard", "guard-left", "guard-right", label);
        record.hard_negative = Some(HardNegativeClass::GeneratedCode);
        assert_eq!(
            ingest_result(vec![record]).unwrap_err(),
            DatasetError::InvalidInput("hard_negative_on_positive_or_uncertain")
        );
    }
    let mut negative = example(
        "hard-negative-valid",
        "negative-left",
        "negative-right",
        Label::SharedSourceNegative,
    );
    negative.hard_negative = Some(HardNegativeClass::GeneratedCode);
    assert!(ingest_result(vec![negative]).is_ok());
}
