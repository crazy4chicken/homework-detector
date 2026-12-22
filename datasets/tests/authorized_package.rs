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
    validate_conflict_resolutions, validate_content_manifest, validate_package_records,
    verify_package_digests, write_package_files,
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
            component_id:
                "component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a"
                    .to_owned(),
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
    assert!(json.contains(
        "\"component_id\":\"component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a\""
    ));
    assert!(json.contains("\"calibration_part\":\"fit\""));
    assert!(json.contains("\"generation_provenance\":null"));
    assert!(json.contains(
        "\"stratum\":{\"modality\":null,\"language\":null,\"length_regime\":null,\"cohort_size_regime\":null,\"group_size_regime\":null,\"assignment_family\":null}"
    ));
}

const COMPONENT_EX_1: &str =
    "component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a";
const COMPONENT_EX_2: &str =
    "component-7315ef0c6934aba9b6998f38cd502191f786f78a71a8ea89e50f602047e89589";
const COMPONENT_EX_3: &str =
    "component-9827eb2165babc350e10ae70fc0a7a6679f462231fe69b39f48ffbf4c16520e5";

struct FullFixture {
    manifest: PackageManifest,
    annotations: BTreeMap<String, PackageAnnotationRecord>,
    companion: BTreeMap<String, PackageCompanionRecord>,
    content_manifest: ContentManifest,
    exchange: DatasetSplitExchange,
    proof: SplitProof,
    originals: BTreeMap<String, Vec<u8>>,
}

