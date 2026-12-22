use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use homework_datasets::{
    CalibrationPart, ConflictResolutionRecord, ContentManifest, ContentManifestEntry, DatasetError,
    DatasetScope, DatasetSplitExchange, ExampleStratum, HardNegativeClass, Label,
    MAX_DECODED_BYTES_PER_FILE, PackageAnnotationRecord, PackageCompanionRecord,
    PackageDigestManifest, PackageFileReference, PackageKind, PackageManifest, PackageSubmission,
    Side, Split, SplitExample, SplitProof, SupportingSpan, annotations_to_json_string,
    build_development_subset_files, build_full_package_files, companion_metadata_to_json_string,
    decode_annotations_json, decode_companion_metadata_json, decode_content_manifest_json,
    decode_exchange_json, decode_full_package_files, decode_package_files, decode_package_manifest,
    decode_split_proof_json, read_package_files, validate_annotations_and_companion,
    validate_conflict_resolutions, validate_content_manifest, verify_package_digests,
    write_package_files,
};

const SHA_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SHA_HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
const SHA_NON_UTF8: &str = "b3d510ef04275ca8e698e5b3cbb0ece3949ef9252f0cdc839e9ee347409a2209";

fn authorization() -> DatasetScope {
    DatasetScope {
        scope_id: "package-auth-1".to_owned(),
        assignment_id: "assignment-1".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned()],
        cross_cohort_authorized: false,
    }
}

fn file_reference() -> PackageFileReference {
    PackageFileReference {
        file_id: "file-1".to_owned(),
        path: "content/sample.txt".to_owned(),
        media_type: "text".to_owned(),
        encoding: "utf-8".to_owned(),
        byte_length: 3,
        content_sha256: SHA_ABC.to_owned(),
    }
}

fn valid_manifest() -> PackageManifest {
    PackageManifest {
        package_id: "package-fixture-1".to_owned(),
        package_version: "1.0.0".to_owned(),
        schema_version: "1".to_owned(),
        package_kind: PackageKind::Full,
        ontology_version: "homework-ontology/1".to_owned(),
        scope: authorization(),
        submissions: vec![PackageSubmission {
            submission_id: "submission-1".to_owned(),
            author_key: Some("author-key-1".to_owned()),
            cohort_id: "cohort-a".to_owned(),
            assignment_id: "assignment-1".to_owned(),
            files: vec![file_reference()],
        }],
    }
}

#[test]
fn valid_manifest_and_contents_pass_standalone_validation() {
    let manifest = valid_manifest();
    let summary = manifest.validate().expect("valid package manifest");
    assert_eq!(summary.submission_count, 1);
    assert_eq!(summary.file_count, 1);
    assert_eq!(summary.total_decoded_bytes, 3);
    assert!(summary.oversized_file_ids.is_empty());
    assert_eq!(
        manifest.submissions[0].files[0].validate_bytes(b"abc"),
        Ok(())
    );

    let contents = BTreeMap::from([("content/sample.txt".to_owned(), b"abc".to_vec())]);
    assert_eq!(manifest.validate_contents(&contents), Ok(summary));
}

#[test]
fn manifest_requires_shared_schema_version() {
    let mut wrong_schema = valid_manifest();
    wrong_schema.schema_version = "datasets-package/1".to_owned();
    assert_eq!(
        wrong_schema.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_package_schema_version")
    );

    let mut reserved_path = valid_manifest();
    reserved_path.submissions[0].files[0].path = "manifest.json".to_owned();
    assert_eq!(
        reserved_path.validate().unwrap_err(),
        DatasetError::InvalidInput("reserved_package_artifact_path")
    );

    let mut duplicate_file = valid_manifest();
    let mut second = file_reference();
    second.path = "content/second.txt".to_owned();
    duplicate_file.submissions[0].files.push(second);
    assert_eq!(
        duplicate_file.validate().unwrap_err(),
        DatasetError::InvalidInput("duplicate_file_id")
    );
}

#[test]
fn manifest_rejects_unsafe_paths_encoding_media_and_uppercase_hash() {
    for path in ["../escape.txt", "/absolute.txt", "a\\b.txt", "a//b.txt"] {
        let mut manifest = valid_manifest();
        manifest.submissions[0].files[0].path = path.to_owned();
        assert_eq!(
            manifest.validate().unwrap_err(),
            DatasetError::InvalidInput("unsafe_package_path"),
            "{path}"
        );
    }
    let mut wrong_media = valid_manifest();
    wrong_media.submissions[0].files[0].media_type = "pdf".to_owned();
    assert_eq!(
        wrong_media.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_media_type")
    );
    let mut wrong_encoding = valid_manifest();
    wrong_encoding.submissions[0].files[0].encoding = "latin-1".to_owned();
    assert_eq!(
        wrong_encoding.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_encoding")
    );
    let mut uppercase_hash = valid_manifest();
    uppercase_hash.submissions[0].files[0].content_sha256 = SHA_ABC.to_uppercase();
    assert_eq!(
        uppercase_hash.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_content_sha256")
    );
}

