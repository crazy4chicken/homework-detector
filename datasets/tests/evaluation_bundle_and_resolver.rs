use std::collections::BTreeMap;

use homework_datasets::{
    AccessDecision, Adjudication, AuthorizedContentResolver, ByteRange, CalibrationPart,
    CleanupObject, CleanupRecord, ContentAccessLogEntry, ContentManifest, ContentManifestEntry,
    ContentRequest, DatasetError, DatasetSplitExchange, DevelopmentFixture, EvaluationBundle,
    EvaluationReport, EvaluationReportStatus, EvaluationRunPlan, EvaluationRunRecord,
    EvaluationRunStatus, ExampleMetadata, ExampleStratum, ForcedConstraints, GenerationProvenance,
    HardNegativeClass, HeldOutUnitKind, InMemoryAuthorizedContentResolver, IngestionAuthorization,
    Label, LeakageUnit, LeakageUnitKind, LockedCustodyRecord, ReportValue, ResolvedContent, Side,
    Split, SplitExample, SplitProof, StoredContentFile, StoredExampleContent, SupportingSpan,
    is_safe_package_path,
};

const ONTOLOGY: &str = "homework-ontology/1";

fn hex_hash(seed: u8) -> String {
    format!("{seed:064x}")
}

fn authorization() -> IngestionAuthorization {
    IngestionAuthorization {
        authorization_id: "bundle-auth-1".to_owned(),
        policy_version: "authorization-policy/1".to_owned(),
        assignment_id: "bundle-assignment".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned(), "cohort-b".to_owned()],
        cross_cohort_authorized: false,
        authorized_by: "fixture-authorizer".to_owned(),
        authorized_on: "2026-12-21".to_owned(),
    }
}

/// Build a valid in-memory bundle fixture. It is never persisted or presented
/// as real data; it exists only to exercise relational validation.
fn valid_bundle() -> EvaluationBundle {
    let mut rows = Vec::new();
    let mut metadata = BTreeMap::new();
    let mut adjudications = BTreeMap::new();
    let mut strata = BTreeMap::new();
    let mut entries = Vec::new();

    let splits = [Split::Train, Split::Calibration, Split::Test];
    let labels = [
        Label::CopyingPositive,
        Label::SharedSourceNegative,
        Label::UnrelatedNegative,
    ];

    for index in 1..=3u8 {
        let example_id = format!("bundle-ex-{index}");
        let left_id = format!("bundle-left-{index}");
        let right_id = format!("bundle-right-{index}");
        let left_file = format!("bundle-file-left-{index}");
        let right_file = format!("bundle-file-right-{index}");
        let adjudication_id = format!("bundle-adj-{index}");
        let left_sha = hex_hash(10 + index);
        let right_sha = hex_hash(20 + index);
        let left_length = 100 + u64::from(index);
        let right_length = 200 + u64::from(index);
        let split = splits[usize::from(index - 1)];

        rows.push(SplitExample {
            example_id: example_id.clone(),
            left_id,
            right_id,
            label: labels[usize::from(index - 1)],
            split,
            source_group_id: format!("bundle-group-{index}"),
        });
        metadata.insert(
            example_id.clone(),
            ExampleMetadata {
                hard_negative_class: (index == 2)
                    .then_some(HardNegativeClass::StarterFileOrTemplate),
                synthetic: index == 1,
                adjudication_id: adjudication_id.clone(),
            },
        );
        adjudications.insert(
            adjudication_id.clone(),
            Adjudication {
                adjudication_id,
                adjudicator: "bundle-fixture-annotator".to_owned(),
                adjudicated_on: "2026-12-21".to_owned(),
                definition_version: ONTOLOGY.to_owned(),
                rationale: "Synthetic in-memory fixture used to validate bundle invariants."
                    .to_owned(),
                supporting_spans: vec![
                    SupportingSpan {
                        side: Side::Left,
                        file_id: left_file.clone(),
                        content_sha256: left_sha.clone(),
                        start_byte: 0,
                        end_byte: left_length,
                    },
                    SupportingSpan {
                        side: Side::Right,
                        file_id: right_file.clone(),
                        content_sha256: right_sha.clone(),
                        start_byte: 0,
                        end_byte: right_length,
                    },
                ],
                group_id: None,
            },
        );
        strata.insert(
            example_id.clone(),
            if index == 1 {
                ExampleStratum {
                    modality: Some("text".to_owned()),
                    language: Some("en".to_owned()),
                    length_regime: Some("short".to_owned()),
                    cohort_size_regime: Some("small".to_owned()),
                    group_size_regime: Some("pair".to_owned()),
                    assignment_family: Some("essay".to_owned()),
                }
            } else {
                ExampleStratum::default()
            },
        );
        entries.push(ContentManifestEntry {
            example_id: example_id.clone(),
            side: Side::Left,
            file_id: left_file,
            cohort_id: "cohort-a".to_owned(),
            content_sha256: left_sha,
            byte_length: left_length,
        });
        entries.push(ContentManifestEntry {
            example_id,
            side: Side::Right,
            file_id: right_file,
            cohort_id: "cohort-a".to_owned(),
            content_sha256: right_sha,
            byte_length: right_length,
        });
    }

    let mut counts_by_split = BTreeMap::new();
    counts_by_split.insert(Split::Train, 1);
    counts_by_split.insert(Split::Calibration, 1);
    counts_by_split.insert(Split::Test, 1);
    let mut unit_assignments = BTreeMap::new();
    unit_assignments.insert(
        Split::Train,
        vec![LeakageUnit {
            kind: LeakageUnitKind::Author,
            id: "bundle-unit-train".to_owned(),
        }],
    );
    unit_assignments.insert(
        Split::Calibration,
        vec![LeakageUnit {
            kind: LeakageUnitKind::Author,
            id: "bundle-unit-calibration".to_owned(),
        }],
    );
    unit_assignments.insert(
        Split::Test,
        vec![LeakageUnit {
            kind: LeakageUnitKind::Author,
            id: "bundle-unit-test".to_owned(),
        }],
    );

    let mut bundle = EvaluationBundle {
        bundle_id: "bundle-fixture-1".to_owned(),
        bundle_version: "1.0.0".to_owned(),
        authorization: authorization(),
        ontology_version: ONTOLOGY.to_owned(),
        policy_version: "grouped-split/1".to_owned(),
        seed: "bundle-seed-v1".to_owned(),
        exchange: DatasetSplitExchange { examples: rows },
        metadata,
        adjudications,
        strata,
        calibration_partition: BTreeMap::from([("bundle-ex-2".to_owned(), CalibrationPart::Fit)]),
        split_proof: SplitProof {
            policy_version: "grouped-split/1".to_owned(),
            seed: "bundle-seed-v1".to_owned(),
            ontology_version: ONTOLOGY.to_owned(),
            counts_by_split,
            unit_assignments,
            target_group_counts: BTreeMap::from([
                (Split::Train, 2),
                (Split::Calibration, 1),
                (Split::Test, 0),
            ]),
            actual_group_counts: BTreeMap::from([
                (Split::Train, 1),
                (Split::Calibration, 1),
                (Split::Test, 1),
            ]),
            target_example_counts: BTreeMap::from([
                (Split::Train, 2),
                (Split::Calibration, 1),
                (Split::Test, 0),
            ]),
            group_count_deviations: BTreeMap::from([
                (Split::Train, -1),
                (Split::Calibration, 0),
                (Split::Test, 1),
            ]),
            forced_constraints: ForcedConstraints::default(),
            calibration_fit_component_ids: vec!["bundle-group-2".to_owned()],
            calibration_check_component_ids: Vec::new(),
            calibration_fit_group_count: 1,
            calibration_check_group_count: 0,
            calibration_fit_example_count: 1,
            calibration_check_example_count: 0,
            blocked_or_unsupported_strata: Vec::new(),
            zero_crossing_verified: true,
            near_duplicate_edges_crossing_splits: 0,
            synthetic_train_only_verified: true,
            held_out_unit_kind: Some(HeldOutUnitKind::Time),
            exchange_sha256: hex_hash(201),
            metadata_sha256: hex_hash(202),
            adjudication_sha256: hex_hash(203),
            content_manifest_sha256: hex_hash(204),
            lock_id: "bundle-lock-1".to_owned(),
            locked_by: "custodian-b".to_owned(),
            locked_on: "2026-12-21".to_owned(),
            immutable_version: "bundle-fixture-1/1.0.0".to_owned(),
        },
        content_manifest: ContentManifest { entries },
    };
    let digests = bundle.compute_artifact_digests();
    bundle.split_proof.exchange_sha256 = digests.exchange_sha256;
    bundle.split_proof.metadata_sha256 = digests.metadata_sha256;
    bundle.split_proof.adjudication_sha256 = digests.adjudication_sha256;
    bundle.split_proof.content_manifest_sha256 = digests.content_manifest_sha256;
    bundle
}