fn full_fixture() -> FullFixture {
    let contents = ["abc", "def", "ghi", "jkl", "mno", "pqr"];
    let hashes = [
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "cb8379ac2098aa165029e3938a51da0bcecfc008fd6795f401178647f96c5b34",
        "50ae61e841fac4e8f9e40baf2ad36ec868922ea48368c18f9535e47db56dd7fb",
        "268f277c6d766d31334fda0f7a5533a185598d269e61c76a805870244828a5f1",
        "cf63b8eb216845d24edd4b249b146957b42199cd12759647df90cb57525b4e90",
        "d24bd97b5fb24761112354dec329c70a5c6e2dedcc9a6df160eefd1d671efe56",
    ];
    let mut submissions = Vec::new();
    let mut content_entries = Vec::new();
    let mut originals = BTreeMap::new();
    let mut rows = Vec::new();
    let mut annotations = BTreeMap::new();
    let mut companion = BTreeMap::new();
    let splits = [Split::Train, Split::Calibration, Split::Test];
    let labels = [
        Label::CopyingPositive,
        Label::SharedSourceNegative,
        Label::UnrelatedNegative,
    ];
    for index in 0..3usize {
        let example_id = format!("ex-{}", index + 1);
        let left_submission = format!("submission-{}", index * 2 + 1);
        let right_submission = format!("submission-{}", index * 2 + 2);
        let left_content = contents[index * 2];
        let right_content = contents[index * 2 + 1];
        let left_hash = hashes[index * 2].to_owned();
        let right_hash = hashes[index * 2 + 1].to_owned();
        let left_path = format!("content/{example_id}-left.txt");
        let right_path = format!("content/{example_id}-right.txt");
        originals.insert(left_path.clone(), left_content.as_bytes().to_vec());
        originals.insert(right_path.clone(), right_content.as_bytes().to_vec());
        for (submission_id, side, file_id, path, bytes, digest) in [
            (
                left_submission.clone(),
                Side::Left,
                format!("file-{}a", index + 1),
                left_path,
                left_content,
                left_hash.clone(),
            ),
            (
                right_submission.clone(),
                Side::Right,
                format!("file-{}b", index + 1),
                right_path,
                right_content,
                right_hash.clone(),
            ),
        ] {
            submissions.push(PackageSubmission {
                submission_id,
                author_key: None,
                cohort_id: "cohort-a".to_owned(),
                assignment_id: "assignment-1".to_owned(),
                files: vec![PackageFileReference {
                    file_id: file_id.clone(),
                    path,
                    media_type: "text".to_owned(),
                    encoding: "utf-8".to_owned(),
                    byte_length: bytes.len() as u64,
                    content_sha256: digest.clone(),
                }],
            });
            content_entries.push(ContentManifestEntry {
                example_id: example_id.clone(),
                side,
                file_id,
                cohort_id: "cohort-a".to_owned(),
                content_sha256: digest,
                byte_length: bytes.len() as u64,
            });
        }
        let label = labels[index];
        let hard_negative = if label == Label::SharedSourceNegative {
            Some(HardNegativeClass::StarterFileOrTemplate)
        } else {
            None
        };
        rows.push(SplitExample {
            example_id: example_id.clone(),
            left_id: left_submission.clone(),
            right_id: right_submission.clone(),
            label,
            split: splits[index],
            source_group_id: format!("group-{}", index + 1),
        });
        let adjudication_id = format!("adj-{}", index + 1);
        annotations.insert(
            adjudication_id.clone(),
            PackageAnnotationRecord {
                adjudication_id: adjudication_id.clone(),
                left_id: left_submission,
                right_id: right_submission,
                group_id: None,
                label,
                hard_negative_class: hard_negative,
                adjudicator: "annotator-1".to_owned(),
                adjudicated_on: "2026-12-21".to_owned(),
                definition_version: "homework-ontology/1".to_owned(),
                rationale: "Synthetic fixture annotation for package round-trip tests.".to_owned(),
                supporting_spans: vec![
                    SupportingSpan {
                        side: Side::Left,
                        file_id: format!("file-{}a", index + 1),
                        content_sha256: hashes[index * 2].to_owned(),
                        start_byte: 0,
                        end_byte: 3,
                    },
                    SupportingSpan {
                        side: Side::Right,
                        file_id: format!("file-{}b", index + 1),
                        content_sha256: hashes[index * 2 + 1].to_owned(),
                        start_byte: 0,
                        end_byte: 3,
                    },
                ],
            },
        );
        companion.insert(
            example_id,
            PackageCompanionRecord {
                hard_negative_class: hard_negative,
                synthetic: false,
                adjudication_id,
                component_id: [COMPONENT_EX_1, COMPONENT_EX_2, COMPONENT_EX_3][index].to_owned(),
                stratum: ExampleStratum::default(),
                calibration_part: (splits[index] == Split::Calibration)
                    .then_some(CalibrationPart::Fit),
                generation_provenance: None,
            },
        );
    }
    submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
    let manifest = PackageManifest {
        package_id: "package-fixture-1".to_owned(),
        package_version: "1.0.0".to_owned(),
        schema_version: "1".to_owned(),
        package_kind: PackageKind::Full,
        ontology_version: "homework-ontology/1".to_owned(),
        scope: authorization(),
        submissions,
    };
    let exchange = DatasetSplitExchange { examples: rows };
    let proof = SplitProof {
        policy_version: "grouped-split/1".to_owned(),
        seed: "fixture-seed".to_owned(),
        ontology_version: "homework-ontology/1".to_owned(),
        near_duplicate_version: "homework-datasets/near-duplicate/v1".to_owned(),
        counts_by_split: BTreeMap::from([
            (Split::Train, 1),
            (Split::Calibration, 1),
            (Split::Test, 1),
        ]),
        unit_assignments: BTreeMap::from([
            (Split::Train, Vec::new()),
            (Split::Calibration, Vec::new()),
            (Split::Test, Vec::new()),
        ]),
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
        forced_constraints: Default::default(),
        hard_negative_class_counts: HardNegativeClass::ALL
            .into_iter()
            .map(|class| {
                (
                    class,
                    BTreeMap::from([
                        (Split::Train, 0),
                        (
                            Split::Calibration,
                            if class == HardNegativeClass::StarterFileOrTemplate {
                                1
                            } else {
                                0
                            },
                        ),
                        (Split::Test, 0),
                    ]),
                )
            })
            .collect(),
        calibration_fit_component_ids: vec![COMPONENT_EX_2.to_owned()],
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
    FullFixture {
        manifest,
        annotations,
        companion,
        content_manifest: ContentManifest {
            entries: content_entries,
        },
        exchange,
        proof,
        originals,
    }
}

#[test]
fn full_package_builder_emits_exact_artifacts_and_recomputes_digests() {
    let FullFixture {
        manifest,
        annotations,
        companion,
        content_manifest,
        exchange,
        proof,
        originals,
    } = full_fixture();
    assert_eq!(
        validate_content_manifest(&manifest, &exchange, &content_manifest),
        Ok(())
    );
    let mut missing_side = content_manifest.clone();
    missing_side.entries.pop();
    assert_eq!(
        validate_content_manifest(&manifest, &exchange, &missing_side).unwrap_err(),
        DatasetError::InvalidInput("missing_side_content_reference")
    );
    let mut wrong_digest = content_manifest.clone();
    wrong_digest.entries[0].content_sha256 = SHA_HELLO.to_owned();
    assert_eq!(
        validate_content_manifest(&manifest, &exchange, &wrong_digest).unwrap_err(),
        DatasetError::InvalidInput("content_descriptor_mismatch")
    );
    let files = build_full_package_files(
        &manifest,
        &annotations,
        &companion,
        &content_manifest,
        &exchange,
        &proof,
        &[],
        &originals,
    )
    .expect("valid full package inputs should build");
    assert_eq!(files.len(), 13);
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
        exchange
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
    assert_eq!(decoded_package.exchange, exchange);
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
    tampered
        .get_mut("content/ex-1-left.txt")
        .unwrap()
        .push(b'x');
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
    let mut annotations = valid_annotations();
    let mut prior_one = annotations["adj-1"].clone();
    prior_one.adjudication_id = "adj-old-1".to_owned();
    prior_one.label = Label::UnrelatedNegative;
    prior_one.hard_negative_class = Some(HardNegativeClass::StarterFileOrTemplate);
    let mut prior_two = annotations["adj-1"].clone();
    prior_two.adjudication_id = "adj-old-2".to_owned();
    prior_two.label = Label::SharedSourceNegative;
    prior_two.hard_negative_class = Some(HardNegativeClass::StarterFileOrTemplate);
    annotations.insert("adj-old-1".to_owned(), prior_one);
    annotations.insert("adj-old-2".to_owned(), prior_two);
    assert_eq!(
        validate_conflict_resolutions(&[resolution.clone()], &annotations),
        Ok(())
    );
    let mut ghost_prior = resolution.clone();
    ghost_prior.prior_adjudication_ids[0] = "adj-ghost".to_owned();
    assert_eq!(
        validate_conflict_resolutions(&[ghost_prior], &annotations).unwrap_err(),
        DatasetError::InvalidInput("unknown_prior_adjudication")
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

#[test]
fn hardened_package_gate_rejects_leakage_proof_scope_conflict_and_annotation_violations() {
    let base = full_fixture();
    assert_eq!(
        validate_package_records(
            &base.manifest,
            &base.annotations,
            &base.companion,
            &base.content_manifest,
            &base.exchange,
            &base.proof,
            &[],
        ),
        Ok(())
    );
    let mut wrong_counts = full_fixture();
    wrong_counts
        .proof
        .counts_by_split
        .insert(Split::Calibration, 9);
    assert_eq!(
        validate_package_records(
            &wrong_counts.manifest,
            &wrong_counts.annotations,
            &wrong_counts.companion,
            &wrong_counts.content_manifest,
            &wrong_counts.exchange,
            &wrong_counts.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("split_proof_count_mismatch")
    );
    let mut wrong_actual_groups = full_fixture();
    wrong_actual_groups
        .proof
        .actual_group_counts
        .insert(Split::Train, 2);
    wrong_actual_groups
        .proof
        .group_count_deviations
        .insert(Split::Train, 0);
    assert_eq!(
        validate_package_records(
            &wrong_actual_groups.manifest,
            &wrong_actual_groups.annotations,
            &wrong_actual_groups.companion,
            &wrong_actual_groups.content_manifest,
            &wrong_actual_groups.exchange,
            &wrong_actual_groups.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("actual_group_count_mismatch")
    );
    let mut wrong_targets = full_fixture();
    wrong_targets
        .proof
        .target_group_counts
        .insert(Split::Train, 3);
    wrong_targets
        .proof
        .group_count_deviations
        .insert(Split::Train, -2);
    assert_eq!(
        validate_package_records(
            &wrong_targets.manifest,
            &wrong_targets.annotations,
            &wrong_targets.companion,
            &wrong_targets.content_manifest,
            &wrong_targets.exchange,
            &wrong_targets.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("target_group_count_mismatch")
    );
    let mut wrong_calibration = full_fixture();
    wrong_calibration.proof.calibration_fit_component_ids = vec![COMPONENT_EX_3.to_owned()];
    assert_eq!(
        validate_package_records(
            &wrong_calibration.manifest,
            &wrong_calibration.annotations,
            &wrong_calibration.companion,
            &wrong_calibration.content_manifest,
            &wrong_calibration.exchange,
            &wrong_calibration.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("calibration_component_mismatch")
    );
    let mut wrong_hn = full_fixture();
    wrong_hn
        .proof
        .hard_negative_class_counts
        .get_mut(&HardNegativeClass::GeneratedCode)
        .unwrap()
        .insert(Split::Test, 1);
    assert_eq!(
        validate_package_records(
            &wrong_hn.manifest,
            &wrong_hn.annotations,
            &wrong_hn.companion,
            &wrong_hn.content_manifest,
            &wrong_hn.exchange,
            &wrong_hn.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("hard_negative_class_count_mismatch")
    );
    let mut wrong_component = full_fixture();
    wrong_component
        .companion
        .get_mut("ex-1")
        .unwrap()
        .component_id =
        "component-0000000000000000000000000000000000000000000000000000000000000000".to_owned();
    assert_eq!(
        validate_package_records(
            &wrong_component.manifest,
            &wrong_component.annotations,
            &wrong_component.companion,
            &wrong_component.content_manifest,
            &wrong_component.exchange,
            &wrong_component.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("component_id_mismatch")
    );
    let mut hard_negative_on_positive = full_fixture();
    hard_negative_on_positive
        .annotations
        .get_mut("adj-1")
        .unwrap()
        .hard_negative_class = Some(HardNegativeClass::GeneratedCode);
    hard_negative_on_positive
        .companion
        .get_mut("ex-1")
        .unwrap()
        .hard_negative_class = Some(HardNegativeClass::GeneratedCode);
    assert_eq!(
        validate_package_records(
            &hard_negative_on_positive.manifest,
            &hard_negative_on_positive.annotations,
            &hard_negative_on_positive.companion,
            &hard_negative_on_positive.content_manifest,
            &hard_negative_on_positive.exchange,
            &hard_negative_on_positive.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("hard_negative_on_positive_or_uncertain")
    );
    let mut orphan_annotation = full_fixture();
    let mut orphan = orphan_annotation.annotations["adj-1"].clone();
    orphan.adjudication_id = "adj-orphan".to_owned();
    orphan.supporting_spans.clear();
    orphan.adjudicated_on = "not-a-date".to_owned();
    orphan_annotation
        .annotations
        .insert("adj-orphan".to_owned(), orphan);
    assert!(matches!(
        validate_package_records(
            &orphan_annotation.manifest,
            &orphan_annotation.annotations,
            &orphan_annotation.companion,
            &orphan_annotation.content_manifest,
            &orphan_annotation.exchange,
            &orphan_annotation.proof,
            &[],
        ),
        Err(DatasetError::InvalidInput(_))
    ));
    let mut unauthorized_cross = full_fixture();
    unauthorized_cross
        .manifest
        .scope
        .cohort_ids
        .push("cohort-b".to_owned());
    unauthorized_cross
        .manifest
        .submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "submission-2")
        .unwrap()
        .cohort_id = "cohort-b".to_owned();
    assert_eq!(
        validate_package_records(
            &unauthorized_cross.manifest,
            &unauthorized_cross.annotations,
            &unauthorized_cross.companion,
            &unauthorized_cross.content_manifest,
            &unauthorized_cross.exchange,
            &unauthorized_cross.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::Unauthorized
    );
    unauthorized_cross.manifest.scope.cross_cohort_authorized = true;
    unauthorized_cross.content_manifest.entries[1].cohort_id = "cohort-b".to_owned();
    assert_eq!(
        validate_package_records(
            &unauthorized_cross.manifest,
            &unauthorized_cross.annotations,
            &unauthorized_cross.companion,
            &unauthorized_cross.content_manifest,
            &unauthorized_cross.exchange,
            &unauthorized_cross.proof,
            &[],
        ),
        Ok(())
    );
    let mut shared_source_group = full_fixture();
    shared_source_group.exchange.examples[2].source_group_id = "group-1".to_owned();
    assert_eq!(
        validate_package_records(
            &shared_source_group.manifest,
            &shared_source_group.annotations,
            &shared_source_group.companion,
            &shared_source_group.content_manifest,
            &shared_source_group.exchange,
            &shared_source_group.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::SplitLeakage
    );
    let mut shared_submission = full_fixture();
    // Re-point ex-3 left side to submission-1's existing file so the manifest
    // content reference remains structurally valid while the submission leaks.
    shared_submission.exchange.examples[2].left_id = "submission-1".to_owned();
    shared_submission
        .annotations
        .get_mut("adj-3")
        .unwrap()
        .left_id = "submission-1".to_owned();
    for entry in &mut shared_submission.content_manifest.entries {
        if entry.example_id == "ex-3" && entry.side == Side::Left {
            entry.file_id = "file-1a".to_owned();
            entry.content_sha256 = SHA_ABC.to_owned();
        }
    }
    shared_submission
        .manifest
        .submissions
        .retain(|submission| submission.submission_id != "submission-5");
    shared_submission
        .annotations
        .get_mut("adj-3")
        .unwrap()
        .supporting_spans[0] = SupportingSpan {
        side: Side::Left,
        file_id: "file-1a".to_owned(),
        content_sha256: SHA_ABC.to_owned(),
        start_byte: 0,
        end_byte: 3,
    };
    assert_eq!(
        validate_package_records(
            &shared_submission.manifest,
            &shared_submission.annotations,
            &shared_submission.companion,
            &shared_submission.content_manifest,
            &shared_submission.exchange,
            &shared_submission.proof,
            &[],
        )
        .unwrap_err(),
        DatasetError::SplitLeakage
    );
    let mut conflicting_pair = full_fixture();
    conflicting_pair.exchange.examples[1].left_id = "submission-1".to_owned();
    conflicting_pair.exchange.examples[1].right_id = "submission-2".to_owned();
    conflicting_pair.exchange.examples[1].source_group_id = "group-1".to_owned();
    conflicting_pair
        .annotations
        .get_mut("adj-2")
        .unwrap()
        .left_id = "submission-1".to_owned();
    conflicting_pair
        .annotations
        .get_mut("adj-2")
        .unwrap()
        .right_id = "submission-2".to_owned();
    assert!(matches!(
        validate_package_records(
            &conflicting_pair.manifest,
            &conflicting_pair.annotations,
            &conflicting_pair.companion,
            &conflicting_pair.content_manifest,
            &conflicting_pair.exchange,
            &conflicting_pair.proof,
            &[],
        ),
        Err(DatasetError::InvalidInput(_)) | Err(DatasetError::SplitLeakage)
    ));
}

// ---------------------------------------------------------------------------
// Approved package-to-bundle projection and package-verified resolver (REQ-065)
// ---------------------------------------------------------------------------

use homework_datasets::{
    AccessDecision, AuthorizedContentResolver, ByteRange, ContentRequest, EvaluationBundle,
    InMemoryAuthorizedContentResolver, PACKAGE_PROJECTION_VERSION, PackageProjectionMode,
    project_package_to_bundle, project_package_to_bundle_and_resolver,
    verify_projected_bundle_against_package,
};

fn build_full_files() -> BTreeMap<String, Vec<u8>> {
    let fixture = full_fixture();
    build_full_package_files(
        &fixture.manifest,
        &fixture.annotations,
        &fixture.companion,
        &fixture.content_manifest,
        &fixture.exchange,
        &fixture.proof,
        &[],
        &fixture.originals,
    )
    .expect("valid fixture should build a canonical full package")
}

fn sha_for_file_id(files: &BTreeMap<String, Vec<u8>>, file_id: &str) -> String {
    let decoded = decode_package_files(files).unwrap();
    for submission in &decoded.manifest.submissions {
        for file in &submission.files {
            if file.file_id == file_id {
                return file.content_sha256.clone();
            }
        }
    }
    panic!("unknown file id {file_id}");
}

fn request(
    example_id: &str,
    side: Side,
    file_id: &str,
    expected_content_sha256: &str,
    requested_range: Option<ByteRange>,
) -> ContentRequest {
    ContentRequest {
        example_id: example_id.to_owned(),
        side,
        file_id: file_id.to_owned(),
        expected_content_sha256: expected_content_sha256.to_owned(),
        requested_range,
    }
}

#[test]
fn full_package_projects_to_bundle_with_preserved_proof_and_linked_identity() {
    let files = build_full_files();
    let decoded = decode_package_files(&files).expect("full package must decode");
    let original_proof = decoded.split_proof.clone();
    let original_digests = decoded.digests.clone();
    let files_before = files.clone();

    let bundle = project_package_to_bundle(&files, PackageProjectionMode::FullEvaluation)
        .expect("full package must project");
    assert_eq!(
        files, files_before,
        "projection must not modify package bytes"
    );
    assert_eq!(bundle.bundle_id, decoded.manifest.package_id);
    assert_eq!(bundle.bundle_version, decoded.manifest.package_version);
    assert_eq!(bundle.scope, decoded.manifest.scope);
    assert_eq!(bundle.exchange, decoded.exchange);
    assert_eq!(bundle.content_manifest, decoded.content_manifest);
    assert_eq!(
        bundle.split_proof, original_proof,
        "original proof must be unchanged"
    );
    assert_eq!(bundle.split_proof.immutable_version, "split-proof/1.0.0");
    assert_eq!(bundle.split_proof.package_kind, PackageKind::Full);
    assert_eq!(
        bundle.split_proof.exchange_sha256,
        original_digests.entries["exchange.json"]
    );
    for (artifact, digest) in [
        ("exchange.json", &original_proof.exchange_sha256),
        ("companion_metadata.json", &original_proof.metadata_sha256),
        ("annotations.json", &original_proof.adjudication_sha256),
        (
            "content_manifest.json",
            &original_proof.content_manifest_sha256,
        ),
    ] {
        assert_eq!(&original_digests.entries[artifact], digest);
    }

    for row in &decoded.exchange.examples {
        let companion = &decoded.companion[&row.example_id];
        let projected_meta = &bundle.metadata[&row.example_id];
        assert_eq!(
            projected_meta.hard_negative_class,
            companion.hard_negative_class
        );
        assert_eq!(projected_meta.synthetic, companion.synthetic);
        assert_eq!(projected_meta.adjudication_id, companion.adjudication_id);
        assert_eq!(projected_meta.component_id, companion.component_id);
        assert_eq!(bundle.strata[&row.example_id], companion.stratum);
        let annotation = &decoded.annotations[&companion.adjudication_id];
        let projected = &bundle.adjudications[&companion.adjudication_id];
        assert_eq!(projected.adjudicator, annotation.adjudicator);
        assert_eq!(projected.adjudicated_on, annotation.adjudicated_on);
        assert_eq!(projected.definition_version, annotation.definition_version);
        assert_eq!(projected.rationale, annotation.rationale);
        assert_eq!(projected.group_id, annotation.group_id);
        assert_eq!(projected.supporting_spans, annotation.supporting_spans);
        match companion.calibration_part {
            Some(part) => assert_eq!(bundle.calibration_partition[&row.example_id], part),
            None => assert!(!bundle.calibration_partition.contains_key(&row.example_id)),
        }
    }
    assert_eq!(
        bundle.exchange.examples.len(),
        decoded.exchange.examples.len()
    );
    assert_eq!(
        bundle.content_manifest.entries.len(),
        decoded.content_manifest.entries.len()
    );

    let binding = bundle.package_projection.as_ref().expect("binding present");
    assert_eq!(binding.projection_version, PACKAGE_PROJECTION_VERSION);
    assert_eq!(
        binding.projection_mode,
        PackageProjectionMode::FullEvaluation
    );
    assert_eq!(binding.package_id, decoded.manifest.package_id);
    assert_eq!(binding.package_version, decoded.manifest.package_version);
    assert_eq!(binding.package_sha256, original_digests.package_sha256);
    assert_eq!(
        binding.split_proof_sha256,
        original_digests.entries["split_proof.json"]
    );
    assert_eq!(binding.package_kind, PackageKind::Full);
    assert_eq!(binding.source_package_sha256, None);
    assert_eq!(binding.source_split_proof_sha256, None);
    assert_eq!(binding.exchange_sha256, original_proof.exchange_sha256);
    assert_eq!(binding.metadata_sha256, original_proof.metadata_sha256);
    assert_eq!(
        binding.adjudication_sha256,
        original_proof.adjudication_sha256
    );
    assert_eq!(
        binding.content_manifest_sha256,
        original_proof.content_manifest_sha256
    );
    assert_eq!(binding.projection_sha256.len(), 64);
    assert_ne!(binding.projection_sha256, original_digests.package_sha256);
    assert_ne!(binding.projection_sha256, original_proof.exchange_sha256);

    assert_eq!(bundle.compute_bundle_sha256(), binding.projection_sha256);
    assert_eq!(bundle.verify_split_proof_hashes(), Ok(()));
    assert_eq!(
        verify_projected_bundle_against_package(&bundle, &files),
        Ok(())
    );
    let again = project_package_to_bundle(&files, PackageProjectionMode::FullEvaluation).unwrap();
    assert_eq!(again, bundle);
    assert_eq!(again.compute_bundle_sha256(), binding.projection_sha256);
    assert_eq!(
        bundle.clone().seal().unwrap_err(),
        DatasetError::InvalidInput("cannot_seal_projected_package_bundle")
    );
    // Projection provenance is adapter-only, never a canonical package field.
    for (name, bytes) in &files {
        if name.ends_with(".json") {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(!text.contains(&binding.projection_sha256));
            assert!(!text.contains("projection_mode"));
            assert!(!text.contains("package_projection"));
        }
    }
}

#[test]
fn development_subset_projects_only_in_development_mode_and_omits_test_keys() {
    let full_files = build_full_files();
    let full_bundle =
        project_package_to_bundle(&full_files, PackageProjectionMode::FullEvaluation).unwrap();
    let full_proof = decode_package_files(&full_files).unwrap().split_proof;
    let subset_files = build_development_subset_files(&full_files, "package-fixture-dev", "1.1.0")
        .expect("subset builder");
    let subset_before = subset_files.clone();
    let subset_decoded = decode_package_files(&subset_files).unwrap();
    let subset_proof = subset_decoded.split_proof.clone();
    let (bundle, mut resolver) = project_package_to_bundle_and_resolver(
        &subset_files,
        PackageProjectionMode::DevelopmentOnly,
    )
    .expect("subset must project in development mode");
    assert_eq!(subset_files, subset_before);

    assert_eq!(bundle.bundle_id, "package-fixture-dev");
    assert_eq!(bundle.bundle_version, "1.1.0");
    assert_eq!(bundle.split_proof, subset_proof);
    assert_eq!(
        bundle.split_proof.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert!(
        bundle
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    assert_eq!(bundle.exchange.examples.len(), 2);
    assert_eq!(bundle.metadata.len(), 2);
    assert_eq!(bundle.strata.len(), 2);
    assert!(bundle.metadata.keys().all(|id| id != "ex-3"));
    assert!(bundle.adjudications.keys().all(|id| id != "adj-3"));
    assert!(
        bundle
            .content_manifest
            .entries
            .iter()
            .all(|entry| entry.example_id != "ex-3")
    );
    assert!(subset_files.keys().all(|path| !path.contains("ex-3")));

    // Every test key is absent rather than zero-filled in every per-split map.
    for split in [Split::Train, Split::Calibration] {
        assert!(bundle.split_proof.counts_by_split.contains_key(&split));
    }
    assert!(
        !bundle
            .split_proof
            .counts_by_split
            .contains_key(&Split::Test)
    );
    assert!(
        !bundle
            .split_proof
            .target_group_counts
            .contains_key(&Split::Test)
    );
    assert!(
        !bundle
            .split_proof
            .actual_group_counts
            .contains_key(&Split::Test)
    );
    assert!(
        !bundle
            .split_proof
            .target_example_counts
            .contains_key(&Split::Test)
    );
    assert!(
        !bundle
            .split_proof
            .group_count_deviations
            .contains_key(&Split::Test)
    );
    assert!(
        !bundle
            .split_proof
            .unit_assignments
            .contains_key(&Split::Test)
    );
    for counts in bundle.split_proof.hard_negative_class_counts.values() {
        assert!(counts.contains_key(&Split::Train));
        assert!(counts.contains_key(&Split::Calibration));
        assert!(!counts.contains_key(&Split::Test));
    }
    assert_eq!(
        bundle.split_proof.counts_by_split[&Split::Train],
        full_proof.counts_by_split[&Split::Train]
    );
    assert_eq!(
        bundle.split_proof.target_group_counts[&Split::Train],
        full_proof.target_group_counts[&Split::Train]
    );
    assert_eq!(
        bundle.split_proof.forced_constraints,
        full_proof.forced_constraints
    );
    assert_eq!(
        bundle.split_proof.calibration_fit_component_ids,
        full_proof.calibration_fit_component_ids
    );

    let binding = bundle.package_projection.as_ref().unwrap();
    assert_eq!(
        binding.projection_mode,
        PackageProjectionMode::DevelopmentOnly
    );
    assert_eq!(binding.package_kind, PackageKind::DevelopmentSubset);
    assert_eq!(binding.package_id, "package-fixture-dev");
    assert_eq!(binding.package_version, "1.1.0");
    assert_eq!(
        binding.package_sha256,
        subset_decoded.digests.package_sha256
    );
    assert_eq!(
        binding.split_proof_sha256,
        subset_decoded.digests.entries["split_proof.json"]
    );
    assert_eq!(
        binding.source_package_sha256.as_deref(),
        Some(
            full_bundle
                .package_projection
                .as_ref()
                .unwrap()
                .package_sha256
                .as_str()
        )
    );
    assert_eq!(
        binding.source_split_proof_sha256.as_deref(),
        Some(
            full_bundle
                .package_projection
                .as_ref()
                .unwrap()
                .split_proof_sha256
                .as_str()
        )
    );
    assert_eq!(
        bundle.split_proof.source_package_sha256,
        binding.source_package_sha256
    );
    assert_eq!(
        bundle.split_proof.source_split_proof_sha256,
        binding.source_split_proof_sha256
    );
    assert_eq!(bundle.verify_split_proof_hashes(), Ok(()));
    assert_eq!(
        verify_projected_bundle_against_package(&bundle, &subset_files),
        Ok(())
    );

    assert_eq!(
        project_package_to_bundle(&subset_files, PackageProjectionMode::FullEvaluation)
            .unwrap_err(),
        DatasetError::InvalidInput("full_evaluation_requires_full_package")
    );
    assert_eq!(
        project_package_to_bundle(&full_files, PackageProjectionMode::DevelopmentOnly).unwrap_err(),
        DatasetError::InvalidInput("development_only_requires_development_subset")
    );
    assert!(
        InMemoryAuthorizedContentResolver::from_package_files(
            &full_files,
            PackageProjectionMode::DevelopmentOnly
        )
        .is_err()
    );
    assert!(
        InMemoryAuthorizedContentResolver::from_package_files(
            &subset_files,
            PackageProjectionMode::FullEvaluation
        )
        .is_err()
    );

    let scope = subset_decoded.manifest.scope.clone();
    let train_sha = sha_for_file_id(&subset_files, "file-1a");
    let resolved = resolver
        .resolve(
            &scope,
            &request("ex-1", Side::Left, "file-1a", &train_sha, None),
        )
        .expect("train content should resolve from subset originals");
    assert_eq!(resolved.bytes, b"abc");
    assert_eq!(resolved.scope_id, "package-auth-1");
    let excerpt = resolver
        .resolve(
            &scope,
            &request(
                "ex-1",
                Side::Left,
                "file-1a",
                &train_sha,
                Some(ByteRange {
                    start_byte: 1,
                    end_byte: 3,
                }),
            ),
        )
        .unwrap();
    assert_eq!(excerpt.bytes, b"bc");
    assert_eq!((excerpt.start_byte, excerpt.end_byte), (1, 3));
    assert_eq!(excerpt.content_sha256, train_sha);

    // Test access from development mode is denied and never falls back to the
    // full package; identifiers from that withheld row are unknown here.
    let denied = resolver.resolve(
        &scope,
        &request(
            "ex-3",
            Side::Left,
            "file-3a",
            &sha_for_file_id(&full_files, "file-3a"),
            None,
        ),
    );
    assert_eq!(
        denied.unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
    let log = resolver.access_log();
    assert_eq!(log.last().unwrap().decision, AccessDecision::Denied);
    assert_eq!(log.last().unwrap().reason_code, "unknown_example");
    assert_eq!(
        resolver.verified_package_identity(),
        Some((
            "package-fixture-dev",
            "1.1.0",
            subset_decoded.digests.package_sha256.as_str()
        ))
    );
}

#[test]
fn projected_bundle_rejects_tampered_maps_preserved_proof_and_binding() {
    let files = build_full_files();
    let bundle = project_package_to_bundle(&files, PackageProjectionMode::FullEvaluation).unwrap();

    let mut changed = bundle.clone();
    changed.metadata.get_mut("ex-1").unwrap().synthetic = true;
    assert_eq!(
        changed.verify_split_proof_hashes().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );
    assert_eq!(
        verify_projected_bundle_against_package(&changed, &files).unwrap_err(),
        DatasetError::InvalidInput("projection_does_not_match_original_package")
    );

    let mut changed_strata = bundle.clone();
    changed_strata.strata.get_mut("ex-1").unwrap().language = Some("en".to_owned());
    assert_eq!(
        changed_strata.verify_split_proof_hashes().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );

    let mut changed_adj = bundle.clone();
    changed_adj
        .adjudications
        .get_mut("adj-1")
        .unwrap()
        .rationale
        .push_str(" changed");
    assert_eq!(
        changed_adj.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );

    let mut changed_manifest = bundle.clone();
    changed_manifest.content_manifest.entries[0].byte_length += 1;
    assert_eq!(
        changed_manifest.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );

    let mut changed_scope = bundle.clone();
    changed_scope.scope.scope_id = "other-scope".to_owned();
    assert_eq!(
        changed_scope.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );

    // A preserved proof mutation breaks both the digest binding and identity.
    let mut changed_proof = bundle.clone();
    changed_proof
        .split_proof
        .blocked_or_unsupported_strata
        .push("language".to_owned());
    assert_eq!(
        changed_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_preserved_proof_mismatch")
    );

    // Binding tampering is rejected even with an otherwise intact bundle.
    let mut bad_package_hash = bundle.clone();
    bad_package_hash
        .package_projection
        .as_mut()
        .unwrap()
        .package_sha256 = "a".repeat(64);
    assert_eq!(
        bad_package_hash.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_identity_mismatch")
    );
    let mut bad_proof_hash = bundle.clone();
    bad_proof_hash
        .package_projection
        .as_mut()
        .unwrap()
        .split_proof_sha256 = "b".repeat(64);
    assert_eq!(
        bad_proof_hash.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_preserved_proof_mismatch")
    );
    let mut bad_digest = bundle.clone();
    bad_digest
        .package_projection
        .as_mut()
        .unwrap()
        .exchange_sha256 = "c".repeat(64);
    assert_eq!(
        bad_digest.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_proof_digest_mismatch")
    );
    let mut bad_source = bundle.clone();
    bad_source
        .package_projection
        .as_mut()
        .unwrap()
        .source_package_sha256 = Some("d".repeat(64));
    assert_eq!(
        bad_source.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_source_hash_mismatch")
    );
    let mut bad_version = bundle.clone();
    bad_version
        .package_projection
        .as_mut()
        .unwrap()
        .projection_version = "other/v1".to_owned();
    assert_eq!(
        bad_version.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_projection_version")
    );
    let mut bad_mode = bundle.clone();
    bad_mode
        .package_projection
        .as_mut()
        .unwrap()
        .projection_mode = PackageProjectionMode::DevelopmentOnly;
    assert_eq!(
        bad_mode.validate().unwrap_err(),
        DatasetError::InvalidInput("projection_mode_package_kind_mismatch")
    );

    // Different original package bytes do not verify against this bundle.
    let mut altered_files = files.clone();
    altered_files.insert("exchange.json".to_owned(), {
        let mut bytes = files["exchange.json"].clone();
        bytes.push(b' ');
        bytes
    });
    assert!(verify_projected_bundle_against_package(&bundle, &altered_files).is_err());

    // A non-projected standalone bundle cannot verify as projected.
    let fixture = full_fixture();
    let direct = EvaluationBundle {
        bundle_id: "standalone".to_owned(),
        bundle_version: "1.0.0".to_owned(),
        scope: fixture.manifest.scope.clone(),
        ontology_version: fixture.manifest.ontology_version.clone(),
        policy_version: fixture.proof.policy_version.clone(),
        seed: fixture.proof.seed.clone(),
        exchange: fixture.exchange.clone(),
        metadata: BTreeMap::new(),
        adjudications: BTreeMap::new(),
        strata: BTreeMap::new(),
        calibration_partition: BTreeMap::new(),
        split_proof: fixture.proof.clone(),
        content_manifest: fixture.content_manifest.clone(),
        package_projection: None,
    };
    assert_eq!(
        verify_projected_bundle_against_package(&direct, &files).unwrap_err(),
        DatasetError::InvalidInput("bundle_not_projected_from_package")
    );
}

#[test]
fn package_verified_resolver_enforces_scope_side_file_and_original_bytes() {
    let files = build_full_files();
    let (bundle, mut resolver) =
        project_package_to_bundle_and_resolver(&files, PackageProjectionMode::FullEvaluation)
            .unwrap();
    let scope = bundle.scope.clone();
    let sha = |file_id: &str| sha_for_file_id(&files, file_id);

    let full = resolver
        .resolve(
            &scope,
            &request("ex-1", Side::Right, "file-1b", &sha("file-1b"), None),
        )
        .unwrap();
    assert_eq!(full.bytes, b"def");
    assert_eq!((full.start_byte, full.end_byte), (0, 3));
    assert_eq!(full.content_sha256, sha("file-1b"));
    assert_eq!(full.example_id, "ex-1");
    assert_eq!(full.side, Side::Right);
    let excerpt = resolver
        .resolve(
            &scope,
            &request(
                "ex-1",
                Side::Right,
                "file-1b",
                &sha("file-1b"),
                Some(ByteRange {
                    start_byte: 0,
                    end_byte: 2,
                }),
            ),
        )
        .unwrap();
    assert_eq!(excerpt.bytes, b"de");
    assert_eq!((excerpt.start_byte, excerpt.end_byte), (0, 2));

    // A file owned by the other side/submission is never served on this side.
    assert_eq!(
        resolver
            .resolve(
                &scope,
                &request("ex-1", Side::Right, "file-1a", &sha("file-1a"), None),
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_content_file")
    );
    assert_eq!(
        resolver
            .resolve(
                &scope,
                &request("ex-1", Side::Left, "missing", &sha("file-1a"), None),
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_content_file")
    );
    assert_eq!(
        resolver
            .resolve(
                &scope,
                &request("ex-9", Side::Left, "file-1a", &sha("file-1a"), None),
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
    assert_eq!(
        resolver
            .resolve(
                &scope,
                &request("ex-1", Side::Left, "file-1a", &sha("file-2a"), None),
            )
            .unwrap_err(),
        DatasetError::InvalidInput("content_hash_mismatch")
    );
    for range in [
        ByteRange {
            start_byte: 2,
            end_byte: 2,
        },
        ByteRange {
            start_byte: 3,
            end_byte: 2,
        },
        ByteRange {
            start_byte: 0,
            end_byte: 4,
        },
    ] {
        assert_eq!(
            resolver
                .resolve(
                    &scope,
                    &request("ex-1", Side::Left, "file-1a", &sha("file-1a"), Some(range),),
                )
                .unwrap_err(),
            DatasetError::InvalidInput("invalid_requested_range")
        );
    }

    // Active scope must cover the package assignment and cohorts.
    let mut wrong_assignment = scope.clone();
    wrong_assignment.assignment_id = "other-assignment".to_owned();
    assert_eq!(
        resolver
            .resolve(
                &wrong_assignment,
                &request("ex-1", Side::Left, "file-1a", &sha("file-1a"), None),
            )
            .unwrap_err(),
        DatasetError::Unauthorized
    );
    let mut missing_cohort = scope.clone();
    missing_cohort.cohort_ids = vec!["cohort-z".to_owned()];
    assert_eq!(
        resolver
            .resolve(
                &missing_cohort,
                &request("ex-1", Side::Left, "file-1a", &sha("file-1a"), None),
            )
            .unwrap_err(),
        DatasetError::Unauthorized
    );

    let log = resolver.access_log();
    assert!(log.len() >= 9);
    assert!(
        log.iter()
            .any(|entry| entry.decision == AccessDecision::Denied)
    );
    let log_debug = format!("{:?}", log);
    assert!(!log_debug.contains("abc"));
    assert!(!log_debug.contains("def"));
    assert!(!log_debug.contains("de\""));

    // Raw byte tamper is rejected before anything is served.
    let mut tampered = files.clone();
    let original = tampered.get_mut("content/ex-1-left.txt").unwrap();
    assert_eq!(original.as_slice(), b"abc");
    original[0] = b'z';
    assert_eq!(
        project_package_to_bundle(&tampered, PackageProjectionMode::FullEvaluation).unwrap_err(),
        DatasetError::InvalidInput("digest_mismatch")
    );
    assert!(
        InMemoryAuthorizedContentResolver::from_package_files(
            &tampered,
            PackageProjectionMode::FullEvaluation
        )
        .is_err()
    );

    // Resealed with changed bytes, the manifest hash/length gate fails closed.
    let fixture = full_fixture();
    let mut changed_originals = fixture.originals.clone();
    changed_originals.insert("content/ex-1-left.txt".to_owned(), b"xyz".to_vec());
    assert_eq!(
        build_full_package_files(
            &fixture.manifest,
            &fixture.annotations,
            &fixture.companion,
            &fixture.content_manifest,
            &fixture.exchange,
            &fixture.proof,
            &[],
            &changed_originals,
        )
        .unwrap_err(),
        DatasetError::InvalidInput("content_hash_mismatch")
    );
}