#[test]
fn content_validation_checks_length_utf8_and_hash() {
    let file = file_reference();
    assert_eq!(
        file.validate_bytes(b"abcd").unwrap_err(),
        DatasetError::InvalidInput("byte_length_mismatch")
    );
    let non_utf8 = PackageFileReference {
        file_id: "binary-file".to_owned(),
        path: "content/binary.txt".to_owned(),
        media_type: "text".to_owned(),
        encoding: "utf-8".to_owned(),
        byte_length: 2,
        content_sha256: SHA_NON_UTF8.to_owned(),
    };
    assert_eq!(
        non_utf8.validate_bytes(&[0xff, 0xfe]).unwrap_err(),
        DatasetError::InvalidInput("non_utf8_content")
    );
    let mut bad_hash = file.clone();
    bad_hash.content_sha256 = SHA_HELLO.to_owned();
    assert_eq!(
        bad_hash.validate_bytes(b"abc").unwrap_err(),
        DatasetError::InvalidInput("content_hash_mismatch")
    );

    let manifest = valid_manifest();
    let missing = BTreeMap::new();
    assert_eq!(
        manifest.validate_contents(&missing).unwrap_err(),
        DatasetError::InvalidInput("missing_package_file")
    );
    let unexpected = BTreeMap::from([
        ("content/sample.txt".to_owned(), b"abc".to_vec()),
        ("content/extra.txt".to_owned(), b"abc".to_vec()),
    ]);
    assert_eq!(
        manifest.validate_contents(&unexpected).unwrap_err(),
        DatasetError::InvalidInput("unexpected_package_file")
    );
}

#[test]
fn manifest_enforces_submission_per_file_and_aggregate_limits() {
    let mut too_many = valid_manifest();
    let submission = too_many.submissions[0].clone();
    too_many.submissions = (0..501)
        .map(|index| {
            let mut item = submission.clone();
            item.submission_id = format!("submission-{index}");
            item.files[0].file_id = format!("file-{index}");
            item.files[0].path = format!("content/file-{index}.txt");
            item
        })
        .collect();
    assert_eq!(
        too_many.validate().unwrap_err(),
        DatasetError::InvalidInput("submission_limit_exceeded")
    );

    let mut oversized = valid_manifest();
    oversized.submissions[0].files[0].byte_length = MAX_DECODED_BYTES_PER_FILE + 1;
    let summary = oversized.validate().expect("per-file excess is isolated");
    assert_eq!(summary.oversized_file_ids, vec!["file-1".to_owned()]);

    let mut aggregate = valid_manifest();
    let digest = "a".repeat(64);
    aggregate.submissions[0].files = (0..33)
        .map(|index| PackageFileReference {
            file_id: format!("large-{index}"),
            path: format!("content/large-{index}.txt"),
            media_type: "text".to_owned(),
            encoding: "utf-8".to_owned(),
            byte_length: 1_048_576,
            content_sha256: digest.clone(),
        })
        .collect();
    assert_eq!(
        aggregate.validate().unwrap_err(),
        DatasetError::InvalidInput("aggregate_size_limit_exceeded")
    );
}

fn valid_digest_manifest() -> PackageDigestManifest {
    let mut entries = BTreeMap::new();
    for name in PackageDigestManifest::REQUIRED_ARTIFACTS {
        entries.insert(name.to_owned(), "b".repeat(64));
    }
    entries.insert("content/sample.txt".to_owned(), SHA_ABC.to_owned());
    let package_sha256 =
        PackageDigestManifest::compute_package_sha256("package-fixture-1", "1.0.0", &entries);
    PackageDigestManifest {
        package_id: "package-fixture-1".to_owned(),
        package_version: "1.0.0".to_owned(),
        package_sha256,
        entries,
    }
}