fn valid_custody(bundle: &EvaluationBundle) -> LockedCustodyRecord {
    LockedCustodyRecord {
        lock_id: bundle.split_proof.lock_id.clone(),
        bundle_id: bundle.bundle_id.clone(),
        bundle_version: bundle.bundle_version.clone(),
        bundle_sha256: bundle.compute_bundle_sha256(),
        locked_on: bundle.split_proof.locked_on.clone(),
        locked_by: bundle.split_proof.locked_by.clone(),
        access_policy_version: "access-policy/1".to_owned(),
        retention_policy_version: "retention-policy/1".to_owned(),
        access_log_reference: "access-log://bundle-lock-1".to_owned(),
    }
}

fn assert_invalid(bundle: &EvaluationBundle, expected: DatasetError) {
    assert_eq!(bundle.validate(), Err(expected));
}

#[test]
fn valid_bundle_and_custody_pass_relational_validation() {
    let bundle = valid_bundle();
    assert_eq!(bundle.validate(), Ok(()));
    assert_eq!(bundle.split_proof.validate(), Ok(()));
    assert_eq!(bundle.verify_split_proof_hashes(), Ok(()));
    let bundle_hash = bundle.compute_bundle_sha256();
    assert_eq!(bundle_hash.len(), 64);
    assert!(bundle_hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let custody = valid_custody(&bundle);
    assert_eq!(custody.bundle_sha256, bundle_hash);
    assert_eq!(custody.validate(), Ok(()));
    assert_eq!(custody.validate_for_bundle(&bundle), Ok(()));
}

#[test]
fn unsupported_stratum_tags_are_explicit() {
    assert_eq!(
        ExampleStratum::default().unsupported_tags(),
        vec![
            "modality",
            "language",
            "length_regime",
            "cohort_size_regime",
            "group_size_regime",
            "assignment_family"
        ]
    );
    let partial = ExampleStratum {
        modality: Some("code".to_owned()),
        language: Some("en".to_owned()),
        ..ExampleStratum::default()
    };
    assert_eq!(
        partial.unsupported_tags(),
        vec![
            "length_regime",
            "cohort_size_regime",
            "group_size_regime",
            "assignment_family"
        ]
    );
}

#[test]
fn every_exchange_row_needs_exact_companion_metadata_and_strata() {
    let mut missing_metadata = valid_bundle();
    missing_metadata.metadata.remove("bundle-ex-1");
    assert_invalid(
        &missing_metadata,
        DatasetError::InvalidInput("missing_companion_metadata"),
    );

    let mut missing_strata = valid_bundle();
    missing_strata.strata.remove("bundle-ex-2");
    assert_invalid(
        &missing_strata,
        DatasetError::InvalidInput("strata_key_mismatch"),
    );

    let mut orphan_metadata = valid_bundle();
    orphan_metadata.metadata.insert(
        "orphan-example".to_owned(),
        ExampleMetadata {
            hard_negative_class: None,
            synthetic: false,
            adjudication_id: "bundle-adj-1".to_owned(),
        },
    );
    assert_invalid(
        &orphan_metadata,
        DatasetError::InvalidInput("metadata_key_mismatch"),
    );

    let mut orphan_strata = valid_bundle();
    orphan_strata
        .strata
        .insert("orphan-example".to_owned(), ExampleStratum::default());
    assert_invalid(
        &orphan_strata,
        DatasetError::InvalidInput("strata_key_mismatch"),
    );
}

#[test]
fn every_metadata_adjudication_must_resolve_and_gold_spans_must_verify() {
    let mut missing_adjudication = valid_bundle();
    missing_adjudication.adjudications.remove("bundle-adj-1");
    assert_invalid(
        &missing_adjudication,
        DatasetError::InvalidInput("missing_adjudication"),
    );

    let mut wrong_span_hash = valid_bundle();
    wrong_span_hash
        .adjudications
        .get_mut("bundle-adj-1")
        .expect("fixture adjudication")
        .supporting_spans[0]
        .content_sha256 = hex_hash(250);
    assert_invalid(
        &wrong_span_hash,
        DatasetError::InvalidInput("unresolved_gold_span"),
    );

    let mut out_of_bounds = valid_bundle();
    out_of_bounds
        .adjudications
        .get_mut("bundle-adj-1")
        .expect("fixture adjudication")
        .supporting_spans[0]
        .end_byte = 102;
    assert_invalid(
        &out_of_bounds,
        DatasetError::InvalidInput("gold_span_out_of_bounds"),
    );

    let mut wrong_ontology = valid_bundle();
    wrong_ontology
        .adjudications
        .get_mut("bundle-adj-1")
        .expect("fixture adjudication")
        .definition_version = "other-ontology/1".to_owned();
    assert_invalid(
        &wrong_ontology,
        DatasetError::InvalidInput("adjudication_ontology_version_mismatch"),
    );
}

#[test]
fn bundle_authorization_must_cover_cohorts_and_allow_cross_cohort_use() {
    let mut uncovered = valid_bundle();
    uncovered.content_manifest.entries[0].cohort_id = "cohort-not-authorized".to_owned();
    assert_invalid(&uncovered, DatasetError::Unauthorized);

    let mut cross_cohort = valid_bundle();
    for entry in &mut cross_cohort.content_manifest.entries {
        if entry.example_id == "bundle-ex-1" && entry.side == Side::Right {
            entry.cohort_id = "cohort-b".to_owned();
        }
    }
    assert_invalid(&cross_cohort, DatasetError::Unauthorized);

    cross_cohort.authorization.cross_cohort_authorized = true;
    assert_eq!(cross_cohort.validate(), Ok(()));

    let mut out_of_scope_cross = valid_bundle();
    out_of_scope_cross.authorization.cross_cohort_authorized = true;
    for entry in &mut out_of_scope_cross.content_manifest.entries {
        if entry.example_id == "bundle-ex-1" && entry.side == Side::Right {
            entry.cohort_id = "cohort-z".to_owned();
        }
    }
    assert_invalid(&out_of_scope_cross, DatasetError::Unauthorized);
}

#[test]
fn content_manifest_entries_are_required_unique_and_well_formed() {
    let mut missing_left_reference = valid_bundle();
    missing_left_reference
        .content_manifest
        .entries
        .retain(|entry| !(entry.example_id == "bundle-ex-1" && entry.side == Side::Left));
    assert_invalid(
        &missing_left_reference,
        DatasetError::InvalidInput("missing_content_reference"),
    );

    let mut duplicate = valid_bundle();
    duplicate
        .content_manifest
        .entries
        .push(duplicate.content_manifest.entries[0].clone());
    assert_invalid(
        &duplicate,
        DatasetError::InvalidInput("duplicate_content_reference"),
    );

    let mut invalid_hash = valid_bundle();
    invalid_hash.content_manifest.entries[0].content_sha256 = "not-a-sha256".to_owned();
    assert_invalid(
        &invalid_hash,
        DatasetError::InvalidInput("invalid_content_sha256"),
    );

    let mut orphan = valid_bundle();
    orphan.content_manifest.entries.push(ContentManifestEntry {
        example_id: "orphan-example".to_owned(),
        side: Side::Left,
        file_id: "orphan-file".to_owned(),
        cohort_id: "cohort-a".to_owned(),
        content_sha256: hex_hash(251),
        byte_length: 10,
    });
    assert_invalid(
        &orphan,
        DatasetError::InvalidInput("orphan_content_reference"),
    );
}

#[test]
fn bundle_rejects_split_leakage_and_synthetic_rows_outside_train() {
    let mut shared_source_group = valid_bundle();
    shared_source_group.exchange.examples[1].source_group_id = "bundle-group-1".to_owned();
    assert_invalid(&shared_source_group, DatasetError::SplitLeakage);

    let mut shared_submission = valid_bundle();
    shared_submission.exchange.examples[1].left_id =
        shared_submission.exchange.examples[0].left_id.clone();
    assert_invalid(&shared_submission, DatasetError::SplitLeakage);

    let mut synthetic_outside_train = valid_bundle();
    synthetic_outside_train
        .metadata
        .get_mut("bundle-ex-3")
        .expect("fixture metadata")
        .synthetic = true;
    assert_invalid(&synthetic_outside_train, DatasetError::SplitLeakage);
}

#[test]
fn split_proof_requires_zero_crossing_hashes_counts_and_version_agreement() {
    let mut wrong_policy = valid_bundle();
    wrong_policy.split_proof.policy_version = "other-policy/1".to_owned();
    assert_invalid(
        &wrong_policy,
        DatasetError::InvalidInput("split_proof_policy_version_mismatch"),
    );

    let mut wrong_seed = valid_bundle();
    wrong_seed.split_proof.seed = "other-seed".to_owned();
    assert_invalid(
        &wrong_seed,
        DatasetError::InvalidInput("split_proof_seed_mismatch"),
    );

    let mut wrong_ontology = valid_bundle();
    wrong_ontology.split_proof.ontology_version = "other-ontology/1".to_owned();
    assert_invalid(
        &wrong_ontology,
        DatasetError::InvalidInput("split_proof_ontology_version_mismatch"),
    );

    let mut wrong_count = valid_bundle();
    wrong_count
        .split_proof
        .counts_by_split
        .insert(Split::Test, 2);
    assert_invalid(
        &wrong_count,
        DatasetError::InvalidInput("split_proof_count_mismatch"),
    );

    let mut zero_crossing_false = valid_bundle();
    zero_crossing_false.split_proof.zero_crossing_verified = false;
    assert_invalid(
        &zero_crossing_false,
        DatasetError::InvalidInput("zero_crossing_not_verified"),
    );

    let mut crossing_edges = valid_bundle();
    crossing_edges
        .split_proof
        .near_duplicate_edges_crossing_splits = 1;
    assert_invalid(
        &crossing_edges,
        DatasetError::InvalidInput("near_duplicate_edges_cross_splits"),
    );

    let mut synthetic_not_verified = valid_bundle();
    synthetic_not_verified
        .split_proof
        .synthetic_train_only_verified = false;
    assert_invalid(
        &synthetic_not_verified,
        DatasetError::InvalidInput("synthetic_train_only_not_verified"),
    );

    let mut invalid_hash = valid_bundle();
    invalid_hash.split_proof.exchange_sha256 = "xyz".to_owned();
    assert_invalid(
        &invalid_hash,
        DatasetError::InvalidInput("invalid_exchange_sha256"),
    );

    let mut duplicate_unit = valid_bundle();
    let unit = duplicate_unit.split_proof.unit_assignments[&Split::Train][0].clone();
    duplicate_unit
        .split_proof
        .unit_assignments
        .get_mut(&Split::Test)
        .expect("fixture test units")
        .push(unit);
    assert_invalid(&duplicate_unit, DatasetError::SplitLeakage);
}

#[test]
fn custody_record_validates_and_binds_to_bundle_identity_and_lock() {
    let bundle = valid_bundle();
    let valid = valid_custody(&bundle);

    let mut bad_hash = valid.clone();
    bad_hash.bundle_sha256 = "not-a-digest".to_owned();
    assert_eq!(
        bad_hash.validate(),
        Err(DatasetError::InvalidInput("invalid_bundle_sha256"))
    );

    let mut missing_policy = valid.clone();
    missing_policy.access_policy_version.clear();
    assert_eq!(
        missing_policy.validate(),
        Err(DatasetError::InvalidInput("missing_access_policy_version"))
    );

    let mut wrong_bundle = valid.clone();
    wrong_bundle.bundle_id = "another-bundle".to_owned();
    assert_eq!(
        wrong_bundle.validate_for_bundle(&bundle),
        Err(DatasetError::InvalidInput("custody_bundle_mismatch"))
    );

    let mut wrong_lock = valid;
    wrong_lock.lock_id = "another-lock".to_owned();
    assert_eq!(
        wrong_lock.validate_for_bundle(&bundle),
        Err(DatasetError::InvalidInput("custody_lock_mismatch"))
    );
}

// Resolver tests use real SHA-256 vectors for their immutable bytes.
const SHA_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SHA_HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
const SHA_ALPHA: &str = "7665e7b94c02d23ed7338c3ae2c44ebf04e43370e61de907b34f36fb6a42b13b";

fn resolver_fixture() -> InMemoryAuthorizedContentResolver {
    let mut resolver = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: "res-example-1".to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        files: vec![
            StoredContentFile {
                side: Side::Left,
                file_id: "left-file".to_owned(),
                package_path: "content/left-file.txt".to_owned(),
                is_symlink: false,
                bytes: b"alpha beta gamma delta".to_vec(),
            },
            StoredContentFile {
                side: Side::Right,
                file_id: "right-file".to_owned(),
                package_path: "content/right-file.txt".to_owned(),
                is_symlink: false,
                bytes: b"hello".to_vec(),
            },
        ],
    }])
    .expect("valid resolver fixture");
    resolver
        .set_retention_context("2027-01-01", "2026-12-21")
        .expect("valid fixture retention context");
    resolver
}