#[test]
fn digest_manifest_covers_required_artifacts_and_original_files() {
    let manifest = valid_manifest();
    let digests = valid_digest_manifest();
    assert_eq!(digests.validate(), Ok(()));
    assert_eq!(digests.validate_against_manifest(&manifest), Ok(()));
    assert_eq!(digests.verify_recorded_digests(&digests.entries), Ok(()));

    let mut missing_required = digests.clone();
    missing_required.entries.remove("exchange.json");
    assert_eq!(
        missing_required.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_required_digest_entry")
    );

    let mut missing_file = digests.clone();
    missing_file.entries.remove("content/sample.txt");
    missing_file.package_sha256 = PackageDigestManifest::compute_package_sha256(
        &missing_file.package_id,
        &missing_file.package_version,
        &missing_file.entries,
    );
    assert_eq!(
        missing_file
            .validate_against_manifest(&manifest)
            .unwrap_err(),
        DatasetError::InvalidInput("missing_file_digest_entry")
    );

    let mut mismatch = digests.clone();
    mismatch
        .entries
        .insert("content/sample.txt".to_owned(), SHA_HELLO.to_owned());
    mismatch.package_sha256 = PackageDigestManifest::compute_package_sha256(
        &mismatch.package_id,
        &mismatch.package_version,
        &mismatch.entries,
    );
    assert_eq!(
        mismatch
            .verify_recorded_digests(&valid_digest_manifest().entries)
            .unwrap_err(),
        DatasetError::InvalidInput("digest_mismatch")
    );
}

fn two_submission_manifest() -> PackageManifest {
    let mut manifest = valid_manifest();
    let mut second_file = file_reference();
    second_file.file_id = "file-2".to_owned();
    second_file.path = "content/sample-2.txt".to_owned();
    manifest.submissions.push(PackageSubmission {
        submission_id: "submission-2".to_owned(),
        author_key: Some("author-key-2".to_owned()),
        cohort_id: "cohort-a".to_owned(),
        assignment_id: "assignment-1".to_owned(),
        files: vec![second_file],
    });
    manifest
}

fn calibration_exchange() -> DatasetSplitExchange {
    DatasetSplitExchange {
        examples: vec![SplitExample {
            example_id: "ex-1".to_owned(),
            left_id: "submission-1".to_owned(),
            right_id: "submission-2".to_owned(),
            label: Label::CopyingPositive,
            split: Split::Calibration,
            source_group_id: "group-1".to_owned(),
        }],
    }
}

fn valid_companion() -> BTreeMap<String, PackageCompanionRecord> {
    BTreeMap::from([(
        "ex-1".to_owned(),
        PackageCompanionRecord {
            hard_negative_class: None,
            synthetic: false,
            adjudication_id: "adj-1".to_owned(),
            component_id: "component-fixture-1".to_owned(),
            stratum: ExampleStratum::default(),
            calibration_part: Some(CalibrationPart::Fit),
            generation_provenance: None,
        },
    )])
}

fn valid_annotations() -> BTreeMap<String, PackageAnnotationRecord> {
    BTreeMap::from([(
        "adj-1".to_owned(),
        PackageAnnotationRecord {
            adjudication_id: "adj-1".to_owned(),
            left_id: "submission-1".to_owned(),
            right_id: "submission-2".to_owned(),
            group_id: None,
            label: Label::CopyingPositive,
            hard_negative_class: None,
            adjudicator: "annotator-1".to_owned(),
            adjudicated_on: "2026-12-21".to_owned(),
            definition_version: "homework-ontology/1".to_owned(),
            rationale: "Synthetic in-memory annotation for package validator tests.".to_owned(),
            supporting_spans: vec![
                SupportingSpan {
                    side: Side::Left,
                    file_id: "file-1".to_owned(),
                    content_sha256: SHA_ABC.to_owned(),
                    start_byte: 0,
                    end_byte: 3,
                },
                SupportingSpan {
                    side: Side::Right,
                    file_id: "file-2".to_owned(),
                    content_sha256: SHA_ABC.to_owned(),
                    start_byte: 0,
                    end_byte: 3,
                },
            ],
        },
    )])
}

#[test]
fn annotations_companion_gold_spans_and_calibration_partition_validate() {
    let manifest = two_submission_manifest();
    let exchange = calibration_exchange();
    let companion = valid_companion();
    let annotations = valid_annotations();
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &annotations),
        Ok(())
    );

    let mut missing = valid_companion();
    missing.get_mut("ex-1").unwrap().calibration_part = None;
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &missing, &annotations)
            .unwrap_err(),
        DatasetError::InvalidInput("missing_calibration_part")
    );

    let mut synthetic = valid_companion();
    synthetic.get_mut("ex-1").unwrap().synthetic = true;
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &synthetic, &annotations)
            .unwrap_err(),
        DatasetError::SplitLeakage
    );

    let mut wrong_pair = valid_annotations();
    wrong_pair.get_mut("adj-1").unwrap().left_id = "submission-x".to_owned();
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &wrong_pair)
            .unwrap_err(),
        DatasetError::InvalidInput("annotation_pair_mismatch")
    );

    let mut wrong_label = valid_annotations();
    wrong_label.get_mut("adj-1").unwrap().label = Label::UnrelatedNegative;
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &wrong_label)
            .unwrap_err(),
        DatasetError::InvalidInput("annotation_label_mismatch")
    );

    let mut wrong_hash = valid_annotations();
    wrong_hash.get_mut("adj-1").unwrap().supporting_spans[0].content_sha256 = SHA_HELLO.to_owned();
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &wrong_hash)
            .unwrap_err(),
        DatasetError::InvalidInput("gold_span_hash_mismatch")
    );

    let mut out_of_bounds = valid_annotations();
    out_of_bounds.get_mut("adj-1").unwrap().supporting_spans[0].end_byte = 4;
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &out_of_bounds)
            .unwrap_err(),
        DatasetError::InvalidInput("gold_span_out_of_bounds")
    );

    let empty_annotations = BTreeMap::new();
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &empty_annotations)
            .unwrap_err(),
        DatasetError::InvalidInput("missing_annotation_record")
    );
}

#[test]
fn manifest_json_matches_shared_pilot_package_shape() {
    let manifest = valid_manifest();
    let json = manifest.to_json_string();
    assert!(json.starts_with("{\"schema_version\":\"1\","));
    assert!(json.contains("\"package_version\":\"1.0.0\",\"package_kind\":\"full\","));
    assert!(json.contains("\"package_id\":\"package-fixture-1\""));
    assert!(json.contains("\"cohort_ids\":[\"cohort-a\"]"));
    assert!(json.contains("\"cross_cohort_authorized\":false"));
    assert!(json.contains("\"submission_id\":\"submission-1\",\"author_key\":\"author-key-1\",\"cohort_id\":\"cohort-a\",\"assignment_id\":\"assignment-1\",\"files\":[{"));
    assert!(json.contains("\"file_id\":\"file-1\",\"path\":\"content/sample.txt\""));
    assert_eq!(manifest.to_json_bytes(), json.as_bytes());
    assert_eq!(decode_package_manifest(json.as_bytes()).unwrap(), manifest);
    let non_canonical = format!(" {json}");
    assert_eq!(
        decode_package_manifest(non_canonical.as_bytes()).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_package_manifest")
    );

    let mut shuffled_submissions = two_submission_manifest();
    shuffled_submissions.submissions.reverse();
    assert_eq!(
        shuffled_submissions.to_json_string(),
        two_submission_manifest().to_json_string()
    );
    let mut shuffled_files = valid_manifest();
    let mut first_file = file_reference();
    first_file.file_id = "file-0".to_owned();
    first_file.path = "content/a.txt".to_owned();
    shuffled_files.submissions[0].files.push(first_file);
    let sorted_files = shuffled_files.clone();
    shuffled_files.submissions[0].files.reverse();
    assert_eq!(
        shuffled_files.to_json_string(),
        sorted_files.to_json_string()
    );
}

#[test]
fn exchange_json_has_only_six_fields_and_is_sorted_by_example_id() {
    let mut exchange = calibration_exchange();
    let mut first = exchange.examples[0].clone();
    first.example_id = "a-example".to_owned();
    exchange.examples.push(first);
    let json = exchange.to_json_string();
    assert!(json.starts_with(
        "{\"examples\":[{\"example_id\":\"a-example\",\"left_id\":\"submission-1\",\"right_id\":\"submission-2\",\"label\":\"copying_positive\",\"split\":\"calibration\",\"source_group_id\":\"group-1\"},"
    ));
    assert_eq!(json.matches("\"example_id\":").count(), 2);
    assert!(!json.contains("component_id"));
}