fn full_request(side: Side, file_id: &str, expected_hash: &str) -> ContentRequest {
    ContentRequest {
        example_id: "res-example-1".to_owned(),
        side,
        file_id: file_id.to_owned(),
        expected_content_sha256: expected_hash.to_owned(),
        requested_range: None,
    }
}

#[test]
fn resolver_returns_verified_full_content_or_excerpt_without_logging_raw_content() {
    let mut resolver = resolver_fixture();
    let auth = authorization();

    let full = resolver
        .resolve(&auth, &full_request(Side::Left, "left-file", SHA_ALPHA))
        .expect("full content should resolve");
    assert_eq!(full.bytes, b"alpha beta gamma delta");
    assert_eq!(full.authorization_id, "bundle-auth-1");
    assert_eq!(full.example_id, "res-example-1");
    assert_eq!(full.side, Side::Left);
    assert_eq!(full.file_id, "left-file");
    assert_eq!(full.content_sha256, SHA_ALPHA);
    assert_eq!((full.start_byte, full.end_byte), (0, 22));

    let excerpt = resolver
        .resolve(
            &auth,
            &ContentRequest {
                example_id: "res-example-1".to_owned(),
                side: Side::Left,
                file_id: "left-file".to_owned(),
                expected_content_sha256: SHA_ALPHA.to_owned(),
                requested_range: Some(ByteRange {
                    start_byte: 6,
                    end_byte: 10,
                }),
            },
        )
        .expect("excerpt should resolve");
    assert_eq!(excerpt.bytes, b"beta");
    assert_eq!((excerpt.start_byte, excerpt.end_byte), (6, 10));
    assert_eq!(excerpt.content_sha256, SHA_ALPHA);

    let other_side = resolver
        .resolve(&auth, &full_request(Side::Right, "right-file", SHA_HELLO))
        .expect("right side content should resolve");
    assert_eq!(other_side.bytes, b"hello");

    let log = resolver.access_log();
    assert_eq!(log.len(), 3);
    assert!(
        log.iter().all(
            |entry| entry.decision == AccessDecision::Allowed && entry.reason_code == "allowed"
        )
    );
    assert_eq!(log[1].requested_range.unwrap().start_byte, 6);
    let logged = format!("{:?}", log);
    assert!(!logged.contains("alpha"));
    assert!(!logged.contains("beta"));
    assert!(!logged.contains("hello"));

    let resolved_debug = format!("{full:?}");
    assert!(!resolved_debug.contains("alpha"));
    assert!(resolved_debug.contains("redacted"));
}