#[test]
fn content_manifest_json_sorts_references_and_embeds_no_content() {
    let entry = |example_id: &str, side: Side, file_id: &str| ContentManifestEntry {
        example_id: example_id.to_owned(),
        side,
        file_id: file_id.to_owned(),
        cohort_id: "cohort-a".to_owned(),
        content_sha256: SHA_ABC.to_owned(),
        byte_length: 3,
    };
    let manifest = ContentManifest {
        entries: vec![
            entry("b-example", Side::Left, "file-1"),
            entry("a-example", Side::Right, "file-1"),
            entry("a-example", Side::Left, "file-1"),
        ],
    };
    let json = manifest.to_json_string();
    let left = json
        .find("\"example_id\":\"a-example\",\"side\":\"left\"")
        .unwrap();
    let right = json
        .find("\"example_id\":\"a-example\",\"side\":\"right\"")
        .unwrap();
    let last = json.find("\"example_id\":\"b-example\"").unwrap();
    assert!(left < right && right < last);
    assert!(json.contains("\"content_sha256\":\""));
    assert!(json.contains("\"byte_length\":3"));
    assert!(!json.contains("synthetic"));
}

#[test]
fn annotations_json_serializes_sorted_annotations_and_conflict_history() {
    let annotations = valid_annotations();
    let resolution = ConflictResolutionRecord {
        conflict_key: "z-pair".to_owned(),
        prior_adjudication_ids: vec!["z-old".to_owned(), "a-old".to_owned()],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        resolving_adjudicator: "annotator-1".to_owned(),
        resolved_on: "2026-12-21".to_owned(),
        definition_version: "homework-ontology/1".to_owned(),
        rationale: "Synthetic in-memory annotation for package validator tests.".to_owned(),
    };
    let mut earlier = resolution.clone();
    earlier.conflict_key = "a-pair".to_owned();
    let json =
        annotations_to_json_string("homework-ontology/1", &annotations, &[resolution, earlier]);
    assert!(json.starts_with(
        "{\"schema_version\":\"1\",\"ontology_version\":\"homework-ontology/1\",\"annotations\":{\"adj-1\":{\"adjudication_id\":\"adj-1\","
    ));
    assert!(json.contains("\"conflict_resolutions\":[{\"conflict_key\":\"a-pair\""));
    assert!(json.contains("\"prior_adjudication_ids\":[\"a-old\",\"z-old\"]"));
    assert!(
        json.find("\"conflict_key\":\"a-pair\"").unwrap()
            < json.find("\"conflict_key\":\"z-pair\"").unwrap()
    );
}

#[test]
fn companion_metadata_json_serializes_stratum_and_provenance_fields() {
    let json = companion_metadata_to_json_string(&valid_companion());
    assert!(json.starts_with("{\"ex-1\":{"));
    assert!(json.contains("\"component_id\":\"component-fixture-1\""));
    assert!(json.contains("\"calibration_part\":\"fit\""));
    assert!(json.contains("\"generation_provenance\":null"));
    assert!(json.contains(
        "\"stratum\":{\"modality\":null,\"language\":null,\"length_regime\":null,\"cohort_size_regime\":null,\"group_size_regime\":null,\"assignment_family\":null}"
    ));
}