#[test]
fn resolver_denies_unauthorized_scope_and_requires_explicit_cross_cohort_authorization() {
    let mut resolver = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: "cross-example".to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-b".to_owned(),
        files: vec![StoredContentFile {
            side: Side::Left,
            file_id: "left-file".to_owned(),
            package_path: "content/left-file.txt".to_owned(),
            is_symlink: false,
            bytes: b"abc".to_vec(),
        }],
    }])
    .expect("valid cross-cohort fixture");
    resolver
        .set_retention_context("2027-01-01", "2026-12-21")
        .expect("valid fixture retention context");

    let mut auth = authorization();
    auth.cohort_ids = vec!["cohort-a".to_owned(), "cohort-b".to_owned()];
    let request = ContentRequest {
        example_id: "cross-example".to_owned(),
        side: Side::Left,
        file_id: "left-file".to_owned(),
        expected_content_sha256: SHA_ABC.to_owned(),
        requested_range: None,
    };
    assert_eq!(
        resolver.resolve(&auth, &request).unwrap_err(),
        DatasetError::Unauthorized
    );
    assert_eq!(
        resolver.access_log().last().unwrap().decision,
        AccessDecision::Denied
    );
    assert_eq!(
        resolver.access_log().last().unwrap().reason_code,
        "unauthorized"
    );

    auth.cross_cohort_authorized = true;
    assert_eq!(
        resolver.resolve(&auth, &request).unwrap().bytes,
        b"abc".to_vec()
    );

    let mut out_of_scope = auth.clone();
    out_of_scope.cohort_ids = vec!["cohort-a".to_owned()];
    assert_eq!(
        resolver.resolve(&out_of_scope, &request).unwrap_err(),
        DatasetError::Unauthorized
    );
    assert_eq!(resolver.access_log().len(), 3);
    assert_eq!(
        resolver.access_log().last().unwrap().decision,
        AccessDecision::Denied
    );
}

#[test]
fn resolver_denies_bad_hash_unknown_refs_and_bad_ranges_with_pseudonymous_logs() {
    let mut resolver = resolver_fixture();
    let auth = authorization();
    let mut rejected: Vec<ContentAccessLogEntry> = Vec::new();

    let wrong_hash = full_request(Side::Left, "left-file", SHA_ABC);
    assert_eq!(
        resolver.resolve(&auth, &wrong_hash).unwrap_err(),
        DatasetError::InvalidInput("content_hash_mismatch")
    );

    let unknown_example = ContentRequest {
        example_id: "no-such-example".to_owned(),
        side: Side::Left,
        file_id: "left-file".to_owned(),
        expected_content_sha256: SHA_ALPHA.to_owned(),
        requested_range: None,
    };
    assert_eq!(
        resolver.resolve(&auth, &unknown_example).unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );

    let unknown_file = full_request(Side::Right, "left-file", SHA_ALPHA);
    assert_eq!(
        resolver.resolve(&auth, &unknown_file).unwrap_err(),
        DatasetError::InvalidInput("unknown_content_file")
    );

    let malformed_hash = full_request(Side::Left, "left-file", "not-a-digest");
    assert_eq!(
        resolver.resolve(&auth, &malformed_hash).unwrap_err(),
        DatasetError::InvalidInput("invalid_expected_content_sha256")
    );

    for range in [
        ByteRange {
            start_byte: 5,
            end_byte: 5,
        },
        ByteRange {
            start_byte: 9,
            end_byte: 3,
        },
        ByteRange {
            start_byte: 0,
            end_byte: 24,
        },
    ] {
        let request = ContentRequest {
            example_id: "res-example-1".to_owned(),
            side: Side::Left,
            file_id: "left-file".to_owned(),
            expected_content_sha256: SHA_ALPHA.to_owned(),
            requested_range: Some(range),
        };
        assert_eq!(
            resolver.resolve(&auth, &request).unwrap_err(),
            DatasetError::InvalidInput("invalid_requested_range")
        );
        rejected.push(resolver.access_log().last().unwrap().clone());
    }

    let log = resolver.access_log();
    assert_eq!(log.len(), 7);
    assert!(
        log.iter()
            .all(|entry| entry.decision == AccessDecision::Denied)
    );
    assert_eq!(log[0].reason_code, "content_hash_mismatch");
    assert_eq!(log[1].reason_code, "unknown_example");
    assert_eq!(log[2].reason_code, "unknown_content_file");
    assert_eq!(log[3].reason_code, "invalid_expected_content_sha256");
    assert!(
        rejected
            .iter()
            .all(|entry| entry.reason_code == "invalid_requested_range")
    );
    let rendered = format!("{log:?}");
    assert!(!rendered.contains("alpha"));
    assert!(!rendered.contains("hello"));

    // An empty requested range or out-of-bounds range never returns bytes.
    assert!(
        log.iter()
            .all(|entry| entry.decision == AccessDecision::Denied)
    );
}

#[test]
fn resolver_rejects_structural_duplicates_and_missing_identifiers() {
    let duplicate_example = InMemoryAuthorizedContentResolver::new(vec![
        StoredExampleContent {
            example_id: "dup".to_owned(),
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            files: vec![],
        },
        StoredExampleContent {
            example_id: "dup".to_owned(),
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            files: vec![],
        },
    ]);
    assert_eq!(
        duplicate_example.unwrap_err(),
        DatasetError::InvalidInput("duplicate_example_id")
    );

    let duplicate_file = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: "one".to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        files: vec![
            StoredContentFile {
                side: Side::Left,
                file_id: "same-file".to_owned(),
                package_path: "content/same-file-a.txt".to_owned(),
                is_symlink: false,
                bytes: b"abc".to_vec(),
            },
            StoredContentFile {
                side: Side::Left,
                file_id: "same-file".to_owned(),
                package_path: "content/same-file-b.txt".to_owned(),
                is_symlink: false,
                bytes: b"abc".to_vec(),
            },
        ],
    }]);
    assert_eq!(
        duplicate_file.unwrap_err(),
        DatasetError::InvalidInput("duplicate_content_reference")
    );

    let missing_id = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: String::new(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        files: vec![],
    }]);
    assert_eq!(
        missing_id.unwrap_err(),
        DatasetError::InvalidInput("missing_example_id")
    );
}

#[test]
fn resolved_content_debug_redaction_and_access_log_field_shape() {
    let mut resolver = resolver_fixture();
    let value: ResolvedContent = resolver
        .resolve(
            &authorization(),
            &full_request(Side::Left, "left-file", SHA_ALPHA),
        )
        .expect("fixture content");
    assert_eq!(value.bytes.len(), 22);
    let log_entry: &ContentAccessLogEntry = &resolver.access_log()[0];
    assert_eq!(log_entry.example_id, "res-example-1");
    assert_eq!(log_entry.authorization_id, "bundle-auth-1");
    assert_eq!(log_entry.expected_content_sha256, SHA_ALPHA);
    assert_eq!(log_entry.requested_range, None);
}

fn valid_run_plan() -> EvaluationRunPlan {
    EvaluationRunPlan {
        run_id: "bundle-run-1".to_owned(),
        bundle_id: "bundle-fixture-1".to_owned(),
        bundle_version: "1.0.0".to_owned(),
        bundle_sha256: hex_hash(240),
        pipeline_version: "pipeline/1".to_owned(),
        encoder_artifact_id: "encoder-fixture-1".to_owned(),
        encoder_artifact_sha256: hex_hash(241),
        tokenizer_revision: "tokenizer/1".to_owned(),
        normalization_version: "normalization/1".to_owned(),
        chunking_version: "chunking/1".to_owned(),
        scorer_version: "scorer/1".to_owned(),
        calibration_version: "calibration/1".to_owned(),
        threshold_policy_version: "threshold-policy/1".to_owned(),
        evaluator_version: "evaluator/1".to_owned(),
        evaluator_sha256: hex_hash(242),
        configuration: BTreeMap::from([("mode".to_owned(), "exhaustive".to_owned())]),
        seeds: BTreeMap::from([("global".to_owned(), "fixture-seed-1".to_owned())]),
        runtime_environment_summary: "offline unit-test fixture runtime".to_owned(),
    }
}

fn valid_run_record() -> EvaluationRunRecord {
    EvaluationRunRecord {
        immutable_run_id: "bundle-run-record-1".to_owned(),
        run_version: "1.0.0".to_owned(),
        plan: valid_run_plan(),
        status: EvaluationRunStatus::Completed,
        result_sha256: Some(hex_hash(243)),
        report_sha256: Some(hex_hash(244)),
        coverage_notes: Some("fixture coverage note".to_owned()),
        error_notes: None,
        rerun_reason: None,
        supersedes_run_record_id: None,
    }
}

#[test]
fn run_plan_pins_all_artifact_versions_and_binds_to_the_bundle() {
    let bundle = valid_bundle();
    let plan = valid_run_plan();
    assert_eq!(plan.validate(), Ok(()));
    assert_eq!(plan.validate_for_bundle(&bundle), Ok(()));

    let mut wrong_bundle = valid_run_plan();
    wrong_bundle.bundle_version = "2.0.0".to_owned();
    assert_eq!(
        wrong_bundle.validate_for_bundle(&bundle),
        Err(DatasetError::InvalidInput("run_plan_bundle_mismatch"))
    );

    let mut bad_encoder_hash = valid_run_plan();
    bad_encoder_hash.encoder_artifact_sha256 = "not-a-digest".to_owned();
    assert_eq!(
        bad_encoder_hash.validate(),
        Err(DatasetError::InvalidInput(
            "invalid_encoder_artifact_sha256"
        ))
    );

    let mut missing_tokenizer = valid_run_plan();
    missing_tokenizer.tokenizer_revision.clear();
    assert_eq!(
        missing_tokenizer.validate(),
        Err(DatasetError::InvalidInput("missing_tokenizer_revision"))
    );

    let mut bad_config_key = valid_run_plan();
    bad_config_key
        .configuration
        .insert(" ".to_owned(), "value".to_owned());
    assert_eq!(
        bad_config_key.validate(),
        Err(DatasetError::InvalidInput("missing_configuration_key"))
    );
}

#[test]
fn run_record_is_immutable_and_requires_result_hash_and_rerun_reason() {
    let record = valid_run_record();
    assert_eq!(record.validate(), Ok(()));

    let mut completed_without_result = valid_run_record();
    completed_without_result.result_sha256 = None;
    assert_eq!(
        completed_without_result.validate(),
        Err(DatasetError::InvalidInput(
            "completed_run_missing_result_sha256"
        ))
    );

    let mut failed = valid_run_record();
    failed.status = EvaluationRunStatus::Failed;
    failed.result_sha256 = None;
    failed.report_sha256 = None;
    failed.error_notes = Some("fixture failure note".to_owned());
    assert_eq!(failed.validate(), Ok(()));

    let mut bad_result_hash = valid_run_record();
    bad_result_hash.result_sha256 = Some("bad".to_owned());
    assert_eq!(
        bad_result_hash.validate(),
        Err(DatasetError::InvalidInput("invalid_result_sha256"))
    );

    let mut superseding_without_reason = valid_run_record();
    superseding_without_reason.immutable_run_id = "bundle-run-record-2".to_owned();
    superseding_without_reason.supersedes_run_record_id = Some("bundle-run-record-1".to_owned());
    assert_eq!(
        superseding_without_reason.validate(),
        Err(DatasetError::InvalidInput("missing_rerun_reason"))
    );
    superseding_without_reason.rerun_reason = Some("fixture correction rerun".to_owned());
    assert_eq!(superseding_without_reason.validate(), Ok(()));

    let mut missing_identity = valid_run_record();
    missing_identity.immutable_run_id.clear();
    assert_eq!(
        missing_identity.validate(),
        Err(DatasetError::InvalidInput("missing_immutable_run_id"))
    );
}

fn valid_provenance() -> GenerationProvenance {
    GenerationProvenance {
        generator_name: "homework-datasets/unit-test-generator/1".to_owned(),
        generator_source: "datasets/tests/evaluation_bundle_and_resolver.rs".to_owned(),
        generator_source_sha256: hex_hash(31),
        command: "cargo test --manifest-path datasets/Cargo.toml".to_owned(),
        deterministic: true,
        seed: Some("unit-test-fixed-seed".to_owned()),
        generated_on: "2026-12-21".to_owned(),
        method: "Synthetic in-memory fixture used only to test fixture validation.".to_owned(),
    }
}

fn valid_synthetic_fixture() -> DevelopmentFixture {
    let mut rows = Vec::new();
    let mut metadata = BTreeMap::new();
    for index in 1..=2u8 {
        let example_id = format!("fixture-ex-{index}");
        rows.push(SplitExample {
            example_id: example_id.clone(),
            left_id: format!("fixture-left-{index}"),
            right_id: format!("fixture-right-{index}"),
            label: if index == 1 {
                Label::CopyingPositive
            } else {
                Label::UnrelatedNegative
            },
            split: Split::Train,
            source_group_id: format!("fixture-group-{index}"),
        });
        metadata.insert(
            example_id,
            ExampleMetadata {
                hard_negative_class: None,
                synthetic: true,
                adjudication_id: format!("fixture-adj-{index}"),
            },
        );
    }
    DevelopmentFixture {
        fixture_id: "fixture-synthetic-unit-test".to_owned(),
        fixture_version: "1.0.0".to_owned(),
        ontology_version: ONTOLOGY.to_owned(),
        authorization: None,
        synthetic: true,
        generation_provenance: Some(valid_provenance()),
        content_hashes: BTreeMap::from([
            ("fixture-file-1".to_owned(), hex_hash(32)),
            ("fixture-file-2".to_owned(), hex_hash(33)),
        ]),
        exchange: DatasetSplitExchange { examples: rows },
        metadata,
    }
}

fn valid_real_fixture() -> DevelopmentFixture {
    let mut fixture = valid_synthetic_fixture();
    fixture.synthetic = false;
    fixture.authorization = Some(authorization());
    fixture.generation_provenance = None;
    for metadata in fixture.metadata.values_mut() {
        metadata.synthetic = false;
    }
    fixture
}

#[test]
fn development_fixture_requires_authorization_or_generation_provenance() {
    let synthetic = valid_synthetic_fixture();
    assert_eq!(synthetic.validate(), Ok(()));
    assert_eq!(
        synthetic.generation_provenance.as_ref().unwrap().validate(),
        Ok(())
    );

    let mut missing_provenance = valid_synthetic_fixture();
    missing_provenance.generation_provenance = None;
    assert_eq!(
        missing_provenance.validate(),
        Err(DatasetError::InvalidInput("missing_generation_provenance"))
    );

    let mut synthetic_with_authorization = valid_synthetic_fixture();
    synthetic_with_authorization.authorization = Some(authorization());
    assert_eq!(
        synthetic_with_authorization.validate(),
        Err(DatasetError::InvalidInput(
            "synthetic_fixture_has_authorization"
        ))
    );

    let real = valid_real_fixture();
    assert_eq!(real.validate(), Ok(()));
    let mut real_without_authorization = valid_real_fixture();
    real_without_authorization.authorization = None;
    assert_eq!(
        real_without_authorization.validate(),
        Err(DatasetError::InvalidInput(
            "real_fixture_missing_authorization"
        ))
    );

    let mut bad_provenance = valid_synthetic_fixture();
    bad_provenance
        .generation_provenance
        .as_mut()
        .unwrap()
        .generator_source_sha256 = "bad-hash".to_owned();
    assert_eq!(
        bad_provenance.validate(),
        Err(DatasetError::InvalidInput(
            "invalid_generator_source_sha256"
        ))
    );
}