#[test]
fn full_package_builder_emits_exact_artifacts_and_recomputes_digests() {
    let manifest = two_submission_manifest();
    let annotations = valid_annotations();
    let companion = valid_companion();
    let content_manifest = ContentManifest {
        entries: vec![
            ContentManifestEntry {
                example_id: "ex-1".to_owned(),
                side: Side::Left,
                file_id: "file-1".to_owned(),
                cohort_id: "cohort-a".to_owned(),
                content_sha256: SHA_ABC.to_owned(),
                byte_length: 3,
            },
            ContentManifestEntry {
                example_id: "ex-1".to_owned(),
                side: Side::Right,
                file_id: "file-2".to_owned(),
                cohort_id: "cohort-a".to_owned(),
                content_sha256: SHA_ABC.to_owned(),
                byte_length: 3,
            },
        ],
    };
    assert_eq!(
        validate_content_manifest(&manifest, &calibration_exchange(), &content_manifest),
        Ok(())
    );
    let mut missing_side = content_manifest.clone();
    missing_side.entries.pop();
    assert_eq!(
        validate_content_manifest(&manifest, &calibration_exchange(), &missing_side).unwrap_err(),
        DatasetError::InvalidInput("missing_side_content_reference")
    );
    let mut wrong_digest = content_manifest.clone();
    wrong_digest.entries[0].content_sha256 = SHA_HELLO.to_owned();
    assert_eq!(
        validate_content_manifest(&manifest, &calibration_exchange(), &wrong_digest).unwrap_err(),
        DatasetError::InvalidInput("content_descriptor_mismatch")
    );
    let proof = SplitProof {
        policy_version: "grouped-split/1".to_owned(),
        seed: "fixture-seed".to_owned(),
        ontology_version: "homework-ontology/1".to_owned(),
        near_duplicate_version: "homework-datasets/near-duplicate/v1".to_owned(),
        counts_by_split: BTreeMap::from([
            (Split::Train, 0),
            (Split::Calibration, 1),
            (Split::Test, 0),
        ]),
        unit_assignments: BTreeMap::new(),
        target_group_counts: BTreeMap::from([
            (Split::Train, 0),
            (Split::Calibration, 1),
            (Split::Test, 0),
        ]),
        actual_group_counts: BTreeMap::from([
            (Split::Train, 0),
            (Split::Calibration, 1),
            (Split::Test, 0),
        ]),
        target_example_counts: BTreeMap::from([
            (Split::Train, 0),
            (Split::Calibration, 1),
            (Split::Test, 0),
        ]),
        group_count_deviations: BTreeMap::from([
            (Split::Train, 0),
            (Split::Calibration, 0),
            (Split::Test, 0),
        ]),
        forced_constraints: Default::default(),
        hard_negative_class_counts: HardNegativeClass::ALL
            .into_iter()
            .map(|class| {
                (
                    class,
                    BTreeMap::from([(Split::Train, 0), (Split::Calibration, 0), (Split::Test, 0)]),
                )
            })
            .collect(),
        calibration_fit_component_ids: vec!["component-fixture-1".to_owned()],
        calibration_check_component_ids: Vec::new(),
        calibration_fit_group_count: 1,
        calibration_check_group_count: 0,
        calibration_fit_example_count: 1,
        calibration_check_example_count: 0,
        blocked_or_unsupported_strata: Vec::new(),
        zero_crossing_verified: true,
        near_duplicate_edges_crossing_splits: 0,
        synthetic_train_only_verified: true,
        held_out_unit_kind: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: "split-proof/1.0.0".to_owned(),
        package_kind: PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    let originals = BTreeMap::from([
        ("content/sample.txt".to_owned(), b"abc".to_vec()),
        ("content/sample-2.txt".to_owned(), b"abc".to_vec()),
    ]);
    let files = build_full_package_files(
        &manifest,
        &annotations,
        &companion,
        &content_manifest,
        &calibration_exchange(),
        &proof,
        &[],
        &originals,
    )
    .expect("valid full package inputs should build");
    assert_eq!(files.len(), 9);
    for root in [
        "manifest.json",
        "annotations.json",
        "companion_metadata.json",
        "content_manifest.json",
        "exchange.json",
        "split_proof.json",
        "digests.json",
    ] {
        assert!(files.contains_key(root), "missing root artifact {root}");
    }
    for (path, bytes) in &originals {
        assert_eq!(files.get(path), Some(bytes));
    }
    let without_digests: BTreeMap<String, Vec<u8>> = files
        .iter()
        .filter(|(path, _)| path.as_str() != "digests.json")
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    let expected_digest = PackageDigestManifest::from_artifact_bytes(
        &manifest.package_id,
        &manifest.package_version,
        &without_digests,
    )
    .expect("built artifacts should yield a valid digest manifest");
    assert_eq!(
        files["digests.json"],
        expected_digest.to_json_string().into_bytes()
    );
    let verified = verify_package_digests(&files).expect("canonical package digests should verify");
    assert_eq!(verified, expected_digest);
    assert_eq!(
        decode_package_manifest(&files["manifest.json"]).unwrap(),
        manifest
    );
    assert_eq!(
        decode_exchange_json(&files["exchange.json"]).unwrap(),
        calibration_exchange()
    );
    assert_eq!(
        decode_content_manifest_json(&files["content_manifest.json"]).unwrap(),
        content_manifest
    );
    let decoded = decode_annotations_json(&files["annotations.json"]).unwrap();
    assert_eq!(decoded.ontology_version, "homework-ontology/1");
    assert_eq!(decoded.annotations, annotations);
    assert!(decoded.conflict_resolutions.is_empty());
    assert_eq!(
        decode_companion_metadata_json(&files["companion_metadata.json"]).unwrap(),
        companion
    );
    let decoded_proof = decode_split_proof_json(&files["split_proof.json"]).unwrap();
    assert_eq!(
        decoded_proof.exchange_sha256,
        verified.entries["exchange.json"]
    );
    assert_eq!(decoded_proof.package_kind, PackageKind::Full);
    let decoded_package = decode_full_package_files(&files).unwrap();
    assert_eq!(decoded_package.manifest, manifest);
    assert_eq!(decoded_package.annotations, annotations);
    assert_eq!(decoded_package.companion, companion);
    assert_eq!(decoded_package.content_manifest, content_manifest);
    assert_eq!(decoded_package.exchange, calibration_exchange());
    assert_eq!(decoded_package.split_proof, decoded_proof);
    assert_eq!(decoded_package.digests, verified);
    let subset = build_development_subset_files(&files, "package-fixture-subset", "1.0.1")
        .expect("full package should yield a development subset");
    let decoded_subset = decode_package_files(&subset).unwrap();
    assert_eq!(
        decoded_subset.manifest.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(decoded_subset.manifest.package_id, "package-fixture-subset");
    assert_eq!(
        decoded_subset.split_proof.source_package_sha256,
        Some(verified.package_sha256.clone())
    );
    assert!(
        decoded_subset
            .split_proof
            .source_split_proof_sha256
            .is_some()
    );
    assert!(
        decoded_subset
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    let compat_root = std::path::Path::new("target/trimmed-resolver-package");
    let _ = fs::remove_dir_all(compat_root);
    write_package_files(compat_root, &files)
        .expect("trimmed-resolver compatibility fixture should write");
    let mut tampered = files.clone();
    tampered.get_mut("content/sample.txt").unwrap().push(b'x');
    assert_eq!(
        verify_package_digests(&tampered).unwrap_err(),
        DatasetError::InvalidInput("digest_mismatch")
    );
    let mut non_canonical = files.clone();
    let mut raw_digests = b" ".to_vec();
    raw_digests.extend_from_slice(&files["digests.json"]);
    non_canonical.insert("digests.json".to_owned(), raw_digests);
    assert_eq!(
        verify_package_digests(&non_canonical).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_package_digest_json")
    );
    let mut malformed = files;
    malformed.insert("digests.json".to_owned(), b"{".to_vec());
    assert_eq!(
        verify_package_digests(&malformed).unwrap_err(),
        DatasetError::InvalidInput("invalid_json")
    );
}

#[test]
fn digest_manifest_can_be_computed_from_artifact_bytes_and_serialized() {
    let mut artifacts = BTreeMap::new();
    for name in PackageDigestManifest::REQUIRED_ARTIFACTS {
        artifacts.insert(
            name.to_owned(),
            format!("synthetic {name} bytes").into_bytes(),
        );
    }
    artifacts.insert("content/sample.txt".to_owned(), b"abc".to_vec());
    let digest =
        PackageDigestManifest::from_artifact_bytes("package-fixture-1", "1.0.0", &artifacts)
            .expect("complete artifact bytes should produce a valid digest manifest");
    assert_eq!(digest.entries["content/sample.txt"], SHA_ABC);
    assert_eq!(digest.entries.len(), 7);
    assert_eq!(digest.digest_files_map(), &digest.entries);
    let json = digest.to_json_string();
    assert!(json.contains("\"entries\":{"));
    assert!(json.contains("\"manifest.json\":"));
    assert!(json.contains("\"content/sample.txt\":\""));
    let mut wrong_package_hash = digest.clone();
    wrong_package_hash.package_sha256 = "0".repeat(64);
    assert_eq!(
        wrong_package_hash.validate().unwrap_err(),
        DatasetError::InvalidInput("package_sha256_mismatch")
    );

    let mut missing = artifacts;
    missing.remove("split_proof.json");
    assert_eq!(
        PackageDigestManifest::from_artifact_bytes("package-fixture-1", "1.0.0", &missing,)
            .unwrap_err(),
        DatasetError::InvalidInput("missing_required_digest_entry")
    );
}

#[test]
fn digest_manifest_requires_exact_package_file_set() {
    let digests = valid_digest_manifest();
    let actual: BTreeSet<String> = digests.entries.keys().cloned().collect();
    assert_eq!(
        digests.verify_exact_file_set(&actual).unwrap_err(),
        DatasetError::InvalidInput("package_file_set_mismatch")
    );
    let mut with_digest = actual.clone();
    with_digest.insert("digests.json".to_owned());
    assert_eq!(digests.verify_exact_file_set(&with_digest), Ok(()));
    let mut extra = with_digest.clone();
    extra.insert("unexpected.txt".to_owned());
    assert_eq!(
        digests.verify_exact_file_set(&extra).unwrap_err(),
        DatasetError::InvalidInput("package_file_set_mismatch")
    );
    let mut missing = with_digest;
    missing.remove("exchange.json");
    assert_eq!(
        digests.verify_exact_file_set(&missing).unwrap_err(),
        DatasetError::InvalidInput("package_file_set_mismatch")
    );
}

#[test]
fn package_writer_writes_fresh_directory_and_round_trips_bytes() {
    let root = std::path::Path::new("target/test-package-writer");
    let _ = fs::remove_dir_all(root);
    let files = BTreeMap::from([
        ("manifest.json".to_owned(), b"{}".to_vec()),
        ("content/a.txt".to_owned(), b"abc".to_vec()),
    ]);
    assert_eq!(write_package_files(root, &files), Ok(()));
    assert_eq!(fs::read(root.join("content/a.txt")).unwrap(), b"abc");
    assert_eq!(
        write_package_files(root, &files).unwrap_err(),
        DatasetError::InvalidInput("package_root_exists")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn package_reader_reads_written_files_and_requires_all_root_artifacts() {
    let root = std::path::Path::new("target/test-package-reader");
    let _ = fs::remove_dir_all(root);
    let mut files = BTreeMap::new();
    for name in [
        "manifest.json",
        "annotations.json",
        "companion_metadata.json",
        "content_manifest.json",
        "exchange.json",
        "split_proof.json",
        "digests.json",
    ] {
        files.insert(name.to_owned(), format!("synthetic {name}").into_bytes());
    }
    files.insert("content/a.txt".to_owned(), b"abc".to_vec());
    assert_eq!(write_package_files(root, &files), Ok(()));
    assert_eq!(read_package_files(root), Ok(files.clone()));
    fs::remove_file(root.join("digests.json")).unwrap();
    assert_eq!(
        read_package_files(root).unwrap_err(),
        DatasetError::InvalidInput("missing_package_artifact")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn conflict_resolution_preserves_prior_ids_and_names_the_resolving_record() {
    let mut record = ConflictResolutionRecord {
        conflict_key: "pair:submission-1|submission-2".to_owned(),
        prior_adjudication_ids: vec!["adj-old-1".to_owned(), "adj-old-2".to_owned()],
        resolved_adjudication_id: "adj-new".to_owned(),
        resolved_label: Label::CopyingPositive,
        resolving_adjudicator: "annotator-2".to_owned(),
        resolved_on: "2026-12-21".to_owned(),
        definition_version: "homework-ontology/1".to_owned(),
        rationale: "Synthetic conflict resolution fixture.".to_owned(),
    };
    assert_eq!(record.validate(), Ok(()));
    record.prior_adjudication_ids.pop();
    assert_eq!(
        record.validate().unwrap_err(),
        DatasetError::InvalidInput("conflict_requires_prior_records")
    );
    record.prior_adjudication_ids = vec!["same".to_owned(), "same".to_owned()];
    assert_eq!(
        record.validate().unwrap_err(),
        DatasetError::InvalidInput("duplicate_prior_adjudication_id")
    );
    record.prior_adjudication_ids = vec!["adj-old-1".to_owned(), "adj-old-2".to_owned()];
    record.rationale.clear();
    assert_eq!(
        record.validate().unwrap_err(),
        DatasetError::InvalidInput("missing_rationale")
    );
}

#[test]
fn conflict_resolution_matches_the_resolving_annotation_record() {
    let mut resolution = ConflictResolutionRecord {
        conflict_key: "pair:submission-1|submission-2".to_owned(),
        prior_adjudication_ids: vec!["adj-old-1".to_owned(), "adj-old-2".to_owned()],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        resolving_adjudicator: "annotator-1".to_owned(),
        resolved_on: "2026-12-21".to_owned(),
        definition_version: "homework-ontology/1".to_owned(),
        rationale: "Synthetic in-memory annotation for package validator tests.".to_owned(),
    };
    let annotations = valid_annotations();
    assert_eq!(
        validate_conflict_resolutions(&[resolution.clone()], &annotations),
        Ok(())
    );
    resolution.resolved_label = Label::UnrelatedNegative;
    assert_eq!(
        validate_conflict_resolutions(&[resolution.clone()], &annotations).unwrap_err(),
        DatasetError::InvalidInput("resolution_label_mismatch")
    );
    resolution.resolved_label = Label::CopyingPositive;
    resolution.rationale.push_str(" changed");
    assert_eq!(
        validate_conflict_resolutions(&[resolution.clone()], &annotations).unwrap_err(),
        DatasetError::InvalidInput("resolution_provenance_mismatch")
    );
    resolution.rationale = "Synthetic in-memory annotation for package validator tests.".to_owned();
    resolution.prior_adjudication_ids[0] = "adj-1".to_owned();
    assert_eq!(
        validate_conflict_resolutions(&[resolution], &annotations).unwrap_err(),
        DatasetError::InvalidInput("resolved_adjudication_is_prior")
    );
}