#[test]
fn development_fixture_excludes_test_rows_and_keeps_synthetic_rows_in_train() {
    let mut locked_row = valid_real_fixture();
    locked_row.exchange.examples[0].split = Split::Test;
    assert_eq!(
        locked_row.validate(),
        Err(DatasetError::InvalidInput(
            "fixture_contains_locked_test_rows"
        ))
    );

    let mut synthetic_calibration = valid_synthetic_fixture();
    synthetic_calibration.exchange.examples[0].split = Split::Calibration;
    assert_eq!(
        synthetic_calibration.validate(),
        Err(DatasetError::InvalidInput(
            "synthetic_fixture_outside_train"
        ))
    );

    let mut synthetic_flag_cleared = valid_synthetic_fixture();
    synthetic_flag_cleared
        .metadata
        .get_mut("fixture-ex-1")
        .unwrap()
        .synthetic = false;
    assert_eq!(
        synthetic_flag_cleared.validate(),
        Err(DatasetError::InvalidInput(
            "synthetic_fixture_row_not_marked_synthetic"
        ))
    );

    let mut synthetic_row_in_calibration = valid_real_fixture();
    synthetic_row_in_calibration.exchange.examples[0].split = Split::Calibration;
    synthetic_row_in_calibration
        .metadata
        .get_mut("fixture-ex-1")
        .unwrap()
        .synthetic = true;
    assert_eq!(
        synthetic_row_in_calibration.validate(),
        Err(DatasetError::InvalidInput("synthetic_row_outside_train"))
    );
}

#[test]
fn development_fixture_validates_hashes_metadata_coverage_and_identity() {
    let mut bad_hash = valid_synthetic_fixture();
    bad_hash
        .content_hashes
        .insert("fixture-file-1".to_owned(), "bad".to_owned());
    assert_eq!(
        bad_hash.validate(),
        Err(DatasetError::InvalidInput("invalid_content_sha256"))
    );

    let mut no_hashes = valid_synthetic_fixture();
    no_hashes.content_hashes.clear();
    assert_eq!(
        no_hashes.validate(),
        Err(DatasetError::InvalidInput("missing_content_hashes"))
    );

    let mut missing_metadata = valid_synthetic_fixture();
    missing_metadata.metadata.remove("fixture-ex-1");
    assert_eq!(
        missing_metadata.validate(),
        Err(DatasetError::InvalidInput("missing_companion_metadata"))
    );

    let mut orphan_metadata = valid_synthetic_fixture();
    orphan_metadata.metadata.insert(
        "fixture-orphan".to_owned(),
        ExampleMetadata {
            hard_negative_class: None,
            synthetic: true,
            adjudication_id: "fixture-adj-orphan".to_owned(),
        },
    );
    assert_eq!(
        orphan_metadata.validate(),
        Err(DatasetError::InvalidInput("metadata_key_mismatch"))
    );

    let mut missing_id = valid_synthetic_fixture();
    missing_id.fixture_id.clear();
    assert_eq!(
        missing_id.validate(),
        Err(DatasetError::InvalidInput("missing_fixture_id"))
    );
}

fn cleanup_object(reference: &str, hash_seed: u8) -> CleanupObject {
    CleanupObject {
        object_reference: reference.to_owned(),
        object_sha256: hex_hash(hash_seed),
        operator: "custodian-b".to_owned(),
        date: "2026-12-21".to_owned(),
        verification_result: "verified".to_owned(),
    }
}

fn valid_cleanup_record() -> CleanupRecord {
    CleanupRecord {
        cleanup_id: "cleanup-fixture-1".to_owned(),
        affected_bundle_versions: vec!["bundle-fixture-1@1.0.0".to_owned()],
        affected_run_versions: vec!["bundle-run-record-1@1.0.0".to_owned()],
        affected_report_versions: vec!["report-fixture-1@1.0.0".to_owned()],
        removed: vec![cleanup_object("working-copy-1", 41)],
        invalidated: vec![cleanup_object("cache-1", 42)],
        retained: vec![cleanup_object("custody-record-1", 43)],
    }
}

#[test]
fn cleanup_record_lists_removed_invalidated_and_retained_objects_with_audit_fields() {
    let record = valid_cleanup_record();
    assert_eq!(record.validate(), Ok(()));
    assert_eq!(record.removed[0].validate(), Ok(()));

    let mut bad_hash = valid_cleanup_record();
    bad_hash.removed[0].object_sha256 = "bad".to_owned();
    assert_eq!(
        bad_hash.validate(),
        Err(DatasetError::InvalidInput("invalid_cleanup_object_sha256"))
    );

    let mut duplicate = valid_cleanup_record();
    duplicate.retained[0].object_reference = "working-copy-1".to_owned();
    assert_eq!(
        duplicate.validate(),
        Err(DatasetError::InvalidInput("duplicate_cleanup_object"))
    );

    let mut missing_operator = valid_cleanup_record();
    missing_operator.invalidated[0].operator.clear();
    assert_eq!(
        missing_operator.validate(),
        Err(DatasetError::InvalidInput("missing_cleanup_operator"))
    );

    let mut missing_verification = valid_cleanup_record();
    missing_verification.retained[0].verification_result.clear();
    assert_eq!(
        missing_verification.validate(),
        Err(DatasetError::InvalidInput(
            "missing_cleanup_verification_result"
        ))
    );
}

#[test]
fn cleanup_record_requires_identity_affected_versions_and_at_least_one_object() {
    let mut missing_id = valid_cleanup_record();
    missing_id.cleanup_id.clear();
    assert_eq!(
        missing_id.validate(),
        Err(DatasetError::InvalidInput("missing_cleanup_id"))
    );

    let mut no_versions = valid_cleanup_record();
    no_versions.affected_bundle_versions.clear();
    no_versions.affected_run_versions.clear();
    no_versions.affected_report_versions.clear();
    assert_eq!(
        no_versions.validate(),
        Err(DatasetError::InvalidInput(
            "missing_affected_version_reference"
        ))
    );

    let mut blank_version = valid_cleanup_record();
    blank_version.affected_report_versions = vec![" ".to_owned()];
    assert_eq!(
        blank_version.validate(),
        Err(DatasetError::InvalidInput(
            "empty_affected_version_reference"
        ))
    );

    let mut no_objects = valid_cleanup_record();
    no_objects.removed.clear();
    no_objects.invalidated.clear();
    no_objects.retained.clear();
    assert_eq!(
        no_objects.validate(),
        Err(DatasetError::InvalidInput("empty_cleanup_record"))
    );
}

#[test]
fn canonical_digests_are_order_independent_and_cover_every_ledger() {
    let bundle = valid_bundle();
    let expected = bundle.compute_artifact_digests();
    for digest in [
        &expected.exchange_sha256,
        &expected.metadata_sha256,
        &expected.adjudication_sha256,
        &expected.content_manifest_sha256,
    ] {
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
    assert_eq!(bundle.verify_split_proof_hashes(), Ok(()));

    let mut reordered = valid_bundle();
    reordered.exchange.examples.reverse();
    reordered.content_manifest.entries.reverse();
    assert_eq!(reordered.compute_artifact_digests(), expected);
    assert_eq!(
        reordered.compute_bundle_sha256(),
        bundle.compute_bundle_sha256()
    );
    assert_eq!(reordered.validate(), Ok(()));
    assert_eq!(reordered.verify_split_proof_hashes(), Ok(()));
}

#[test]
fn custody_bundle_hash_detects_changes_outside_split_proof_digests() {
    let bundle = valid_bundle();
    let mut custody = valid_custody(&bundle);
    assert_eq!(custody.validate_for_bundle(&bundle), Ok(()));

    let mut changed_strata = bundle.clone();
    changed_strata
        .strata
        .get_mut("bundle-ex-1")
        .unwrap()
        .modality = Some("code".to_owned());
    assert_eq!(changed_strata.validate(), Ok(()));
    assert_eq!(changed_strata.verify_split_proof_hashes(), Ok(()));
    assert_ne!(
        changed_strata.compute_bundle_sha256(),
        bundle.compute_bundle_sha256()
    );
    assert_eq!(
        custody.validate_for_bundle(&changed_strata),
        Err(DatasetError::InvalidInput("bundle_sha256_mismatch"))
    );

    custody.bundle_sha256 = changed_strata.compute_bundle_sha256();
    assert_eq!(custody.validate_for_bundle(&changed_strata), Ok(()));

    let mut changed_immutable_version = bundle.clone();
    changed_immutable_version.split_proof.immutable_version = "bundle-fixture-1/1.0.1".to_owned();
    assert_eq!(changed_immutable_version.validate(), Ok(()));
    assert_eq!(
        changed_immutable_version.verify_split_proof_hashes(),
        Ok(())
    );
    assert_eq!(
        valid_custody(&bundle).validate_for_bundle(&changed_immutable_version),
        Err(DatasetError::InvalidInput("bundle_sha256_mismatch"))
    );
}

#[test]
fn split_proof_hashes_detect_changes_to_each_artifact() {
    let mut changed_exchange = valid_bundle();
    changed_exchange.exchange.examples[0]
        .left_id
        .push_str("-tampered");
    assert_eq!(changed_exchange.validate(), Ok(()));
    assert_eq!(
        changed_exchange.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput("exchange_sha256_mismatch"))
    );

    let mut changed_metadata = valid_bundle();
    changed_metadata
        .metadata
        .get_mut("bundle-ex-1")
        .unwrap()
        .hard_negative_class = Some(HardNegativeClass::GeneratedCode);
    assert_eq!(changed_metadata.validate(), Ok(()));
    assert_eq!(
        changed_metadata.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput("metadata_sha256_mismatch"))
    );

    let mut changed_adjudication = valid_bundle();
    changed_adjudication
        .adjudications
        .get_mut("bundle-adj-1")
        .unwrap()
        .rationale
        .push_str(" tampered");
    assert_eq!(changed_adjudication.validate(), Ok(()));
    assert_eq!(
        changed_adjudication.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput("adjudication_sha256_mismatch"))
    );

    let mut changed_manifest = valid_bundle();
    changed_manifest.content_manifest.entries[0].byte_length += 1;
    assert_eq!(changed_manifest.validate(), Ok(()));
    assert_eq!(
        changed_manifest.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput(
            "content_manifest_sha256_mismatch"
        ))
    );
}

#[test]
fn canonical_digests_reproduce_after_rehashing_and_escape_control_characters() {
    let mut escaped = valid_bundle();
    escaped
        .adjudications
        .get_mut("bundle-adj-1")
        .unwrap()
        .rationale = "quote\" slash\\ newline\ntab\tcontrol\u{0001} 中文".to_owned();
    let first = escaped.compute_artifact_digests();
    let second = escaped.compute_artifact_digests();
    assert_eq!(first, second);
    assert_ne!(
        first.adjudication_sha256,
        valid_bundle()
            .compute_artifact_digests()
            .adjudication_sha256
    );

    escaped.split_proof.exchange_sha256 = first.exchange_sha256.clone();
    escaped.split_proof.metadata_sha256 = first.metadata_sha256.clone();
    escaped.split_proof.adjudication_sha256 = first.adjudication_sha256.clone();
    escaped.split_proof.content_manifest_sha256 = first.content_manifest_sha256.clone();
    assert_eq!(escaped.verify_split_proof_hashes(), Ok(()));
}

#[test]
fn seal_recomputes_split_proof_artifact_digests_and_validates() {
    let mut draft = valid_bundle();
    draft.split_proof.exchange_sha256.clear();
    draft.split_proof.metadata_sha256.clear();
    draft.split_proof.adjudication_sha256.clear();
    draft.split_proof.content_manifest_sha256.clear();
    assert_eq!(
        draft.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput("invalid_exchange_sha256"))
    );

    let sealed = draft.seal().expect("valid bundle should seal");
    let expected = sealed.compute_artifact_digests();
    assert_eq!(sealed.split_proof.exchange_sha256, expected.exchange_sha256);
    assert_eq!(sealed.split_proof.metadata_sha256, expected.metadata_sha256);
    assert_eq!(
        sealed.split_proof.adjudication_sha256,
        expected.adjudication_sha256
    );
    assert_eq!(
        sealed.split_proof.content_manifest_sha256,
        expected.content_manifest_sha256
    );
    assert_eq!(sealed.verify_split_proof_hashes(), Ok(()));
    assert_eq!(sealed.validate(), Ok(()));
}

#[test]
fn seal_handles_changed_content_but_still_rejects_invalid_bundle_fields() {
    let original = valid_bundle();
    let old_digests = original.compute_artifact_digests();
    let old_bundle_hash = original.compute_bundle_sha256();

    let mut changed = original.clone();
    changed.bundle_version = "1.0.1".to_owned();
    changed.split_proof.immutable_version = "bundle-fixture-1/1.0.1".to_owned();
    changed
        .adjudications
        .get_mut("bundle-adj-1")
        .unwrap()
        .rationale
        .push_str(" revised");
    assert_eq!(
        changed.verify_split_proof_hashes(),
        Err(DatasetError::InvalidInput("adjudication_sha256_mismatch"))
    );

    let resealed = changed.seal().expect("changed bundle should reseal");
    assert_eq!(resealed.verify_split_proof_hashes(), Ok(()));
    assert_ne!(
        resealed.compute_artifact_digests().adjudication_sha256,
        old_digests.adjudication_sha256
    );
    assert_ne!(resealed.compute_bundle_sha256(), old_bundle_hash);
    assert_eq!(
        valid_custody(&original).validate_for_bundle(&resealed),
        Err(DatasetError::InvalidInput("custody_bundle_mismatch"))
    );

    let mut invalid = valid_bundle();
    invalid.split_proof.counts_by_split.insert(Split::Test, 9);
    assert_eq!(
        invalid.seal().unwrap_err(),
        DatasetError::InvalidInput("split_proof_count_mismatch")
    );
}

#[test]
fn custody_for_bundle_fills_identity_version_and_canonical_hash() {
    let bundle = valid_bundle();
    let built = LockedCustodyRecord::for_bundle(
        &bundle,
        "bundle-lock-1",
        "custodian-b",
        "2026-12-21",
        "access-policy/1",
        "retention-policy/1",
        "access-log://bundle-lock-1",
    )
    .expect("valid bundle should bind a custody record");
    assert_eq!(built, valid_custody(&bundle));
    assert_eq!(built.bundle_sha256, bundle.compute_bundle_sha256());
    assert_eq!(built.validate_for_bundle(&bundle), Ok(()));

    assert_eq!(
        LockedCustodyRecord::for_bundle(
            &bundle,
            "wrong-lock",
            "custodian-b",
            "2026-12-21",
            "access-policy/1",
            "retention-policy/1",
            "access-log://wrong-lock",
        ),
        Err(DatasetError::InvalidInput("custody_lock_mismatch"))
    );

    let mut tampered = valid_bundle();
    tampered
        .adjudications
        .get_mut("bundle-adj-1")
        .unwrap()
        .rationale
        .push_str(" tampered");
    assert_eq!(
        LockedCustodyRecord::for_bundle(
            &tampered,
            "bundle-lock-1",
            "custodian-b",
            "2026-12-21",
            "access-policy/1",
            "retention-policy/1",
            "access-log://bundle-lock-1",
        ),
        Err(DatasetError::InvalidInput("adjudication_sha256_mismatch"))
    );
}

#[test]
fn resolver_rejects_unsafe_package_paths_and_symlinks_at_construction() {
    assert!(is_safe_package_path("content/left-file.txt"));
    assert!(is_safe_package_path("manifest.json"));
    for path in [
        "/abs/file.txt",
        "../escape.txt",
        "a/../b.txt",
        "C:/temp/x.txt",
        "a//b.txt",
        "./x.txt",
        "a\\b.txt",
    ] {
        assert!(!is_safe_package_path(path), "{path}");
        let result = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
            example_id: "path-example".to_owned(),
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            files: vec![StoredContentFile {
                side: Side::Left,
                file_id: "path-file".to_owned(),
                package_path: path.to_owned(),
                is_symlink: false,
                bytes: b"abc".to_vec(),
            }],
        }]);
        assert_eq!(
            result.unwrap_err(),
            DatasetError::InvalidInput("unsafe_package_path"),
            "{path}"
        );
    }

    let symlink = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: "path-example".to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        files: vec![StoredContentFile {
            side: Side::Left,
            file_id: "path-file".to_owned(),
            package_path: "content/link.txt".to_owned(),
            is_symlink: true,
            bytes: b"abc".to_vec(),
        }],
    }]);
    assert_eq!(
        symlink.unwrap_err(),
        DatasetError::InvalidInput("symlink_escape")
    );
}

#[test]
fn resolver_denies_non_utf8_content_and_honors_revocation() {
    let mut resolver = InMemoryAuthorizedContentResolver::new(vec![StoredExampleContent {
        example_id: "non-utf8-example".to_owned(),
        left_cohort_id: "cohort-a".to_owned(),
        right_cohort_id: "cohort-a".to_owned(),
        files: vec![StoredContentFile {
            side: Side::Left,
            file_id: "bad-file".to_owned(),
            package_path: "content/bad.txt".to_owned(),
            is_symlink: false,
            bytes: vec![0xff, 0xfe],
        }],
    }])
    .expect("structurally valid resolver fixture");
    resolver
        .set_retention_context("2027-01-01", "2026-12-21")
        .expect("valid fixture retention context");
    let non_utf8_request = ContentRequest {
        example_id: "non-utf8-example".to_owned(),
        side: Side::Left,
        file_id: "bad-file".to_owned(),
        expected_content_sha256: "b3d510ef04275ca8e698e5b3cbb0ece3949ef9252f0cdc839e9ee347409a2209"
            .to_owned(),
        requested_range: None,
    };
    assert_eq!(
        resolver
            .resolve(&authorization(), &non_utf8_request)
            .unwrap_err(),
        DatasetError::InvalidInput("non_utf8_content")
    );
    assert_eq!(
        resolver.access_log().last().unwrap().reason_code,
        "non_utf8_content"
    );

    let mut valid = resolver_fixture();
    let request = full_request(Side::Left, "left-file", SHA_ALPHA);
    assert!(valid.resolve(&authorization(), &request).is_ok());
    valid.revoke_example("res-example-1");
    assert_eq!(
        valid.resolve(&authorization(), &request).unwrap_err(),
        DatasetError::InvalidInput("access_revoked")
    );
    let last = valid.access_log().last().unwrap();
    assert_eq!(last.decision, AccessDecision::Denied);
    assert_eq!(last.reason_code, "access_revoked");
    assert_eq!(valid.access_log().len(), 2);
}

#[test]
fn resolver_fails_closed_without_or_after_retention_expiry() {
    let mut resolver = InMemoryAuthorizedContentResolver::new(Vec::new()).expect("empty resolver");
    let request = full_request(Side::Left, "left-file", SHA_ALPHA);
    assert_eq!(
        resolver.resolve(&authorization(), &request).unwrap_err(),
        DatasetError::InvalidInput("retention_not_approved")
    );
    resolver
        .set_retention_context("2027-01-01", "2027-01-01")
        .expect("valid expiry date");
    assert_eq!(
        resolver.resolve(&authorization(), &request).unwrap_err(),
        DatasetError::InvalidInput("retention_expired")
    );
    assert_eq!(
        resolver
            .set_retention_context("2027-02-30", "2026-12-21")
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_retention_expiry")
    );
    assert_eq!(
        resolver
            .set_retention_context("2027-01-01", "not-a-date")
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_as_of_date")
    );
}

#[test]
fn evaluation_report_binds_to_the_sealed_bundle_identity_and_digest() {
    let bundle = valid_bundle();
    let empty = || ReportValue::Object(BTreeMap::new());
    let report = EvaluationReport {
        report_id: "report-fixture-1".to_owned(),
        report_version: "1.0.0".to_owned(),
        status: EvaluationReportStatus::Draft,
        bundle_id: bundle.bundle_id.clone(),
        bundle_version: bundle.bundle_version.clone(),
        bundle_sha256: bundle.compute_bundle_sha256(),
        run_record_ids: vec!["bundle-run-record-1".to_owned()],
        artifact_versions: BTreeMap::from([("evaluator".to_owned(), "evaluator/1".to_owned())]),
        evaluator_version: "evaluator/1".to_owned(),
        split: "locked_test".to_owned(),
        dataset: empty(),
        label_definitions: [
            "copying_positive",
            "shared_source_negative",
            "permitted_collaboration_negative",
            "unrelated_negative",
            "uncertain",
        ]
        .into_iter()
        .map(|label| (label.to_owned(), "synthetic definition".to_owned()))
        .collect(),
        split_provenance: empty(),
        metrics: empty(),
        slices: empty(),
        hard_negative_fpr: empty(),
        calibration: empty(),
        evidence: empty(),
        groups: empty(),
        coverage: empty(),
        synthetic_accounting: empty(),
        ablations: empty(),
        ablation_matrix_missing: Vec::new(),
        compute_cost: empty(),
        provenance: BTreeMap::from([("plan".to_owned(), "run-plan-1".to_owned())]),
        exclusions: BTreeMap::new(),
        limitations: vec!["synthetic fixture only".to_owned()],
        reproducibility_manifest: BTreeMap::from([("workspace".to_owned(), "w1".to_owned())]),
        cleanup_record_reference: None,
        public_summary_zh: "合成开发报告".to_owned(),
    };
    assert_eq!(report.validate_for_bundle(&bundle), Ok(()));

    let mut wrong_version = report.clone();
    wrong_version.bundle_version = "9.9.9".to_owned();
    assert_eq!(
        wrong_version.validate_for_bundle(&bundle),
        Err(DatasetError::InvalidInput("report_bundle_mismatch"))
    );
    let mut run = valid_run_record();
    run.plan.bundle_id = report.bundle_id.clone();
    run.plan.bundle_version = report.bundle_version.clone();
    run.plan.bundle_sha256 = report.bundle_sha256.clone();
    run.plan.evaluator_version = report.evaluator_version.clone();
    assert_eq!(report.validate_for_run_record(&run), Ok(()));
    let mut wrong_run = run;
    wrong_run.plan.evaluator_version = "other-evaluator/1".to_owned();
    assert_eq!(
        report.validate_for_run_record(&wrong_run),
        Err(DatasetError::InvalidInput("report_evaluator_mismatch"))
    );
    let cleanup = valid_cleanup_record();
    assert_eq!(report.validate_cleanup_reference(&cleanup), Ok(()));
    let mut final_report = report.clone();
    final_report.status = EvaluationReportStatus::Final;
    final_report.cleanup_record_reference = Some("cleanup-fixture-1".to_owned());
    assert_eq!(final_report.validate_cleanup_reference(&cleanup), Ok(()));
    let mut wrong_cleanup = cleanup.clone();
    wrong_cleanup.cleanup_id = "cleanup-other".to_owned();
    assert_eq!(
        final_report.validate_cleanup_reference(&wrong_cleanup),
        Err(DatasetError::InvalidInput("cleanup_reference_mismatch"))
    );
    let mut uncovered = cleanup;
    uncovered.affected_report_versions.clear();
    assert_eq!(
        final_report.validate_cleanup_reference(&uncovered),
        Err(DatasetError::InvalidInput(
            "report_missing_from_cleanup_record"
        ))
    );
    let mut wrong_hash = report;
    wrong_hash.bundle_sha256 = hex_hash(9);
    assert_eq!(
        wrong_hash.validate_for_bundle(&bundle),
        Err(DatasetError::InvalidInput("report_bundle_sha256_mismatch"))
    );
}
