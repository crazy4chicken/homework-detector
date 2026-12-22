use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use homework_datasets::{
    Adjudication, AuthorizedContentResolver, ByteRange, CalibrationPart,
    ConflictResolutionRecord, ContentManifest, ContentManifestEntry, ContentRequest,
    DatasetError, DatasetScope, DatasetSplitExchange, DeterministicGroupedSplitter,
    ExampleStratum, HardNegativeClass, HeldOutInput, HeldOutUnitKind, IngestedDataset, Label,
    LabeledExample, LeakageUnit, LeakageUnitKind, MAX_DECODED_BYTES_PER_FILE,
    PackageAnnotationRecord, PackageCompanionRecord, PackageDigestManifest, PackageFileReference,
    PackageKind, PackageManifest, PackageProjectionMode, PackageSubmission, Side, Split,
    SplitExample, SplitPolicy, SplitProof, SupportingSpan, annotations_to_json_string,
    build_development_subset_files, build_full_package_files, companion_metadata_to_json_string,
    decode_annotations_json, decode_companion_metadata_json, decode_content_manifest_json,
    decode_exchange_json, decode_full_package_files, decode_package_files,
    decode_package_manifest, decode_split_proof_json, project_decoded_package,
    project_development_package_files, project_package_files, read_package_files,
    validate_annotations_and_companion, validate_annotations_and_companion_with_resolutions,
    validate_conflict_resolutions, validate_content_manifest, validate_package_records,
    verify_package_digests, write_package_files,
};

const SHA_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SHA_HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
const SHA_NON_UTF8: &str = "b3d510ef04275ca8e698e5b3cbb0ece3949ef9252f0cdc839e9ee347409a2209";

fn authorization() -> DatasetScope {
    DatasetScope {
        assignment_id: "assignment-1".to_owned(),
        cohort_ids: vec!["cohort-a".to_owned()],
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
        schema_version: "3".to_owned(),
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
fn manifest_requires_lean_schema_version_and_kind_pairing() {
    for legacy in ["datasets-package/1", "1", "2", "3.0", ""] {
        let mut wrong_schema = valid_manifest();
        wrong_schema.schema_version = legacy.to_owned();
        let expected = if legacy.is_empty() {
            DatasetError::InvalidInput("missing_schema_version")
        } else {
            DatasetError::InvalidInput("invalid_package_schema_version")
        };
        assert_eq!(wrong_schema.validate().unwrap_err(), expected, "{legacy}");
    }
    let mut wrong_kind = valid_manifest();
    wrong_kind.package_kind = PackageKind::DevelopmentSubset;
    assert_eq!(
        wrong_kind.validate().unwrap_err(),
        DatasetError::InvalidInput("invalid_package_schema_version")
    );
    let mut subset_manifest = valid_manifest();
    subset_manifest.package_kind = PackageKind::DevelopmentSubset;
    subset_manifest.schema_version = "2".to_owned();
    assert!(subset_manifest.validate().is_ok());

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
            leakage_units: Vec::new(),
            stratum: ExampleStratum::default(),
            calibration_part: Some(CalibrationPart::Fit),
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
    assert!(json.starts_with("{\"schema_version\":\"3\","));
    assert!(json.contains("\"package_version\":\"1.0.0\",\"package_kind\":\"full\","));
    assert!(json.contains("\"package_id\":\"package-fixture-1\""));
    assert!(json.contains(
        "\"scope\":{\"assignment_id\":\"assignment-1\",\"cohort_ids\":[\"cohort-a\"]},"
    ));
    assert!(!json.contains("scope_id"));
    assert!(!json.contains("cross_cohort_authorized"));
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
    assert!(json.find("\"conflict_key\":\"a-pair\"").unwrap()
            < json.find("\"conflict_key\":\"z-pair\"").unwrap()
    );
    assert!(!json.contains("adjudicator"));
    assert!(!json.contains("adjudicated_on"));
    assert!(!json.contains("resolving_adjudicator"));
    assert!(!json.contains("resolved_on"));
    assert!(json.contains(
        "\"adj-1\":{\"adjudication_id\":\"adj-1\",\"left_id\":\"submission-1\",\"right_id\":\"submission-2\",\"group_id\":null,\"label\":\"copying_positive\",\"hard_negative_class\":null,\"definition_version\":\"homework-ontology/1\",\"rationale\":"
    ));
    assert!(json.contains(
        "\"conflict_resolutions\":[{\"conflict_key\":\"a-pair\",\"prior_adjudication_ids\":[\"a-old\",\"z-old\"],\"resolved_adjudication_id\":\"adj-1\",\"resolved_label\":\"copying_positive\",\"definition_version\":\"homework-ontology/1\",\"rationale\":"
    ));
}

#[test]
fn companion_metadata_json_serializes_lean_fields() {
    let json = companion_metadata_to_json_string(&valid_companion());
    assert!(json.starts_with("{\"ex-1\":{"));
    assert!(json.contains(
        "\"hard_negative_class\":null,\"synthetic\":false,\"adjudication_id\":\"adj-1\",\"component_id\":\"component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a\",\"leakage_units\":[],\"stratum\":{\"modality\":null,\"language\":null,\"length_regime\":null,\"cohort_size_regime\":null,\"group_size_regime\":null,\"assignment_family\":null},\"calibration_part\":\"fit\""
    ));
    assert!(!json.contains("generation_provenance"));
}

const COMPONENT_EX_1: &str =
    "component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a";
const COMPONENT_EX_2: &str =
    "component-7315ef0c6934aba9b6998f38cd502191f786f78a71a8ea89e50f602047e89589";
const COMPONENT_EX_3: &str =
    "component-9827eb2165babc350e10ae70fc0a7a6679f462231fe69b39f48ffbf4c16520e5";

#[derive(Clone)]
struct FullFixture {
    manifest: PackageManifest,
    annotations: BTreeMap<String, PackageAnnotationRecord>,
    companion: BTreeMap<String, PackageCompanionRecord>,
    content_manifest: ContentManifest,
    exchange: DatasetSplitExchange,
    proof: SplitProof,
    originals: BTreeMap<String, Vec<u8>>,
}

fn sha256_of(bytes: &[u8]) -> String {
    let mut artifacts: BTreeMap<String, Vec<u8>> = PackageDigestManifest::REQUIRED_ARTIFACTS
        .iter()
        .map(|name| ((*name).to_owned(), Vec::new()))
        .collect();
    artifacts.insert("content/probe".to_owned(), bytes.to_vec());
    PackageDigestManifest::from_artifact_bytes("probe", "0", &artifacts)
        .expect("probe bytes should hash")
        .entries["content/probe"]
        .clone()
}

fn rehash_fixture_proof(
    fixture: &mut FullFixture,
    resolutions: &[ConflictResolutionRecord],
) {
    fixture.proof.exchange_sha256 = sha256_of(fixture.exchange.to_json_string().as_bytes());
    fixture.proof.metadata_sha256 =
        sha256_of(companion_metadata_to_json_string(&fixture.companion).as_bytes());
    fixture.proof.adjudication_sha256 = sha256_of(
        annotations_to_json_string(
            &fixture.manifest.ontology_version,
            &fixture.annotations,
            resolutions,
        )
        .as_bytes(),
    );
    fixture.proof.content_manifest_sha256 =
        sha256_of(fixture.content_manifest.to_json_string().as_bytes());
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
                leakage_units: Vec::new(),
                stratum: ExampleStratum::default(),
                calibration_part: (splits[index] == Split::Calibration)
                    .then_some(CalibrationPart::Fit),
            },
        );
    }
    submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
    let manifest = PackageManifest {
        package_id: "package-fixture-1".to_owned(),
        package_version: "1.0.0".to_owned(),
        schema_version: "3".to_owned(),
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
        held_out_unit_kind: None,
        held_out_example_ids: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: "split-proof/1.0.0".to_owned(),
        package_kind: PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    let mut fixture = FullFixture {
        manifest,
        annotations,
        companion,
        content_manifest: ContentManifest {
            entries: content_entries,
        },
        exchange,
        proof,
        originals,
    };
    rehash_fixture_proof(&mut fixture, &[]);
    fixture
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
    assert_eq!(decoded_proof.held_out_unit_kind, None);
    assert_eq!(decoded_proof.held_out_example_ids, None);
    assert_eq!(
        decoded_proof.metadata_sha256,
        verified.entries["companion_metadata.json"]
    );
    assert_eq!(
        decoded_proof.adjudication_sha256,
        verified.entries["annotations.json"]
    );
    assert_eq!(
        decoded_proof.content_manifest_sha256,
        verified.entries["content_manifest.json"]
    );
    let proof_json = std::str::from_utf8(&files["split_proof.json"]).unwrap();
    assert!(proof_json.contains("\"held_out_unit_kind\":null,\"held_out_example_ids\":null,"));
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
    assert_eq!(decoded_subset.manifest.schema_version, "2");
    assert_eq!(decoded_subset.manifest.package_id, "package-fixture-subset");
    assert_eq!(decoded_subset.split_proof.held_out_unit_kind, None);
    assert_eq!(decoded_subset.split_proof.held_out_example_ids, None);
    let subset_proof_json = std::str::from_utf8(&subset["split_proof.json"]).unwrap();
    assert!(!subset_proof_json.contains("held_out_example_ids"));
    assert_eq!(
        decoded_subset.split_proof.source_package_sha256,
        Some(verified.package_sha256.clone())
    );
    assert_eq!(
        decoded_subset.split_proof.source_split_proof_sha256,
        Some(verified.entries["split_proof.json"].clone())
    );
    assert!(
        decoded_subset
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    assert!(
        decoded_subset
            .exchange
            .examples
            .iter()
            .all(|row| row.example_id != "ex-3")
    );
    assert!(
        decoded_subset
            .content_manifest
            .entries
            .iter()
            .all(|entry| entry.example_id != "ex-3")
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
    let files = build_fixture_with_resolutions(&full_fixture(), &[]);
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

fn validate_fixture(
    fixture: &FullFixture,
    resolutions: &[ConflictResolutionRecord],
) -> Result<(), DatasetError> {
    let mut sealed = fixture.clone();
    rehash_fixture_proof(&mut sealed, resolutions);
    validate_package_records(
        &sealed.manifest,
        &sealed.annotations,
        &sealed.companion,
        &sealed.content_manifest,
        &sealed.exchange,
        &sealed.proof,
        resolutions,
        &sealed.originals,
    )
}

fn assert_graph_rejected(result: Result<(), DatasetError>) {
    let message = format!("expected graph rejection, got {result:?}");
    assert!(
        matches!(
            result,
            Err(DatasetError::SplitLeakage)
                | Err(DatasetError::InvalidInput("component_id_mismatch"))
                | Err(DatasetError::InvalidInput("split_replay_mismatch"))
        ),
        "{message}"
    );
}

#[test]
fn hardened_package_gate_rejects_leakage_proof_scope_conflict_and_annotation_violations() {
    let base = full_fixture();
    assert_eq!(validate_fixture(&base, &[]), Ok(()));

    let mut wrong_component = full_fixture();
    wrong_component
        .companion
        .get_mut("ex-1")
        .unwrap()
        .component_id =
        "component-0000000000000000000000000000000000000000000000000000000000000000".to_owned();
    assert_eq!(
        validate_fixture(&wrong_component, &[]).unwrap_err(),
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
        validate_fixture(&hard_negative_on_positive, &[]).unwrap_err(),
        DatasetError::InvalidInput("hard_negative_on_positive_or_uncertain")
    );
    let mut orphan_annotation = full_fixture();
    let mut orphan = orphan_annotation.annotations["adj-1"].clone();
    orphan.adjudication_id = "adj-orphan".to_owned();
    orphan.supporting_spans.clear();
    orphan_annotation
        .annotations
        .insert("adj-orphan".to_owned(), orphan);
    assert!(matches!(
        validate_fixture(&orphan_annotation, &[]),
        Err(DatasetError::InvalidInput(_))
    ));

    let mut unauthorized_cross = full_fixture();
    unauthorized_cross
        .manifest
        .submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "submission-2")
        .unwrap()
        .cohort_id = "cohort-b".to_owned();
    for entry in &mut unauthorized_cross.content_manifest.entries {
        if entry.example_id == "ex-1" && entry.side == Side::Right {
            entry.cohort_id = "cohort-b".to_owned();
        }
    }
    assert_eq!(
        validate_fixture(&unauthorized_cross, &[]).unwrap_err(),
        DatasetError::Unauthorized
    );
    unauthorized_cross
        .manifest
        .scope
        .cohort_ids
        .push("cohort-b".to_owned());
    assert_eq!(validate_fixture(&unauthorized_cross, &[]), Ok(()));

    let mut shared_source_group = full_fixture();
    shared_source_group.exchange.examples[2].source_group_id =
        "group-1".to_owned();
    assert_graph_rejected(validate_fixture(&shared_source_group, &[]));

    let mut shared_submission = full_fixture();
    // Re-point ex-3 left side to submission-1's existing file so the manifest
    // content reference remains structurally valid while the submission leaks.
    let ex3_left_path = shared_submission
        .manifest
        .submissions
        .iter()
        .find(|submission| submission.submission_id == "submission-5")
        .unwrap()
        .files[0]
        .path
        .clone();
    let submission1_sha = shared_submission.manifest.submissions[0].files[0]
        .content_sha256
        .clone();
    shared_submission.exchange.examples[2].left_id = "submission-1".to_owned();
    shared_submission
        .annotations
        .get_mut("adj-3")
        .unwrap()
        .left_id = "submission-1".to_owned();
    let file_1a = shared_submission.manifest.submissions[0].files[0]
        .file_id
        .clone();
    for entry in &mut shared_submission.content_manifest.entries {
        if entry.example_id == "ex-3" && entry.side == Side::Left {
            entry.file_id = file_1a.clone();
            entry.content_sha256 = submission1_sha.clone();
        }
    }
    shared_submission
        .manifest
        .submissions
        .retain(|submission| submission.submission_id != "submission-5");
    shared_submission.originals.remove(&ex3_left_path);
    shared_submission
        .annotations
        .get_mut("adj-3")
        .unwrap()
        .supporting_spans[0] = SupportingSpan {
        side: Side::Left,
        file_id: file_1a,
        content_sha256: submission1_sha,
        start_byte: 0,
        end_byte: 3,
    };
    assert_graph_rejected(validate_fixture(&shared_submission, &[]));

    let mut conflicting_pair = full_fixture();
    conflicting_pair.exchange.examples[1].left_id = "submission-1".to_owned();
    conflicting_pair.exchange.examples[1].right_id = "submission-2".to_owned();
    conflicting_pair.exchange.examples[1].source_group_id =
        "group-1".to_owned();
    let first_left = conflicting_pair.annotations["adj-1"].supporting_spans[0].clone();
    let first_right = conflicting_pair.annotations["adj-1"].supporting_spans[1].clone();
    for entry in &mut conflicting_pair.content_manifest.entries {
        if entry.example_id == "ex-2" && entry.side == Side::Left {
            entry.file_id = first_left.file_id.clone();
            entry.content_sha256 = first_left.content_sha256.clone();
        }
        if entry.example_id == "ex-2" && entry.side == Side::Right {
            entry.file_id = first_right.file_id.clone();
            entry.content_sha256 = first_right.content_sha256.clone();
        }
    }
    let second_annotation = conflicting_pair.annotations.get_mut("adj-2").unwrap();
    second_annotation.left_id = "submission-1".to_owned();
    second_annotation.right_id = "submission-2".to_owned();
    second_annotation.supporting_spans = vec![first_left, first_right];
    assert_eq!(
        validate_fixture(&conflicting_pair, &[]).unwrap_err(),
        DatasetError::InvalidInput("conflicting_pair_labels")
    );
}

const ROOT_ARTIFACTS: [&str; 7] = [
    "manifest.json",
    "annotations.json",
    "companion_metadata.json",
    "content_manifest.json",
    "exchange.json",
    "split_proof.json",
    "digests.json",
];

fn original_files_from_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .filter(|(path, _)| !ROOT_ARTIFACTS.contains(&path.as_str()))
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect()
}

fn reseal_package_files(
    files: &BTreeMap<String, Vec<u8>>,
    package_id: &str,
    package_version: &str,
) -> BTreeMap<String, Vec<u8>> {
    let mut rewritten: BTreeMap<String, Vec<u8>> = files
        .iter()
        .filter(|(path, _)| path.as_str() != "digests.json")
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    let digest = PackageDigestManifest::from_artifact_bytes(package_id, package_version, &rewritten)
        .expect("rewritten package artifacts should digest");
    rewritten.insert(
        "digests.json".to_owned(),
        digest.to_json_string().into_bytes(),
    );
    rewritten
}

#[test]
fn package_validation_rejects_conflicting_labels_and_partition_proof_mismatch() {
    let manifest = two_submission_manifest();
    let mut exchange = calibration_exchange();
    let mut second = exchange.examples[0].clone();
    second.example_id = "ex-2".to_owned();
    second.label = Label::UnrelatedNegative;
    exchange.examples.push(second);
    let mut companion = valid_companion();
    let mut second_record = companion.get("ex-1").unwrap().clone();
    second_record.adjudication_id = "adj-2".to_owned();
    companion.insert("ex-2".to_owned(), second_record);
    let mut annotations = valid_annotations();
    let mut second_annotation = annotations.get("adj-1").unwrap().clone();
    second_annotation.adjudication_id = "adj-2".to_owned();
    second_annotation.label = Label::UnrelatedNegative;
    annotations.insert("adj-2".to_owned(), second_annotation);
    assert_eq!(
        validate_annotations_and_companion(&manifest, &exchange, &companion, &annotations)
            .unwrap_err(),
        DatasetError::InvalidInput("conflicting_pair_labels")
    );

    let files = projection_package_files();
    let decoded = decode_package_files(&files).unwrap();
    let originals = original_files_from_package_files(&files);
    let validate_decoded = |decoded: &homework_datasets::DecodedPackage| {
        validate_package_records(
            &decoded.manifest,
            &decoded.annotations,
            &decoded.companion,
            &decoded.content_manifest,
            &decoded.exchange,
            &decoded.split_proof,
            &decoded.conflict_resolutions,
            &originals,
        )
    };
    assert_eq!(validate_decoded(&decoded), Ok(()));

    let mut wrong_part = decoded.clone();
    wrong_part
        .companion
        .get_mut("ex-cal")
        .unwrap()
        .calibration_part = Some(CalibrationPart::Check);
    assert!(matches!(
        validate_decoded(&wrong_part),
        Err(DatasetError::InvalidInput(_)) | Err(DatasetError::SplitLeakage)
    ));
    let mut missing_part = decoded.clone();
    missing_part
        .companion
        .get_mut("ex-cal")
        .unwrap()
        .calibration_part = None;
    assert_eq!(
        validate_decoded(&missing_part).unwrap_err(),
        DatasetError::InvalidInput("missing_calibration_part")
    );
    let mut wrong_component = decoded.clone();
    wrong_component
        .companion
        .get_mut("ex-train")
        .unwrap()
        .component_id =
        "component-0000000000000000000000000000000000000000000000000000000000000000".to_owned();
    assert_eq!(
        validate_decoded(&wrong_component).unwrap_err(),
        DatasetError::InvalidInput("component_id_mismatch")
    );
}

const SHA_A: &str = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
const SHA_UPPER_A: &str = "559aead08264d5795d3909718cdd05abd49572e84fe55590eef31a88a08fdffd";
const SHA_VECTOR: &str = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
const SHA_ALPHA_BETA: &str = "7665e7b94c02d23ed7338c3ae2c44ebf04e43370e61de907b34f36fb6a42b13b";
const PROJECTION_COMPONENT_TRAIN: &str =
    "component-94b4c82dd2d77b7e85e391dd8c7f32b890e1d88a319a8a9248acfcad101998f8";
const PROJECTION_COMPONENT_CAL: &str =
    "component-69f683c018ab9fc3a15a1d5251b059170ac0a2b07307268048d0ba54aef1d6e2";
const PROJECTION_COMPONENT_TEST: &str =
    "component-4992d01e0d45accd391ff40d1b1c04e599bd6cc0044d09ded8efdd7418d25f74";

fn projection_package_files() -> BTreeMap<String, Vec<u8>> {
    let originals = BTreeMap::from([
        ("content/train-left.txt".to_owned(), b"abc".to_vec()),
        ("content/train-right.txt".to_owned(), b"hello".to_vec()),
        ("content/cal-left.txt".to_owned(), b"a".to_vec()),
        ("content/cal-right.txt".to_owned(), b"A".to_vec()),
        (
            "content/test-left.txt".to_owned(),
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec(),
        ),
        (
            "content/test-right.txt".to_owned(),
            b"alpha beta gamma delta".to_vec(),
        ),
    ]);
    let file = |file_id: &str, path: &str, sha: &str, byte_length: u64| PackageFileReference {
        file_id: file_id.to_owned(),
        path: path.to_owned(),
        media_type: "text".to_owned(),
        encoding: "utf-8".to_owned(),
        byte_length,
        content_sha256: sha.to_owned(),
    };
    let submission =
        |submission_id: &str, file_id: &str, path: &str, sha: &str, byte_length: u64| {
            PackageSubmission {
                submission_id: submission_id.to_owned(),
                author_key: None,
                cohort_id: "cohort-a".to_owned(),
                assignment_id: "assignment-1".to_owned(),
                files: vec![file(file_id, path, sha, byte_length)],
            }
        };
    let manifest = PackageManifest {
        package_id: "package-projection-1".to_owned(),
        package_version: "2.0.0".to_owned(),
        schema_version: "3".to_owned(),
        package_kind: PackageKind::Full,
        ontology_version: "homework-ontology/1".to_owned(),
        scope: authorization(),
        submissions: vec![
            submission(
                "sub-train-left",
                "file-train-left",
                "content/train-left.txt",
                SHA_ABC,
                3,
            ),
            submission(
                "sub-train-right",
                "file-train-right",
                "content/train-right.txt",
                SHA_HELLO,
                5,
            ),
            submission(
                "sub-cal-left",
                "file-cal-left",
                "content/cal-left.txt",
                SHA_A,
                1,
            ),
            submission(
                "sub-cal-right",
                "file-cal-right",
                "content/cal-right.txt",
                SHA_UPPER_A,
                1,
            ),
            submission(
                "sub-test-left",
                "file-test-left",
                "content/test-left.txt",
                SHA_VECTOR,
                56,
            ),
            submission(
                "sub-test-right",
                "file-test-right",
                "content/test-right.txt",
                SHA_ALPHA_BETA,
                22,
            ),
        ],
    };
    let exchange = DatasetSplitExchange {
        examples: vec![
            SplitExample {
                example_id: "ex-cal".to_owned(),
                left_id: "sub-cal-left".to_owned(),
                right_id: "sub-cal-right".to_owned(),
                label: Label::CopyingPositive,
                split: Split::Calibration,
                source_group_id: "group-cal".to_owned(),
            },
            SplitExample {
                example_id: "ex-test".to_owned(),
                left_id: "sub-test-left".to_owned(),
                right_id: "sub-test-right".to_owned(),
                label: Label::UnrelatedNegative,
                split: Split::Test,
                source_group_id: "group-test".to_owned(),
            },
            SplitExample {
                example_id: "ex-train".to_owned(),
                left_id: "sub-train-left".to_owned(),
                right_id: "sub-train-right".to_owned(),
                label: Label::SharedSourceNegative,
                split: Split::Train,
                source_group_id: "group-train".to_owned(),
            },
        ],
    };
    let annotation = |adjudication_id: &str,
                      left_id: &str,
                      right_id: &str,
                      label: Label,
                      hard_negative_class: Option<HardNegativeClass>,
                      left_file: &str,
                      left_sha: &str,
                      right_file: &str,
                      right_sha: &str| PackageAnnotationRecord {
        adjudication_id: adjudication_id.to_owned(),
        left_id: left_id.to_owned(),
        right_id: right_id.to_owned(),
        group_id: None,
        label,
        hard_negative_class,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: "Synthetic package projection fixture.".to_owned(),
        supporting_spans: vec![
            SupportingSpan {
                side: Side::Left,
                file_id: left_file.to_owned(),
                content_sha256: left_sha.to_owned(),
                start_byte: 0,
                end_byte: 1,
            },
            SupportingSpan {
                side: Side::Right,
                file_id: right_file.to_owned(),
                content_sha256: right_sha.to_owned(),
                start_byte: 0,
                end_byte: 1,
            },
        ],
    };
    let annotations = BTreeMap::from([
        (
            "adj-train".to_owned(),
            annotation(
                "adj-train",
                "sub-train-left",
                "sub-train-right",
                Label::SharedSourceNegative,
                Some(HardNegativeClass::StarterFileOrTemplate),
                "file-train-left",
                SHA_ABC,
                "file-train-right",
                SHA_HELLO,
            ),
        ),
        (
            "adj-cal".to_owned(),
            annotation(
                "adj-cal",
                "sub-cal-left",
                "sub-cal-right",
                Label::CopyingPositive,
                None,
                "file-cal-left",
                SHA_A,
                "file-cal-right",
                SHA_UPPER_A,
            ),
        ),
        (
            "adj-test".to_owned(),
            annotation(
                "adj-test",
                "sub-test-left",
                "sub-test-right",
                Label::UnrelatedNegative,
                None,
                "file-test-left",
                SHA_VECTOR,
                "file-test-right",
                SHA_ALPHA_BETA,
            ),
        ),
    ]);
    let companion = BTreeMap::from([
        (
            "ex-train".to_owned(),
            PackageCompanionRecord {
                hard_negative_class: Some(HardNegativeClass::StarterFileOrTemplate),
                synthetic: false,
                adjudication_id: "adj-train".to_owned(),
                component_id: PROJECTION_COMPONENT_TRAIN.to_owned(),
                leakage_units: Vec::new(),
                stratum: ExampleStratum {
                    modality: Some("text".to_owned()),
                    ..ExampleStratum::default()
                },
                calibration_part: None,
            },
        ),
        (
            "ex-cal".to_owned(),
            PackageCompanionRecord {
                hard_negative_class: None,
                synthetic: false,
                adjudication_id: "adj-cal".to_owned(),
                component_id: PROJECTION_COMPONENT_CAL.to_owned(),
                leakage_units: Vec::new(),
                stratum: ExampleStratum::default(),
                calibration_part: Some(CalibrationPart::Fit),
            },
        ),
        (
            "ex-test".to_owned(),
            PackageCompanionRecord {
                hard_negative_class: None,
                synthetic: false,
                adjudication_id: "adj-test".to_owned(),
                component_id: PROJECTION_COMPONENT_TEST.to_owned(),
                leakage_units: Vec::new(),
                stratum: ExampleStratum::default(),
                calibration_part: None,
            },
        ),
    ]);
    let content_entry =
        |example_id: &str, side: Side, file_id: &str, sha: &str, byte_length: u64| {
            ContentManifestEntry {
                example_id: example_id.to_owned(),
                side,
                file_id: file_id.to_owned(),
                cohort_id: "cohort-a".to_owned(),
                content_sha256: sha.to_owned(),
                byte_length,
            }
        };
    let content_manifest = ContentManifest {
        entries: vec![
            content_entry("ex-train", Side::Left, "file-train-left", SHA_ABC, 3),
            content_entry("ex-train", Side::Right, "file-train-right", SHA_HELLO, 5),
            content_entry("ex-cal", Side::Left, "file-cal-left", SHA_A, 1),
            content_entry("ex-cal", Side::Right, "file-cal-right", SHA_UPPER_A, 1),
            content_entry("ex-test", Side::Left, "file-test-left", SHA_VECTOR, 56),
            content_entry(
                "ex-test",
                Side::Right,
                "file-test-right",
                SHA_ALPHA_BETA,
                22,
            ),
        ],
    };
    let proof = SplitProof {
        policy_version: "grouped-split/1".to_owned(),
        seed: "projection-seed-7".to_owned(),
        ontology_version: "homework-ontology/1".to_owned(),
        near_duplicate_version: "homework-datasets/near-duplicate/v1".to_owned(),
        held_out_unit_kind: None,
        held_out_example_ids: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: "split-proof/2.0.0".to_owned(),
        package_kind: PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    build_full_package_files(
        &manifest,
        &annotations,
        &companion,
        &content_manifest,
        &exchange,
        &proof,
        &[],
        &originals,
    )
    .expect("projection fixture package should build")
}

fn content_request(
    example_id: &str,
    side: Side,
    file_id: &str,
    expected_content_sha256: &str,
) -> ContentRequest {
    ContentRequest {
        example_id: example_id.to_owned(),
        side,
        file_id: file_id.to_owned(),
        expected_content_sha256: expected_content_sha256.to_owned(),
        requested_range: None,
    }
}

#[test]
fn package_projection_preserves_original_proof_and_verified_resolver() {
    let files = projection_package_files();
    let decoded = decode_package_files(&files).unwrap();
    let projected =
        project_decoded_package(&files, &decoded, PackageProjectionMode::IncludedSplits).unwrap();
    assert_eq!(projected.verify_linked_projection(), Ok(()));
    let (bundle, mut resolver) = projected.into_parts();
    assert_eq!(bundle.bundle_id, decoded.manifest.package_id);
    assert_eq!(bundle.bundle_version, decoded.manifest.package_version);
    assert_eq!(bundle.split_proof, decoded.split_proof);
    assert_eq!(bundle.exchange, decoded.exchange);
    assert_eq!(bundle.content_manifest, decoded.content_manifest);
    let projection = bundle
        .package_projection
        .as_ref()
        .expect("linked projection");
    assert_eq!(
        projection.projection_version,
        "homework-datasets/evaluation-projection/v1"
    );
    assert_eq!(
        projection.package_binding.package_id,
        decoded.manifest.package_id
    );
    assert_eq!(
        projection.package_binding.package_sha256,
        decoded.digests.package_sha256
    );
    assert_eq!(
        projection.package_binding.split_proof_sha256,
        decoded.digests.entries["split_proof.json"]
    );
    assert_eq!(
        projection.package_binding.artifact_digests.exchange_sha256,
        decoded.split_proof.exchange_sha256
    );
    assert_eq!(
        projection.package_binding.artifact_digests.metadata_sha256,
        decoded.split_proof.metadata_sha256
    );
    assert_eq!(bundle.verify_linked_projection(), Ok(()));
    assert_eq!(bundle.verify_split_proof_hashes(), Ok(()));
    assert_eq!(
        bundle.clone().seal().unwrap_err(),
        DatasetError::InvalidInput("cannot_seal_linked_projection_bundle")
    );

    let metadata = bundle.metadata.get("ex-train").unwrap();
    assert_eq!(
        metadata.hard_negative_class,
        Some(HardNegativeClass::StarterFileOrTemplate)
    );
    assert_eq!(metadata.component_id, PROJECTION_COMPONENT_TRAIN);
    assert_eq!(metadata.adjudication_id, "adj-train");
    assert_eq!(
        bundle.strata.get("ex-train").unwrap().modality.as_deref(),
        Some("text")
    );
    assert_eq!(
        bundle.calibration_partition.get("ex-cal"),
        Some(&CalibrationPart::Fit)
    );
    assert!(!bundle.calibration_partition.contains_key("ex-train"));
    assert!(metadata.leakage_units.is_empty());
    let adjudication = bundle.adjudications.get("adj-train").unwrap();
    assert_eq!(adjudication.definition_version, "homework-ontology/1");
    assert_eq!(adjudication.supporting_spans.len(), 2);

    let mut via_files = project_package_files(&files).unwrap();
    assert_eq!(via_files.bundle().split_proof, decoded.split_proof);
    assert_eq!(via_files.verify_linked_projection(), Ok(()));
    assert_eq!(via_files.bundle().verify_linked_projection(), Ok(()));
    let (via_bundle, via_resolver) = via_files.as_mut_parts();
    assert_eq!(via_bundle.split_proof, decoded.split_proof);
    assert!(via_resolver.access_log().is_empty());

    let auth = authorization();
    let left = resolver
        .resolve(
            &auth,
            &content_request("ex-train", Side::Left, "file-train-left", SHA_ABC),
        )
        .unwrap();
    assert_eq!(left.bytes, b"abc");
    assert_eq!(left.assignment_id, auth.assignment_id);
    assert_eq!(left.example_id, "ex-train");
    assert_eq!(left.side, Side::Left);
    assert_eq!(left.file_id, "file-train-left");
    assert_eq!(left.content_sha256, SHA_ABC);
    assert_eq!((left.start_byte, left.end_byte), (0, 3));
    let test_right = resolver
        .resolve(
            &auth,
            &content_request("ex-test", Side::Right, "file-test-right", SHA_ALPHA_BETA),
        )
        .unwrap();
    assert_eq!(test_right.bytes, b"alpha beta gamma delta");
    let excerpt = resolver
        .resolve(
            &auth,
            &ContentRequest {
                example_id: "ex-test".to_owned(),
                side: Side::Right,
                file_id: "file-test-right".to_owned(),
                expected_content_sha256: SHA_ALPHA_BETA.to_owned(),
                requested_range: Some(ByteRange {
                    start_byte: 0,
                    end_byte: 5,
                }),
            },
        )
        .unwrap();
    assert_eq!(excerpt.bytes, b"alpha");
    assert_eq!((excerpt.start_byte, excerpt.end_byte), (0, 5));

    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-train", Side::Right, "file-train-left", SHA_ABC)
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_content_file")
    );
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-train", Side::Left, "file-train-left", SHA_HELLO)
            )
            .unwrap_err(),
        DatasetError::InvalidInput("content_hash_mismatch")
    );
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-unknown", Side::Left, "file-train-left", SHA_ABC)
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &ContentRequest {
                    example_id: "ex-train".to_owned(),
                    side: Side::Left,
                    file_id: "file-train-left".to_owned(),
                    expected_content_sha256: SHA_ABC.to_owned(),
                    requested_range: Some(ByteRange {
                        start_byte: 0,
                        end_byte: 4,
                    }),
                }
            )
            .unwrap_err(),
        DatasetError::InvalidInput("invalid_requested_range")
    );
    let mut wrong_assignment = auth.clone();
    wrong_assignment.assignment_id = "assignment-2".to_owned();
    assert_eq!(
        resolver
            .resolve(
                &wrong_assignment,
                &content_request("ex-train", Side::Left, "file-train-left", SHA_ABC)
            )
            .unwrap_err(),
        DatasetError::Unauthorized
    );
    let mut wrong_cohort = auth.clone();
    wrong_cohort.cohort_ids = vec!["cohort-b".to_owned()];
    assert_eq!(
        resolver
            .resolve(
                &wrong_cohort,
                &content_request("ex-train", Side::Left, "file-train-left", SHA_ABC)
            )
            .unwrap_err(),
        DatasetError::Unauthorized
    );
}

#[test]
fn development_projection_rejects_full_and_test_rows_and_subset_omits_held_out_ids() {
    let files = projection_package_files();
    assert_eq!(
        project_development_package_files(&files).unwrap_err(),
        DatasetError::InvalidInput("full_package_in_development_projection")
    );
    let full = decode_package_files(&files).unwrap();
    assert_eq!(full.manifest.schema_version, "3");
    assert_eq!(full.split_proof.held_out_unit_kind, None);
    assert_eq!(full.split_proof.held_out_example_ids, None);
    let subset =
        build_development_subset_files(&files, "package-projection-subset", "2.0.1").unwrap();
    let decoded_subset = decode_package_files(&subset).unwrap();
    assert_eq!(decoded_subset.manifest.schema_version, "2");
    let proof = &decoded_subset.split_proof;
    assert_eq!(
        decoded_subset.manifest.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(proof.package_kind, PackageKind::DevelopmentSubset);
    assert_eq!(proof.held_out_unit_kind, None);
    assert_eq!(proof.held_out_example_ids, None);
    let subset_proof_json = std::str::from_utf8(&subset["split_proof.json"]).unwrap();
    assert!(!subset_proof_json.contains("held_out_example_ids"));
    assert_eq!(proof.policy_version, "grouped-split/1");
    assert_eq!(proof.immutable_version, "split-proof/2.0.1");
    assert_eq!(
        proof.source_package_sha256,
        Some(full.digests.package_sha256.clone())
    );
    assert_eq!(
        proof.source_split_proof_sha256,
        Some(full.digests.entries["split_proof.json"].clone())
    );

    let projected = project_development_package_files(&subset).unwrap();
    assert_eq!(projected.verify_linked_projection(), Ok(()));
    let (bundle, mut resolver) = projected.into_parts();
    assert_eq!(bundle.verify_linked_projection(), Ok(()));
    assert!(!bundle.metadata.contains_key("ex-test"));
    assert!(
        !bundle
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    );
    assert_eq!(
        bundle.metadata.get("ex-train").unwrap().leakage_units,
        Vec::new()
    );
    let projection = bundle.package_projection.as_ref().unwrap();
    assert_eq!(
        projection.package_binding.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(
        projection.package_binding.source_package_sha256,
        proof.source_package_sha256
    );

    let auth = authorization();
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-test", Side::Left, "file-test-left", SHA_VECTOR)
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-test", Side::Right, "file-test-right", SHA_ALPHA_BETA)
            )
            .unwrap_err(),
        DatasetError::InvalidInput("unknown_example")
    );
    let mut subset_with_held_out = decoded_subset.split_proof.clone();
    subset_with_held_out.held_out_example_ids = Some(vec!["ex-train".to_owned()]);
    assert_eq!(
        subset_with_held_out.validate().unwrap_err(),
        DatasetError::InvalidInput("held_out_example_ids_in_development_subset")
    );
    let mut wrong_kind_only = decoded_subset.split_proof.clone();
    wrong_kind_only.package_kind = PackageKind::Full;
    wrong_kind_only.source_package_sha256 = None;
    wrong_kind_only.source_split_proof_sha256 = None;
    wrong_kind_only.held_out_unit_kind = Some(HeldOutUnitKind::Time);
    assert_eq!(
        wrong_kind_only.validate().unwrap_err(),
        DatasetError::InvalidInput("held_out_kind_without_example_ids")
    );
    let mut wrong_ids_only = wrong_kind_only.clone();
    wrong_ids_only.held_out_unit_kind = None;
    wrong_ids_only.held_out_example_ids = Some(vec!["ex-train".to_owned()]);
    assert_eq!(
        wrong_ids_only.validate().unwrap_err(),
        DatasetError::InvalidInput("held_out_example_ids_without_kind")
    );
    assert_eq!(
        resolver
            .resolve(
                &auth,
                &content_request("ex-cal", Side::Left, "file-cal-left", SHA_A)
            )
            .unwrap()
            .bytes,
        b"a"
    );
}

#[test]
fn linked_projection_rejects_mutated_or_hidden_data() {
    let files = projection_package_files();
    let decoded = decode_package_files(&files).unwrap();
    let projected =
        project_decoded_package(&files, &decoded, PackageProjectionMode::IncludedSplits).unwrap();
    let bundle = projected.bundle().clone();
    assert_eq!(bundle.verify_linked_projection(), Ok(()));

    let mut mutated_exchange = bundle.clone();
    mutated_exchange.exchange.examples[0].source_group_id = "mutated-group".to_owned();
    assert_eq!(
        mutated_exchange.validate().unwrap_err(),
        DatasetError::InvalidInput("linked_projection_sha256_mismatch")
    );
    let mut mutated_proof = bundle.clone();
    mutated_proof.split_proof.seed = "other-seed".to_owned();
    assert_eq!(
        mutated_proof.validate().unwrap_err(),
        DatasetError::InvalidInput("linked_projection_proof_sha256_mismatch")
    );
    let mut mutated_binding = bundle.clone();
    mutated_binding
        .package_projection
        .as_mut()
        .unwrap()
        .package_binding
        .package_sha256 = SHA_HELLO.to_owned();
    assert_eq!(
        mutated_binding.validate().unwrap_err(),
        DatasetError::InvalidInput("linked_projection_sha256_mismatch")
    );
    let mut mutated_metadata = bundle.clone();
    mutated_metadata
        .metadata
        .get_mut("ex-train")
        .unwrap()
        .synthetic = true;
    assert_eq!(
        mutated_metadata.validate().unwrap_err(),
        DatasetError::InvalidInput("linked_projection_sha256_mismatch")
    );

    let mut tampered_files = files.clone();
    tampered_files
        .get_mut("content/train-left.txt")
        .unwrap()
        .push(b'x');
    assert_eq!(
        project_decoded_package(
            &tampered_files,
            &decoded,
            PackageProjectionMode::IncludedSplits
        )
        .unwrap_err(),
        DatasetError::InvalidInput("digest_mismatch")
    );
    let mut mutated_decoded = decoded.clone();
    mutated_decoded.exchange.examples[0].source_group_id = "mutated-group".to_owned();
    assert_eq!(
        project_decoded_package(
            &files,
            &mutated_decoded,
            PackageProjectionMode::IncludedSplits
        )
        .unwrap_err(),
        DatasetError::InvalidInput("projection_package_bytes_mismatch")
    );
}

fn historical_record(
    template: &PackageAnnotationRecord,
    adjudication_id: &str,
    label: Label,
    group_id: Option<&str>,
) -> PackageAnnotationRecord {
    let mut record = template.clone();
    record.adjudication_id = adjudication_id.to_owned();
    record.label = label;
    record.hard_negative_class = None;
    record.group_id = group_id.map(str::to_owned);
    record
}

struct LeanExample {
    example_id: &'static str,
    left_id: &'static str,
    right_id: &'static str,
    left_content: &'static [u8],
    right_content: &'static [u8],
    label: Label,
    hard_negative: Option<HardNegativeClass>,
    synthetic: bool,
    group_id: Option<&'static str>,
    leakage_units: Vec<LeakageUnit>,
    left_author_key: Option<&'static str>,
    right_author_key: Option<&'static str>,
}

fn lean_example(
    example_id: &'static str,
    left_id: &'static str,
    right_id: &'static str,
    left_content: &'static [u8],
    right_content: &'static [u8],
    label: Label,
) -> LeanExample {
    LeanExample {
        example_id,
        left_id,
        right_id,
        left_content,
        right_content,
        label,
        hard_negative: None,
        synthetic: false,
        group_id: None,
        leakage_units: Vec::new(),
        left_author_key: None,
        right_author_key: None,
    }
}

fn try_plan_leak_fixture(
    examples: &[LeanExample],
    seed: &str,
    held_out: Option<HeldOutInput>,
) -> Result<FullFixture, DatasetError> {
    let mut submissions: Vec<PackageSubmission> = Vec::new();
    let mut annotations: BTreeMap<String, PackageAnnotationRecord> = BTreeMap::new();
    let mut content_entries: Vec<ContentManifestEntry> = Vec::new();
    let mut originals: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    let mut dataset_examples: Vec<LabeledExample> = Vec::new();
    for spec in examples {
        let example_id = spec.example_id.to_owned();
        let left_path = format!("content/{example_id}-left.txt");
        let right_path = format!("content/{example_id}-right.txt");
        let left_file_id = format!("file-{example_id}-left");
        let right_file_id = format!("file-{example_id}-right");
        let left_sha = sha256_of(spec.left_content);
        let right_sha = sha256_of(spec.right_content);
        for (submission_id, author_key, file_id, path, bytes, sha) in [
            (
                spec.left_id,
                spec.left_author_key,
                left_file_id.clone(),
                left_path.clone(),
                spec.left_content,
                left_sha.clone(),
            ),
            (
                spec.right_id,
                spec.right_author_key,
                right_file_id.clone(),
                right_path.clone(),
                spec.right_content,
                right_sha.clone(),
            ),
        ] {
            submissions.push(PackageSubmission {
                submission_id: submission_id.to_owned(),
                author_key: author_key.map(str::to_owned),
                cohort_id: "cohort-a".to_owned(),
                assignment_id: "assignment-1".to_owned(),
                files: vec![PackageFileReference {
                    file_id: file_id.clone(),
                    path: path.clone(),
                    media_type: "text".to_owned(),
                    encoding: "utf-8".to_owned(),
                    byte_length: bytes.len() as u64,
                    content_sha256: sha.clone(),
                }],
            });
            originals.insert(path.clone(), bytes.to_vec());
            content_entries.push(ContentManifestEntry {
                example_id: example_id.clone(),
                side: if submission_id == spec.left_id {
                    Side::Left
                } else {
                    Side::Right
                },
                file_id,
                cohort_id: "cohort-a".to_owned(),
                content_sha256: sha,
                byte_length: bytes.len() as u64,
            });
        }
        let adjudication_id = format!("adj-{example_id}");
        let supporting_spans = vec![
            SupportingSpan {
                side: Side::Left,
                file_id: left_file_id,
                content_sha256: left_sha,
                start_byte: 0,
                end_byte: spec.left_content.len() as u64,
            },
            SupportingSpan {
                side: Side::Right,
                file_id: right_file_id,
                content_sha256: right_sha,
                start_byte: 0,
                end_byte: spec.right_content.len() as u64,
            },
        ];
        annotations.insert(
            adjudication_id.clone(),
            PackageAnnotationRecord {
                adjudication_id: adjudication_id.clone(),
                left_id: spec.left_id.to_owned(),
                right_id: spec.right_id.to_owned(),
                group_id: spec.group_id.map(str::to_owned),
                label: spec.label,
                hard_negative_class: spec.hard_negative,
                definition_version: "homework-ontology/1".to_owned(),
                rationale: "Synthetic lean package fixture annotation.".to_owned(),
                supporting_spans: supporting_spans.clone(),
            },
        );
        let mut effective_units: BTreeSet<LeakageUnit> =
            spec.leakage_units.iter().cloned().collect();
        for author_key in [spec.left_author_key, spec.right_author_key]
            .into_iter()
            .flatten()
        {
            if !author_key.is_empty() {
                effective_units.insert(LeakageUnit {
                    kind: LeakageUnitKind::Author,
                    id: author_key.to_owned(),
                });
            }
        }
        dataset_examples.push(LabeledExample {
            example_id: example_id.clone(),
            left_id: spec.left_id.to_owned(),
            right_id: spec.right_id.to_owned(),
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            label: spec.label,
            hard_negative: spec.hard_negative,
            adjudication: Adjudication {
                adjudication_id,
                definition_version: "homework-ontology/1".to_owned(),
                rationale: "Synthetic lean package fixture annotation.".to_owned(),
                supporting_spans,
                group_id: spec.group_id.map(str::to_owned),
            },
            source_group_id: format!("group-{example_id}"),
            leakage_units: effective_units.into_iter().collect(),
            synthetic: spec.synthetic,
        });
        documents.insert(
            example_id,
            vec![spec.left_content.to_vec(), spec.right_content.to_vec()],
        );
    }
    submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
    content_entries.sort_by(|left, right| {
        (&left.example_id, left.side, &left.file_id).cmp(&(
            &right.example_id,
            right.side,
            &right.file_id,
        ))
    });
    let dataset = IngestedDataset {
        scope: authorization(),
        ontology_version: "homework-ontology/1".to_owned(),
        examples: dataset_examples,
    };
    let policy = SplitPolicy {
        policy_version: "grouped-split/1".to_owned(),
        seed: seed.to_owned(),
    };
    let splitter = DeterministicGroupedSplitter;
    let plan = splitter.assign_splits_with_plan_and_content(
        &dataset,
        &policy,
        &documents,
        held_out.as_ref(),
    )?;
    let mut companion: BTreeMap<String, PackageCompanionRecord> = BTreeMap::new();
    for spec in examples {
        let metadata = plan
            .result
            .metadata
            .get(spec.example_id)
            .ok_or(DatasetError::InvalidInput("missing_example_metadata"))?;
        let mut persisted_units = spec.leakage_units.clone();
        persisted_units.sort();
        persisted_units.dedup();
        companion.insert(
            spec.example_id.to_owned(),
            PackageCompanionRecord {
                hard_negative_class: metadata.hard_negative_class,
                synthetic: metadata.synthetic,
                adjudication_id: metadata.adjudication_id.clone(),
                component_id: metadata.component_id.clone(),
                leakage_units: persisted_units,
                stratum: ExampleStratum::default(),
                calibration_part: plan
                    .calibration_partition
                    .get(spec.example_id)
                    .copied(),
            },
        );
    }
    let manifest = PackageManifest {
        package_id: "package-lean-fixture".to_owned(),
        package_version: "1.0.0".to_owned(),
        schema_version: "3".to_owned(),
        package_kind: PackageKind::Full,
        ontology_version: "homework-ontology/1".to_owned(),
        scope: authorization(),
        submissions,
    };
    let mut proof = SplitProof {
        policy_version: "grouped-split/1".to_owned(),
        seed: seed.to_owned(),
        ontology_version: "homework-ontology/1".to_owned(),
        near_duplicate_version: "homework-datasets/near-duplicate/v1".to_owned(),
        held_out_unit_kind: None,
        held_out_example_ids: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: "split-proof/1.0.0".to_owned(),
        package_kind: PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };
    plan.apply_to_proof(&mut proof);
    let exchange = plan.result.exchange;
    let mut fixture = FullFixture {
        manifest,
        annotations,
        companion,
        content_manifest: ContentManifest {
            entries: content_entries,
        },
        exchange,
        proof,
        originals,
    };
    rehash_fixture_proof(&mut fixture, &[]);
    Ok(fixture)
}

fn plan_leak_fixture(examples: &[LeanExample], seed: &str) -> FullFixture {
    try_plan_leak_fixture(examples, seed, None).expect("fixture should satisfy grouped-split/1")
}

fn replace_example_file(
    fixture: &mut FullFixture,
    example_id: &str,
    side: Side,
    bytes: &[u8],
) {
    let row = fixture
        .exchange
        .examples
        .iter()
        .find(|row| row.example_id == example_id)
        .expect("example in exchange")
        .clone();
    let submission_id = match side {
        Side::Left => row.left_id.clone(),
        Side::Right => row.right_id.clone(),
    };
    let sha = sha256_of(bytes);
    let file_id = fixture
        .content_manifest
        .entries
        .iter()
        .find(|entry| entry.example_id == example_id && entry.side == side)
        .expect("content entry")
        .file_id
        .clone();
    let path = {
        let submission = fixture
            .manifest
            .submissions
            .iter_mut()
            .find(|submission| submission.submission_id == submission_id)
            .expect("submission in manifest");
        let file = submission
            .files
            .iter_mut()
            .find(|file| file.file_id == file_id)
            .expect("file in submission");
        file.byte_length = bytes.len() as u64;
        file.content_sha256 = sha.clone();
        file.path.clone()
    };
    fixture.originals.insert(path, bytes.to_vec());
    for entry in &mut fixture.content_manifest.entries {
        if entry.example_id == example_id && entry.side == side {
            entry.byte_length = bytes.len() as u64;
            entry.content_sha256 = sha.clone();
        }
    }
    let adjudication_id = fixture.companion[example_id].adjudication_id.clone();
    let annotation = fixture
        .annotations
        .get_mut(&adjudication_id)
        .expect("annotation for example");
    for span in &mut annotation.supporting_spans {
        if span.side == side {
            span.content_sha256 = sha.clone();
            span.end_byte = bytes.len() as u64;
        }
    }
    rehash_fixture_proof(fixture, &[]);
}

fn build_fixture_with_resolutions(
    fixture: &FullFixture,
    resolutions: &[ConflictResolutionRecord],
) -> BTreeMap<String, Vec<u8>> {
    build_full_package_files(
        &fixture.manifest,
        &fixture.annotations,
        &fixture.companion,
        &fixture.content_manifest,
        &fixture.exchange,
        &fixture.proof,
        resolutions,
        &fixture.originals,
    )
    .expect("full fixture with conflict history should build")
}

#[test]
fn subset_export_retains_included_pair_conflict_history_without_test_records() {
    let mut fixture = full_fixture();
    let template = fixture.annotations["adj-1"].clone();
    fixture.annotations.insert(
        "adj-prior-a".to_owned(),
        historical_record(&template, "adj-prior-a", Label::UnrelatedNegative, None),
    );
    fixture.annotations.insert(
        "adj-prior-b".to_owned(),
        historical_record(&template, "adj-prior-b", Label::SharedSourceNegative, None),
    );
    let resolution = ConflictResolutionRecord {
        conflict_key: "pair:submission-1|submission-2".to_owned(),
        prior_adjudication_ids: vec!["adj-prior-a".to_owned(), "adj-prior-b".to_owned()],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: template.rationale.clone(),
    };
    let files = build_fixture_with_resolutions(&fixture, std::slice::from_ref(&resolution));
    assert_eq!(
        decode_full_package_files(&files)
            .unwrap()
            .conflict_resolutions
            .len(),
        1
    );
    let subset = build_development_subset_files(&files, "package-pair-history-subset", "1.2.0")
        .expect("included pair history should export into the subset");
    let decoded = decode_package_files(&subset).unwrap();
    assert_eq!(decoded.conflict_resolutions, vec![resolution]);
    for retained in ["adj-1", "adj-2", "adj-prior-a", "adj-prior-b"] {
        assert!(
            decoded.annotations.contains_key(retained),
            "missing {retained}"
        );
    }
    assert_eq!(decoded.annotations.len(), 4);
    assert!(!decoded.annotations.contains_key("adj-3"));
    assert!(!decoded.companion.contains_key("ex-3"));
    assert!(
        decoded
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    assert!(
        decoded
            .manifest
            .submissions
            .iter()
            .all(|submission| submission.submission_id != "submission-5"
                && submission.submission_id != "submission-6")
    );
    assert!(
        decoded
            .manifest
            .submissions
            .iter()
            .flat_map(|submission| submission.files.iter())
            .all(|file| !file.path.contains("ex-3"))
    );
}

#[test]
fn subset_export_retains_included_group_conflict_history_across_included_splits() {
    let mut fixture = full_fixture();
    let resolved_template = {
        let annotation = fixture.annotations.get_mut("adj-1").unwrap();
        annotation.group_id = Some("group-conflict-1".to_owned());
        annotation.clone()
    };
    let calibration_template = fixture.annotations["adj-2"].clone();
    fixture.annotations.insert(
        "adj-history-train-pair".to_owned(),
        historical_record(
            &resolved_template,
            "adj-history-train-pair",
            Label::UnrelatedNegative,
            Some("group-conflict-1"),
        ),
    );
    fixture.annotations.insert(
        "adj-history-cal-pair".to_owned(),
        historical_record(
            &calibration_template,
            "adj-history-cal-pair",
            Label::SharedSourceNegative,
            Some("group-conflict-1"),
        ),
    );
    let resolution = ConflictResolutionRecord {
        conflict_key: "group:group-conflict-1".to_owned(),
        prior_adjudication_ids: vec![
            "adj-history-cal-pair".to_owned(),
            "adj-history-train-pair".to_owned(),
        ],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: resolved_template.rationale.clone(),
    };
    let files = build_fixture_with_resolutions(&fixture, std::slice::from_ref(&resolution));
    let subset = build_development_subset_files(&files, "package-group-history-subset", "1.2.0")
        .expect("included group history across train/calibration should export");
    let decoded = decode_package_files(&subset).unwrap();
    assert_eq!(decoded.conflict_resolutions, vec![resolution]);
    assert_eq!(
        decoded.annotations["adj-1"].group_id.as_deref(),
        Some("group-conflict-1")
    );
    assert_eq!(decoded.annotations["adj-2"].group_id, None);
    for retained in ["adj-history-cal-pair", "adj-history-train-pair"] {
        assert_eq!(
            decoded.annotations[retained].group_id.as_deref(),
            Some("group-conflict-1")
        );
    }
    assert_eq!(decoded.annotations.len(), 4);
    assert!(!decoded.annotations.contains_key("adj-3"));
    assert!(!decoded.companion.contains_key("ex-3"));
    assert!(
        decoded
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
}

#[test]
fn subset_export_fails_closed_when_resolution_requires_withheld_test_adjudication() {
    let mut fixture = full_fixture();
    let resolved_template = {
        let annotation = fixture.annotations.get_mut("adj-1").unwrap();
        annotation.group_id = Some("group-withheld-1".to_owned());
        annotation.clone()
    };
    let test_template = fixture.annotations["adj-3"].clone();
    let calibration_template = fixture.annotations["adj-2"].clone();
    fixture.annotations.insert(
        "adj-withheld-prior".to_owned(),
        historical_record(
            &test_template,
            "adj-withheld-prior",
            Label::SharedSourceNegative,
            Some("group-withheld-1"),
        ),
    );
    fixture.annotations.insert(
        "adj-history-included-prior".to_owned(),
        historical_record(
            &calibration_template,
            "adj-history-included-prior",
            Label::UnrelatedNegative,
            Some("group-withheld-1"),
        ),
    );
    let resolution = ConflictResolutionRecord {
        conflict_key: "group:group-withheld-1".to_owned(),
        prior_adjudication_ids: vec![
            "adj-history-included-prior".to_owned(),
            "adj-withheld-prior".to_owned(),
        ],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: resolved_template.rationale.clone(),
    };
    let files = build_fixture_with_resolutions(&fixture, std::slice::from_ref(&resolution));
    assert_eq!(
        build_development_subset_files(&files, "package-withheld-history-subset", "1.2.0")
            .unwrap_err(),
        DatasetError::InvalidInput("conflict_history_requires_excluded_adjudication")
    );
}

#[test]
fn subset_decode_rejects_unreferenced_annotations_not_claimed_by_conflict_history() {
    let mut fixture = full_fixture();
    let template = fixture.annotations["adj-1"].clone();
    fixture.annotations.insert(
        "adj-orphan".to_owned(),
        historical_record(&template, "adj-orphan", Label::UnrelatedNegative, None),
    );
    fixture.annotations.insert(
        "adj-prior-a".to_owned(),
        historical_record(&template, "adj-prior-a", Label::UnrelatedNegative, None),
    );
    fixture.annotations.insert(
        "adj-prior-b".to_owned(),
        historical_record(&template, "adj-prior-b", Label::SharedSourceNegative, None),
    );
    let resolution = ConflictResolutionRecord {
        conflict_key: "pair:submission-1|submission-2".to_owned(),
        prior_adjudication_ids: vec!["adj-prior-a".to_owned(), "adj-prior-b".to_owned()],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: template.rationale.clone(),
    };
    let files = build_fixture_with_resolutions(&fixture, std::slice::from_ref(&resolution));
    let subset = build_development_subset_files(&files, "package-orphan-subset", "1.2.0").unwrap();
    let decoded_subset = decode_package_files(&subset).unwrap();
    assert!(decoded_subset.annotations.contains_key("adj-prior-a"));
    assert!(decoded_subset.annotations.contains_key("adj-prior-b"));
    assert!(!decoded_subset.annotations.contains_key("adj-orphan"));

    let mut tampered = subset.clone();
    let mut annotations = decoded_subset.annotations.clone();
    annotations.insert(
        "adj-orphan".to_owned(),
        historical_record(&template, "adj-orphan", Label::UnrelatedNegative, None),
    );
    let annotations_json = annotations_to_json_string(
        &decoded_subset.manifest.ontology_version,
        &annotations,
        &decoded_subset.conflict_resolutions,
    );
    tampered.insert("annotations.json".to_owned(), annotations_json.into_bytes());
    let mut proof = decoded_subset.split_proof.clone();
    proof.adjudication_sha256 = homework_datasets::PackageDigestManifest::from_artifact_bytes(
        &decoded_subset.manifest.package_id,
        &decoded_subset.manifest.package_version,
        &tampered,
    )
    .unwrap()
    .entries["annotations.json"]
        .clone();
    tampered.insert(
        "split_proof.json".to_owned(),
        proof.to_json_string().into_bytes(),
    );
    tampered.remove("digests.json");
    let digest = homework_datasets::PackageDigestManifest::from_artifact_bytes(
        &decoded_subset.manifest.package_id,
        &decoded_subset.manifest.package_version,
        &tampered,
    )
    .unwrap();
    tampered.insert(
        "digests.json".to_owned(),
        digest.to_json_string().into_bytes(),
    );
    assert_eq!(
        decode_package_files(&tampered).unwrap_err(),
        DatasetError::InvalidInput("unreferenced_subset_annotation")
    );
}

#[test]
fn subset_export_drops_excluded_annotations_not_required_by_history() {
    let mut fixture = full_fixture();
    let template = fixture.annotations["adj-1"].clone();
    fixture.annotations.insert(
        "adj-excluded-history".to_owned(),
        historical_record(
            &template,
            "adj-excluded-history",
            Label::UnrelatedNegative,
            None,
        ),
    );
    let files = build_fixture_with_resolutions(&fixture, &[]);
    let subset = build_development_subset_files(&files, "package-no-history-subset", "1.2.0")
        .expect("non-history annotations must not block subset export");
    let decoded = decode_package_files(&subset).unwrap();
    assert!(!decoded.annotations.contains_key("adj-excluded-history"));
    assert!(decoded.conflict_resolutions.is_empty());
    assert_eq!(decoded.annotations.len(), 2);
    assert_eq!(decoded.exchange.examples.len(), 2);
}

#[test]
fn subset_export_fails_closed_when_required_history_has_no_subset_content() {
    let mut fixture = full_fixture();
    let template = {
        let annotation = fixture.annotations.get_mut("adj-1").unwrap();
        annotation.group_id = Some("group-excluded-history".to_owned());
        annotation.clone()
    };
    // This prior shares the resolved group and cites content from a withheld
    // test submission. It is neither a retained companion annotation nor a
    // test-row pair, so the subset must fail closed rather than invent content.
    let mut prior = historical_record(
        &fixture.annotations["adj-3"].clone(),
        "adj-history-excluded-content",
        Label::SharedSourceNegative,
        Some("group-excluded-history"),
    );
    prior.left_id = "submission-1".to_owned();
    prior.right_id = "submission-5".to_owned();
    prior.supporting_spans[0] = SupportingSpan {
        side: Side::Left,
        file_id: "file-1a".to_owned(),
        content_sha256: template.supporting_spans[0].content_sha256.clone(),
        start_byte: 0,
        end_byte: 3,
    };
    prior.supporting_spans[1] = SupportingSpan {
        side: Side::Right,
        file_id: "file-3a".to_owned(),
        content_sha256: fixture.annotations["adj-3"].supporting_spans[0]
            .content_sha256
            .clone(),
        start_byte: 0,
        end_byte: 3,
    };
    fixture
        .annotations
        .insert("adj-history-excluded-content".to_owned(), prior);
    let mut included_prior = historical_record(
        &template,
        "adj-prior-included",
        Label::UnrelatedNegative,
        Some("group-excluded-history"),
    );
    included_prior.left_id = "submission-3".to_owned();
    included_prior.right_id = "submission-4".to_owned();
    included_prior.supporting_spans = fixture.annotations["adj-2"].supporting_spans.clone();
    included_prior.hard_negative_class = None;
    fixture
        .annotations
        .insert("adj-prior-included".to_owned(), included_prior);
    let resolution = ConflictResolutionRecord {
        conflict_key: "group:group-excluded-history".to_owned(),
        prior_adjudication_ids: vec![
            "adj-history-excluded-content".to_owned(),
            "adj-prior-included".to_owned(),
        ],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: template.rationale.clone(),
    };
    let files = build_fixture_with_resolutions(&fixture, std::slice::from_ref(&resolution));
    assert_eq!(
        build_development_subset_files(&files, "package-missing-content-subset", "1.2.0")
            .unwrap_err(),
        DatasetError::InvalidInput("conflict_history_requires_excluded_adjudication")
    );
}

#[test]
fn package_constructors_match_raw_auto_graph_and_replay() {
    let fixture = full_fixture();
    let mut examples = Vec::new();
    for row in &fixture.exchange.examples {
        let record = &fixture.companion[&row.example_id];
        let annotation = &fixture.annotations[&record.adjudication_id];
        examples.push(LabeledExample {
            example_id: row.example_id.clone(),
            left_id: row.left_id.clone(),
            right_id: row.right_id.clone(),
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            label: row.label,
            hard_negative: annotation.hard_negative_class,
            adjudication: Adjudication {
                adjudication_id: annotation.adjudication_id.clone(),
                definition_version: annotation.definition_version.clone(),
                rationale: annotation.rationale.clone(),
                supporting_spans: annotation.supporting_spans.clone(),
                group_id: annotation.group_id.clone(),
            },
            source_group_id: row.source_group_id.clone(),
            leakage_units: record.leakage_units.clone(),
            synthetic: record.synthetic,
        });
    }
    let dataset = IngestedDataset {
        scope: fixture.manifest.scope.clone(),
        ontology_version: fixture.manifest.ontology_version.clone(),
        examples,
    };
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for row in &fixture.exchange.examples {
        let mut files = Vec::new();
        for entry in fixture
            .content_manifest
            .entries
            .iter()
            .filter(|entry| entry.example_id == row.example_id)
        {
            let submission_id = match entry.side {
                Side::Left => &row.left_id,
                Side::Right => &row.right_id,
            };
            let path = fixture
                .manifest
                .submissions
                .iter()
                .find(|submission| &submission.submission_id == submission_id)
                .and_then(|submission| {
                    submission
                        .files
                        .iter()
                        .find(|file| file.file_id == entry.file_id)
                })
                .map(|file| file.path.clone())
                .expect("content path for entry");
            files.push(fixture.originals[&path].clone());
        }
        documents.insert(row.example_id.clone(), files);
    }
    let policy = SplitPolicy {
        policy_version: fixture.proof.policy_version.clone(),
        seed: fixture.proof.seed.clone(),
    };
    let plan = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_content(&dataset, &policy, &documents, None)
        .expect("fixture inputs should replay");
    assert_eq!(plan.result.exchange, fixture.exchange);
    for (example_id, metadata) in &plan.result.metadata {
        let record = &fixture.companion[example_id];
        assert_eq!(metadata.component_id, record.component_id);
        assert_eq!(metadata.leakage_units, record.leakage_units);
        assert_eq!(
            plan.calibration_partition.get(example_id).copied(),
            record.calibration_part
        );
    }
}

#[test]
fn tampered_component_auto_graph_rejects_content_and_near_duplicate_merges() {
    let mut equal_content = full_fixture();
    replace_example_file(&mut equal_content, "ex-3", Side::Left, b"abc");
    assert_graph_rejected(validate_fixture(&equal_content, &[]));

    let mut near_duplicate = full_fixture();
    replace_example_file(&mut near_duplicate, "ex-3", Side::Left, b"abc  ");
    assert_graph_rejected(validate_fixture(&near_duplicate, &[]));
}

#[test]
fn supplemental_and_automatic_author_units_share_one_namespace() {
    let cluster = LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "cluster-a".to_owned(),
    };
    let mut ex1 = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"alpha-one",
        b"beta-one",
        Label::CopyingPositive,
    );
    ex1.leakage_units = vec![cluster.clone()];
    let mut ex2 = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"alpha-two",
        b"beta-two",
        Label::CopyingPositive,
    );
    ex2.leakage_units = vec![cluster.clone()];
    let ex3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"alpha-three",
        b"beta-three",
        Label::SharedSourceNegative,
    );
    let ex4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"alpha-four",
        b"beta-four",
        Label::UnrelatedNegative,
    );
    let fixture = plan_leak_fixture(&[ex1, ex2, ex3, ex4], "supplemental-seed");
    assert_eq!(validate_fixture(&fixture, &[]), Ok(()));
    assert_eq!(
        fixture.companion["ex-1"].component_id,
        fixture.companion["ex-2"].component_id
    );
    assert_ne!(
        fixture.companion["ex-1"].component_id,
        fixture.companion["ex-3"].component_id
    );
    assert_eq!(fixture.companion["ex-1"].leakage_units, vec![cluster.clone()]);
    assert_eq!(fixture.companion["ex-2"].leakage_units, vec![cluster.clone()]);
    assert!(fixture.companion["ex-3"].leakage_units.is_empty());
    let mut dropped_supplemental = fixture.clone();
    dropped_supplemental
        .companion
        .get_mut("ex-2")
        .unwrap()
        .leakage_units
        .clear();
    assert_graph_rejected(validate_fixture(&dropped_supplemental, &[]));

    let mut derived_unit = fixture.clone();
    derived_unit
        .companion
        .get_mut("ex-1")
        .unwrap()
        .leakage_units = vec![LeakageUnit {
        kind: LeakageUnitKind::NearDuplicateCluster,
        id: "cluster-derived".to_owned(),
    }];
    assert_eq!(
        validate_fixture(&derived_unit, &[]).unwrap_err(),
        DatasetError::InvalidInput("derived_leakage_unit_in_metadata")
    );
    let mut unsorted_units = fixture.clone();
    unsorted_units
        .companion
        .get_mut("ex-1")
        .unwrap()
        .leakage_units = vec![
        LeakageUnit {
            kind: LeakageUnitKind::SharedSourceTemplate,
            id: "z-template".to_owned(),
        },
        LeakageUnit {
            kind: LeakageUnitKind::Author,
            id: "a-author".to_owned(),
        },
    ];
    assert_eq!(
        validate_fixture(&unsorted_units, &[]).unwrap_err(),
        DatasetError::InvalidInput("leakage_units_not_sorted")
    );

    let author = LeakageUnit {
        kind: LeakageUnitKind::Author,
        id: "alice".to_owned(),
    };
    let mut author1 = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"author-one-left",
        b"author-one-right",
        Label::CopyingPositive,
    );
    author1.left_author_key = Some("alice");
    let mut author2 = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"author-two-left",
        b"author-two-right",
        Label::SharedSourceNegative,
    );
    author2.leakage_units = vec![author.clone()];
    let author3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"author-three-left",
        b"author-three-right",
        Label::UnrelatedNegative,
    );
    let author4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"author-four-left",
        b"author-four-right",
        Label::UnrelatedNegative,
    );
    let author_fixture =
        plan_leak_fixture(&[author1, author2, author3, author4], "author-seed");
    assert_eq!(validate_fixture(&author_fixture, &[]), Ok(()));
    assert_eq!(
        author_fixture.companion["ex-1"].component_id,
        author_fixture.companion["ex-2"].component_id
    );
    assert!(author_fixture.companion["ex-1"].leakage_units.is_empty());
    assert_eq!(
        author_fixture.companion["ex-2"].leakage_units,
        vec![author.clone()]
    );
    let mut missing_author_key = author_fixture.clone();
    missing_author_key
        .manifest
        .submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "sub-1-left")
        .unwrap()
        .author_key = None;
    assert_graph_rejected(validate_fixture(&missing_author_key, &[]));
    let mut missing_supplemental = author_fixture.clone();
    missing_supplemental
        .companion
        .get_mut("ex-2")
        .unwrap()
        .leakage_units
        .clear();
    assert_graph_rejected(validate_fixture(&missing_supplemental, &[]));

    let mut content1 = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"shared-content",
        b"first-right",
        Label::CopyingPositive,
    );
    let mut content2 = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"shared-content",
        b"second-right",
        Label::SharedSourceNegative,
    );
    let mut content3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"third-content",
        b"third-right",
        Label::UnrelatedNegative,
    );
    let mut content4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"fourth-content",
        b"fourth-right",
        Label::UnrelatedNegative,
    );
    content1.leakage_units.clear();
    content2.leakage_units.clear();
    content3.leakage_units.clear();
    content4.leakage_units.clear();
    let mut content_fixture =
        plan_leak_fixture(&[content1, content2, content3, content4], "content-seed");
    assert_eq!(validate_fixture(&content_fixture, &[]), Ok(()));
    assert_eq!(
        content_fixture.companion["ex-1"].component_id,
        content_fixture.companion["ex-2"].component_id
    );
    assert!(content_fixture.companion["ex-1"].leakage_units.is_empty());
    replace_example_file(&mut content_fixture, "ex-2", Side::Left, b"unique-content");
    assert_graph_rejected(validate_fixture(&content_fixture, &[]));
}

#[test]
fn content_manifest_requires_complete_per_side_file_coverage() {
    let mut fixture = full_fixture();
    let extra_path = "content/ex-1-extra.txt".to_owned();
    let extra_bytes = b"zzz".to_vec();
    let extra_sha = sha256_of(&extra_bytes);
    fixture
        .originals
        .insert(extra_path.clone(), extra_bytes.clone());
    fixture
        .manifest
        .submissions
        .iter_mut()
        .find(|submission| submission.submission_id == "submission-1")
        .unwrap()
        .files
        .push(PackageFileReference {
            file_id: "file-1-extra".to_owned(),
            path: extra_path,
            media_type: "text".to_owned(),
            encoding: "utf-8".to_owned(),
            byte_length: extra_bytes.len() as u64,
            content_sha256: extra_sha.clone(),
        });
    assert_eq!(
        validate_fixture(&fixture, &[]).unwrap_err(),
        DatasetError::InvalidInput("missing_file_content_reference")
    );
    fixture.content_manifest.entries.push(ContentManifestEntry {
        example_id: "ex-1".to_owned(),
        side: Side::Left,
        file_id: "file-1-extra".to_owned(),
        cohort_id: "cohort-a".to_owned(),
        content_sha256: extra_sha,
        byte_length: extra_bytes.len() as u64,
    });
    assert_eq!(validate_fixture(&fixture, &[]), Ok(()));

    let mut missing_side = full_fixture();
    missing_side
        .content_manifest
        .entries
        .retain(|entry| !(entry.example_id == "ex-1" && entry.side == Side::Right));
    assert_eq!(
        validate_fixture(&missing_side, &[]).unwrap_err(),
        DatasetError::InvalidInput("missing_side_content_reference")
    );
}

#[test]
fn synthetic_components_are_train_only_and_conflict_with_held_out() {
    let mut synthetic = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"synthetic-left",
        b"synthetic-right",
        Label::CopyingPositive,
    );
    synthetic.synthetic = true;
    let ex2 = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"second-left",
        b"second-right",
        Label::SharedSourceNegative,
    );
    let ex3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"third-left",
        b"third-right",
        Label::UnrelatedNegative,
    );
    let ex4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"fourth-left",
        b"fourth-right",
        Label::UnrelatedNegative,
    );
    let fixture = plan_leak_fixture(&[synthetic, ex2, ex3, ex4], "synthetic-seed");
    assert_eq!(validate_fixture(&fixture, &[]), Ok(()));
    let synthetic_row = fixture
        .exchange
        .examples
        .iter()
        .find(|row| row.example_id == "ex-1")
        .unwrap();
    assert_eq!(synthetic_row.split, Split::Train);
    assert!(fixture.companion["ex-1"].synthetic);
    assert_eq!(fixture.companion["ex-1"].calibration_part, None);
    assert!(
        fixture
            .exchange
            .examples
            .iter()
            .any(|row| row.example_id != "ex-1" && row.split == Split::Calibration)
    );
    assert!(
        fixture
            .exchange
            .examples
            .iter()
            .any(|row| row.example_id != "ex-1" && row.split == Split::Test)
    );

    let mut synthetic_on_calibration = fixture.clone();
    let calibration_id = synthetic_on_calibration
        .exchange
        .examples
        .iter()
        .find(|row| row.split == Split::Calibration)
        .unwrap()
        .example_id
        .clone();
    synthetic_on_calibration
        .companion
        .get_mut(&calibration_id)
        .unwrap()
        .synthetic = true;
    assert_eq!(
        validate_fixture(&synthetic_on_calibration, &[]).unwrap_err(),
        DatasetError::SplitLeakage
    );

    let mut synthetic_held_out = fixture.clone();
    synthetic_held_out.proof.held_out_unit_kind = Some(HeldOutUnitKind::Time);
    synthetic_held_out.proof.held_out_example_ids = Some(vec!["ex-1".to_owned()]);
    assert_eq!(
        validate_fixture(&synthetic_held_out, &[]).unwrap_err(),
        DatasetError::SplitLeakage
    );

    let cluster = LeakageUnit {
        kind: LeakageUnitKind::CopyingCluster,
        id: "mixed-cluster".to_owned(),
    };
    let mut conflict_synthetic = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"conflict-synth-left",
        b"conflict-synth-right",
        Label::CopyingPositive,
    );
    conflict_synthetic.synthetic = true;
    conflict_synthetic.leakage_units = vec![cluster.clone()];
    let mut conflict_held_out = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"conflict-held-left",
        b"conflict-held-right",
        Label::SharedSourceNegative,
    );
    conflict_held_out.leakage_units = vec![cluster];
    let plain3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"plain-three-left",
        b"plain-three-right",
        Label::UnrelatedNegative,
    );
    let plain4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"plain-four-left",
        b"plain-four-right",
        Label::UnrelatedNegative,
    );
    let held_out = HeldOutInput {
        unit_kind: HeldOutUnitKind::Offering,
        example_ids: BTreeSet::from(["ex-2".to_owned()]),
    };
    assert_eq!(
        try_plan_leak_fixture(
            &[conflict_synthetic, conflict_held_out, plain3, plain4],
            "mixed-seed",
            Some(held_out),
        )
        .err()
        .expect("mixed synthetic and held-out component must fail"),
        DatasetError::SplitLeakage
    );
}

#[test]
fn forced_allocation_replays_held_out_and_rejects_wrong_splits() {
    let ex1 = lean_example(
        "ex-1",
        "sub-1-left",
        "sub-1-right",
        b"held-one-left",
        b"held-one-right",
        Label::CopyingPositive,
    );
    let ex2 = lean_example(
        "ex-2",
        "sub-2-left",
        "sub-2-right",
        b"held-two-left",
        b"held-two-right",
        Label::SharedSourceNegative,
    );
    let ex3 = lean_example(
        "ex-3",
        "sub-3-left",
        "sub-3-right",
        b"held-three-left",
        b"held-three-right",
        Label::UnrelatedNegative,
    );
    let ex4 = lean_example(
        "ex-4",
        "sub-4-left",
        "sub-4-right",
        b"held-four-left",
        b"held-four-right",
        Label::UnrelatedNegative,
    );
    let held_out = HeldOutInput {
        unit_kind: HeldOutUnitKind::Time,
        example_ids: BTreeSet::from(["ex-4".to_owned()]),
    };
    let fixture = try_plan_leak_fixture(&[ex1, ex2, ex3, ex4], "held-out-seed", Some(held_out))
        .expect("held-out forcing should allocate");
    assert_eq!(validate_fixture(&fixture, &[]), Ok(()));
    assert_eq!(fixture.proof.held_out_unit_kind, Some(HeldOutUnitKind::Time));
    assert_eq!(
        fixture.proof.held_out_example_ids,
        Some(vec!["ex-4".to_owned()])
    );
    assert_eq!(
        fixture
            .exchange
            .examples
            .iter()
            .find(|row| row.example_id == "ex-4")
            .unwrap()
            .split,
        Split::Test
    );
    assert!(
        fixture
            .exchange
            .examples
            .iter()
            .any(|row| row.example_id != "ex-4" && row.split == Split::Train)
    );
    assert!(
        fixture
            .exchange
            .examples
            .iter()
            .any(|row| row.example_id != "ex-4" && row.split == Split::Calibration)
    );

    let mut forced_on_train = fixture.clone();
    forced_on_train
        .exchange
        .examples
        .iter_mut()
        .find(|row| row.example_id == "ex-4")
        .unwrap()
        .split = Split::Train;
    assert_eq!(
        validate_fixture(&forced_on_train, &[]).unwrap_err(),
        DatasetError::InvalidInput("split_replay_mismatch")
    );

    let mut wrong_ids = fixture.clone();
    wrong_ids.proof.held_out_example_ids = Some(vec!["ex-unknown".to_owned()]);
    assert_eq!(
        validate_fixture(&wrong_ids, &[]).unwrap_err(),
        DatasetError::InvalidInput("unknown_held_out_example_id")
    );

    let files = build_fixture_with_resolutions(&fixture, &[]);
    let subset = build_development_subset_files(&files, "package-held-out-subset", "1.0.1")
        .expect("full package with held-out test row should yield a visible subset");
    let decoded_subset = decode_package_files(&subset).unwrap();
    assert_eq!(
        decoded_subset.split_proof.held_out_unit_kind,
        Some(HeldOutUnitKind::Time)
    );
    assert_eq!(decoded_subset.split_proof.held_out_example_ids, None);
    let subset_proof_json = std::str::from_utf8(&subset["split_proof.json"]).unwrap();
    assert!(subset_proof_json.contains("\"held_out_unit_kind\":\"Time\""));
    assert!(!subset_proof_json.contains("held_out_example_ids"));
    assert!(
        decoded_subset
            .exchange
            .examples
            .iter()
            .all(|row| row.example_id != "ex-4" && row.split != Split::Test)
    );

    let mut swapped = full_fixture();
    let first_split = swapped.exchange.examples[0].split;
    let second_split = swapped.exchange.examples[1].split;
    swapped.exchange.examples[0].split = second_split;
    swapped.exchange.examples[1].split = first_split;
    let first_part = swapped.companion["ex-1"].calibration_part;
    let second_part = swapped.companion["ex-2"].calibration_part;
    swapped.companion.get_mut("ex-1").unwrap().calibration_part = second_part;
    swapped.companion.get_mut("ex-2").unwrap().calibration_part = first_part;
    assert!(matches!(
        validate_fixture(&swapped, &[]),
        Err(DatasetError::InvalidInput("split_replay_mismatch"))
            | Err(DatasetError::InvalidInput("split_allocation_order_mismatch"))
    ));
}

#[test]
fn decode_rejects_legacy_null_and_extra_keys() {
    let fixture = full_fixture();
    let files = build_fixture_with_resolutions(&fixture, &[]);
    let package_id = fixture.manifest.package_id.clone();
    let package_version = fixture.manifest.package_version.clone();

    for legacy in ["1", "2", "2.0"] {
        let mut legacy_manifest = files.clone();
        legacy_manifest.insert(
            "manifest.json".to_owned(),
            replace_json(
                &files["manifest.json"],
                "\"schema_version\":\"3\"",
                &format!("\"schema_version\":\"{legacy}\""),
            ),
        );
        let legacy_manifest = reseal_package_files(&legacy_manifest, &package_id, &package_version);
        assert_eq!(
            decode_package_files(&legacy_manifest).unwrap_err(),
            DatasetError::InvalidInput("invalid_package_schema_version"),
            "{legacy}"
        );
    }
    let mut null_manifest = files.clone();
    null_manifest.insert(
        "manifest.json".to_owned(),
        replace_json(
            &files["manifest.json"],
            "\"schema_version\":\"3\"",
            "\"schema_version\":null",
        ),
    );
    let null_manifest = reseal_package_files(&null_manifest, &package_id, &package_version);
    assert_eq!(
        decode_package_files(&null_manifest).unwrap_err(),
        DatasetError::InvalidInput("invalid_package_schema_version")
    );
    let mut extra_scope = files.clone();
    extra_scope.insert(
        "manifest.json".to_owned(),
        replace_json(
            &files["manifest.json"],
            "\"scope\":{\"assignment_id\":",
            "\"scope\":{\"scope_id\":\"legacy\",\"assignment_id\":",
        ),
    );
    let extra_scope = reseal_package_files(&extra_scope, &package_id, &package_version);
    assert_eq!(
        decode_package_files(&extra_scope).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_package_manifest")
    );
    let mut extra_scope_flag = files.clone();
    extra_scope_flag.insert(
        "manifest.json".to_owned(),
        replace_json(
            &files["manifest.json"],
            "\"cohort_ids\":[\"cohort-a\"]}",
            "\"cohort_ids\":[\"cohort-a\"],\"cross_cohort_authorized\":false}",
        ),
    );
    let extra_scope_flag = reseal_package_files(&extra_scope_flag, &package_id, &package_version);
    assert_eq!(
        decode_package_files(&extra_scope_flag).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_package_manifest")
    );
    let mut wrong_kind = files.clone();
    wrong_kind.insert(
        "manifest.json".to_owned(),
        replace_json(
            &files["manifest.json"],
            "\"package_kind\":\"full\"",
            "\"package_kind\":\"development_subset\"",
        ),
    );
    let wrong_kind = reseal_package_files(&wrong_kind, &package_id, &package_version);
    assert_eq!(
        decode_package_files(&wrong_kind).unwrap_err(),
        DatasetError::InvalidInput("invalid_package_schema_version")
    );

    for legacy in ["0", "2"] {
        let raw = replace_json(
            &files["annotations.json"],
            "\"schema_version\":\"1\"",
            &format!("\"schema_version\":\"{legacy}\""),
        );
        assert_eq!(
            decode_annotations_json(&raw).unwrap_err(),
            DatasetError::InvalidInput("invalid_annotations_schema_version")
        );
    }
    let null_annotations = replace_json(
        &files["annotations.json"],
        "\"schema_version\":\"1\"",
        "\"schema_version\":null",
    );
    assert_eq!(
        decode_annotations_json(&null_annotations).unwrap_err(),
        DatasetError::InvalidInput("invalid_annotations_schema_version")
    );
    let extra_annotation = replace_json(
        &files["annotations.json"],
        "\"adjudication_id\":\"adj-1\",",
        "\"adjudication_id\":\"adj-1\",\"adjudicator\":\"legacy\",",
    );
    assert_eq!(
        decode_annotations_json(&extra_annotation).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_annotations_json")
    );

    let omitted_units = replace_json(
        &files["companion_metadata.json"],
        "\"component_id\":\"component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a\",\"leakage_units\":[],\"stratum\":",
        "\"component_id\":\"component-c5c33fb6c70739127a4b2b7b8474ad14206e9f87f7d84d6b516d6beff660aa2a\",\"stratum\":",
    );
    assert_eq!(
        decode_companion_metadata_json(&omitted_units).unwrap_err(),
        DatasetError::InvalidInput("malformed_companion_metadata_json")
    );
    let null_units = replace_json(
        &files["companion_metadata.json"],
        "\"leakage_units\":[],",
        "\"leakage_units\":null,",
    );
    assert_eq!(
        decode_companion_metadata_json(&null_units).unwrap_err(),
        DatasetError::InvalidInput("malformed_companion_metadata_json")
    );
    let extra_companion = replace_json(
        &files["companion_metadata.json"],
        "\"leakage_units\":[],",
        "\"leakage_units\":[],\"generation_provenance\":null,",
    );
    assert_eq!(
        decode_companion_metadata_json(&extra_companion).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_companion_metadata_json")
    );

    let missing_held_out = replace_json(
        &files["split_proof.json"],
        "\"held_out_unit_kind\":null,\"held_out_example_ids\":null,",
        "\"held_out_unit_kind\":null,",
    );
    assert_eq!(
        decode_split_proof_json(&missing_held_out).unwrap_err(),
        DatasetError::InvalidInput("missing_held_out_example_ids")
    );
    let extra_proof = replace_json(
        &files["split_proof.json"],
        "\"policy_version\":\"grouped-split/1\",",
        "\"policy_version\":\"grouped-split/1\",\"counts_by_split\":{},",
    );
    assert_eq!(
        decode_split_proof_json(&extra_proof).unwrap_err(),
        DatasetError::InvalidInput("non_canonical_split_proof_json")
    );
    let subset = build_development_subset_files(&files, "package-subset-keys", "1.0.1").unwrap();
    let subset_with_held_out = replace_json(
        &subset["split_proof.json"],
        "\"held_out_unit_kind\":null,",
        "\"held_out_unit_kind\":null,\"held_out_example_ids\":null,",
    );
    assert_eq!(
        decode_split_proof_json(&subset_with_held_out).unwrap_err(),
        DatasetError::InvalidInput("held_out_example_ids_in_development_subset")
    );
}

#[test]
fn subset_visible_validation_rejects_only_visible_violations_and_test_content() {
    let full = build_fixture_with_resolutions(&full_fixture(), &[]);
    let subset = build_development_subset_files(&full, "package-visible-subset", "1.0.1").unwrap();
    let decoded = decode_package_files(&subset).unwrap();
    let originals = original_files_from_package_files(&subset);
    let validate_subset = |decoded: &homework_datasets::DecodedPackage| {
        validate_package_records(
            &decoded.manifest,
            &decoded.annotations,
            &decoded.companion,
            &decoded.content_manifest,
            &decoded.exchange,
            &decoded.split_proof,
            &decoded.conflict_resolutions,
            &originals,
        )
    };
    assert_eq!(validate_subset(&decoded), Ok(()));
    assert_eq!(decoded.exchange.examples.len(), 2);
    assert!(
        decoded
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Train)
    );
    assert!(
        decoded
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Calibration)
    );

    let mut wrong_calibration_part = decoded.clone();
    wrong_calibration_part
        .companion
        .get_mut("ex-2")
        .unwrap()
        .calibration_part = Some(CalibrationPart::Check);
    assert!(matches!(
        validate_subset(&wrong_calibration_part),
        Err(DatasetError::InvalidInput(_)) | Err(DatasetError::SplitLeakage)
    ));
    let mut synthetic_calibration = decoded.clone();
    synthetic_calibration
        .companion
        .get_mut("ex-2")
        .unwrap()
        .synthetic = true;
    assert_eq!(
        validate_subset(&synthetic_calibration).unwrap_err(),
        DatasetError::SplitLeakage
    );

    let mut test_content = subset.clone();
    let mut content_manifest = decoded.content_manifest.clone();
    content_manifest.entries.push(ContentManifestEntry {
        example_id: "ex-3".to_owned(),
        side: Side::Left,
        file_id: "file-3a".to_owned(),
        cohort_id: "cohort-a".to_owned(),
        content_sha256: SHA_ABC.to_owned(),
        byte_length: 3,
    });
    let content_json = content_manifest.to_json_string();
    test_content.insert(
        "content_manifest.json".to_owned(),
        content_json.clone().into_bytes(),
    );
    let mut proof = decoded.split_proof.clone();
    proof.content_manifest_sha256 = sha256_of(content_json.as_bytes());
    test_content.insert(
        "split_proof.json".to_owned(),
        proof.to_json_string().into_bytes(),
    );
    test_content.remove("digests.json");
    let sealed = reseal_package_files(
        &test_content,
        &decoded.manifest.package_id,
        &decoded.manifest.package_version,
    );
    assert_eq!(
        decode_package_files(&sealed).unwrap_err(),
        DatasetError::InvalidInput("test_content_reference_in_development_subset")
    );
}

#[test]
fn manifest_rejects_duplicate_scope_cohorts_at_sealing() {
    let mut duplicate = valid_manifest();
    duplicate.scope.cohort_ids = vec!["cohort-a".to_owned(), "cohort-a".to_owned()];
    assert_eq!(
        duplicate.validate().unwrap_err(),
        DatasetError::InvalidInput("duplicate_scope_cohort_id")
    );
    let json = duplicate.to_json_string();
    assert_eq!(
        decode_package_manifest(json.as_bytes()).unwrap_err(),
        DatasetError::InvalidInput("duplicate_scope_cohort_id")
    );

    let mut fixture = full_fixture();
    fixture
        .manifest
        .scope
        .cohort_ids
        .push("cohort-a".to_owned());
    assert_eq!(
        validate_fixture(&fixture, &[]).unwrap_err(),
        DatasetError::InvalidInput("duplicate_scope_cohort_id")
    );
    let build_error = build_full_package_files(
        &fixture.manifest,
        &fixture.annotations,
        &fixture.companion,
        &fixture.content_manifest,
        &fixture.exchange,
        &fixture.proof,
        &[],
        &fixture.originals,
    )
    .unwrap_err();
    assert_eq!(
        build_error,
        DatasetError::InvalidInput("duplicate_scope_cohort_id")
    );
}

#[test]
fn live_conflicting_rows_reject_even_with_resolutions() {
    let manifest = two_submission_manifest();
    let mut exchange = calibration_exchange();
    let mut second = exchange.examples[0].clone();
    second.example_id = "ex-2".to_owned();
    second.left_id = "submission-2".to_owned();
    second.right_id = "submission-1".to_owned();
    second.label = Label::UnrelatedNegative;
    exchange.examples.push(second);
    let mut companion = valid_companion();
    let mut second_record = companion["ex-1"].clone();
    second_record.adjudication_id = "adj-2".to_owned();
    second_record.component_id = COMPONENT_EX_2.to_owned();
    companion.insert("ex-2".to_owned(), second_record);
    let mut annotations = valid_annotations();
    let mut second_annotation = annotations["adj-1"].clone();
    second_annotation.adjudication_id = "adj-2".to_owned();
    second_annotation.left_id = "submission-2".to_owned();
    second_annotation.right_id = "submission-1".to_owned();
    second_annotation.label = Label::UnrelatedNegative;
    second_annotation.supporting_spans = vec![
        SupportingSpan {
            side: Side::Left,
            file_id: "file-2".to_owned(),
            content_sha256: SHA_ABC.to_owned(),
            start_byte: 0,
            end_byte: 3,
        },
        SupportingSpan {
            side: Side::Right,
            file_id: "file-1".to_owned(),
            content_sha256: SHA_ABC.to_owned(),
            start_byte: 0,
            end_byte: 3,
        },
    ];
    annotations.insert("adj-2".to_owned(), second_annotation);
    let template = annotations["adj-1"].clone();
    annotations.insert(
        "adj-history-a".to_owned(),
        historical_record(&template, "adj-history-a", Label::SharedSourceNegative, None),
    );
    annotations.insert(
        "adj-history-b".to_owned(),
        historical_record(&template, "adj-history-b", Label::UnrelatedNegative, None),
    );
    let resolution = ConflictResolutionRecord {
        conflict_key: "pair:submission-1|submission-2".to_owned(),
        prior_adjudication_ids: vec!["adj-history-a".to_owned(), "adj-history-b".to_owned()],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: template.rationale.clone(),
    };
    assert_eq!(
        validate_annotations_and_companion_with_resolutions(
            &manifest,
            &exchange,
            &companion,
            &annotations,
            &[resolution],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("conflicting_pair_labels")
    );

    let mut fixture = full_fixture();
    let template = {
        let annotation = fixture.annotations.get_mut("adj-1").unwrap();
        annotation.group_id = Some("group-live".to_owned());
        annotation.clone()
    };
    fixture.annotations.insert(
        "adj-history-group-a".to_owned(),
        historical_record(
            &template,
            "adj-history-group-a",
            Label::UnrelatedNegative,
            Some("group-live"),
        ),
    );
    fixture.annotations.insert(
        "adj-history-group-b".to_owned(),
        historical_record(
            &template,
            "adj-history-group-b",
            Label::SharedSourceNegative,
            Some("group-live"),
        ),
    );
    fixture.annotations.get_mut("adj-2").unwrap().group_id = Some("group-live".to_owned());
    let resolution = ConflictResolutionRecord {
        conflict_key: "group:group-live".to_owned(),
        prior_adjudication_ids: vec![
            "adj-history-group-a".to_owned(),
            "adj-history-group-b".to_owned(),
        ],
        resolved_adjudication_id: "adj-1".to_owned(),
        resolved_label: Label::CopyingPositive,
        definition_version: "homework-ontology/1".to_owned(),
        rationale: template.rationale.clone(),
    };
    assert_eq!(
        validate_annotations_and_companion_with_resolutions(
            &fixture.manifest,
            &fixture.exchange,
            &fixture.companion,
            &fixture.annotations,
            &[resolution],
        )
        .unwrap_err(),
        DatasetError::InvalidInput("conflicting_group_labels")
    );
}

#[test]
fn assign_splits_with_manifest_and_content_derives_automatic_author_units() {
    let labels = [
        Label::CopyingPositive,
        Label::SharedSourceNegative,
        Label::UnrelatedNegative,
        Label::UnrelatedNegative,
    ];
    let contents = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let mut submissions = Vec::new();
    let mut examples = Vec::new();
    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for index in 0..4usize {
        let example_id = format!("ex-{}", index + 1);
        let left_id = format!("sub-{}-left", index + 1);
        let right_id = format!("sub-{}-right", index + 1);
        let left_file_id = format!("file-ex-{}-left", index + 1);
        let right_file_id = format!("file-ex-{}-right", index + 1);
        let left_path = format!("content/{example_id}-left.txt");
        let right_path = format!("content/{example_id}-right.txt");
        let left_bytes = contents[index * 2].as_bytes().to_vec();
        let right_bytes = contents[index * 2 + 1].as_bytes().to_vec();
        let left_sha = sha256_of(&left_bytes);
        let right_sha = sha256_of(&right_bytes);
        let left_author = (index == 0).then(|| "shared-author".to_owned());
        let right_author = (index == 1).then(|| "shared-author".to_owned());
        for (submission_id, author_key, file_id, path, bytes, sha) in [
            (
                left_id.clone(),
                left_author,
                left_file_id.clone(),
                left_path,
                left_bytes.clone(),
                left_sha.clone(),
            ),
            (
                right_id.clone(),
                right_author,
                right_file_id.clone(),
                right_path,
                right_bytes.clone(),
                right_sha.clone(),
            ),
        ] {
            submissions.push(PackageSubmission {
                submission_id,
                author_key,
                cohort_id: "cohort-a".to_owned(),
                assignment_id: "assignment-1".to_owned(),
                files: vec![PackageFileReference {
                    file_id,
                    path,
                    media_type: "text".to_owned(),
                    encoding: "utf-8".to_owned(),
                    byte_length: bytes.len() as u64,
                    content_sha256: sha,
                }],
            });
        }
        let supporting_spans = vec![
            SupportingSpan {
                side: Side::Left,
                file_id: left_file_id,
                content_sha256: left_sha,
                start_byte: 0,
                end_byte: left_bytes.len() as u64,
            },
            SupportingSpan {
                side: Side::Right,
                file_id: right_file_id,
                content_sha256: right_sha,
                start_byte: 0,
                end_byte: right_bytes.len() as u64,
            },
        ];
        examples.push(LabeledExample {
            example_id: example_id.clone(),
            left_id,
            right_id,
            left_cohort_id: "cohort-a".to_owned(),
            right_cohort_id: "cohort-a".to_owned(),
            label: labels[index],
            hard_negative: None,
            adjudication: Adjudication {
                adjudication_id: format!("adj-{example_id}"),
                definition_version: "homework-ontology/1".to_owned(),
                rationale: "Synthetic automatic author assignment fixture.".to_owned(),
                supporting_spans,
                group_id: None,
            },
            source_group_id: format!("group-{example_id}"),
            leakage_units: Vec::new(),
            synthetic: false,
        });
        documents.insert(example_id, vec![left_bytes, right_bytes]);
    }
    submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));
    let manifest = PackageManifest {
        package_id: "package-manifest-author".to_owned(),
        package_version: "1.0.0".to_owned(),
        schema_version: "3".to_owned(),
        package_kind: PackageKind::Full,
        ontology_version: "homework-ontology/1".to_owned(),
        scope: authorization(),
        submissions,
    };
    let dataset = IngestedDataset {
        scope: authorization(),
        ontology_version: "homework-ontology/1".to_owned(),
        examples,
    };
    let policy = SplitPolicy {
        policy_version: "grouped-split/1".to_owned(),
        seed: "manifest-author-seed".to_owned(),
    };
    let with_author = DeterministicGroupedSplitter
        .assign_splits_with_manifest_and_content(
            &dataset,
            &policy,
            &documents,
            None,
            &manifest,
        )
        .expect("manifest author keys should drive automatic Author units");
    assert_eq!(
        with_author.result.metadata["ex-1"].component_id,
        with_author.result.metadata["ex-2"].component_id
    );
    assert_ne!(
        with_author.result.metadata["ex-1"].component_id,
        with_author.result.metadata["ex-3"].component_id
    );
    for metadata in with_author.result.metadata.values() {
        assert!(metadata.leakage_units.is_empty());
    }
    assert!(
        with_author
            .unit_assignments
            .values()
            .flatten()
            .any(|unit| unit.kind == LeakageUnitKind::Author && unit.id == "shared-author")
    );
    let without_manifest = DeterministicGroupedSplitter
        .assign_splits_with_plan_and_content(&dataset, &policy, &documents, None)
        .expect("distinct submissions still split without manifest author lookup");
    assert_ne!(
        without_manifest.result.metadata["ex-1"].component_id,
        without_manifest.result.metadata["ex-2"].component_id
    );
}

#[test]
fn projection_remaps_reversed_annotation_span_sides_without_rewriting_proof() {
    let mut fixture = full_fixture();
    let annotation = fixture.annotations.get_mut("adj-1").unwrap();
    let original_spans = annotation.supporting_spans.clone();
    assert_eq!(original_spans[0].side, Side::Left);
    assert_eq!(original_spans[1].side, Side::Right);
    let old_left = annotation.left_id.clone();
    let old_right = annotation.right_id.clone();
    annotation.left_id = old_right;
    annotation.right_id = old_left;
    annotation.supporting_spans = vec![
        SupportingSpan {
            side: Side::Left,
            file_id: original_spans[1].file_id.clone(),
            content_sha256: original_spans[1].content_sha256.clone(),
            start_byte: original_spans[1].start_byte,
            end_byte: original_spans[1].end_byte,
        },
        SupportingSpan {
            side: Side::Right,
            file_id: original_spans[0].file_id.clone(),
            content_sha256: original_spans[0].content_sha256.clone(),
            start_byte: original_spans[0].start_byte,
            end_byte: original_spans[0].end_byte,
        },
    ];
    let files = build_fixture_with_resolutions(&fixture, &[]);
    let decoded = decode_full_package_files(&files).unwrap();
    let projected = project_package_files(&files).unwrap();
    assert_eq!(projected.verify_linked_projection(), Ok(()));
    let bundle = projected.bundle();
    assert_eq!(bundle.validate(), Ok(()));
    assert_eq!(bundle.split_proof, decoded.split_proof);
    let projection = bundle.package_projection.as_ref().unwrap();
    assert_eq!(
        projection.package_binding.split_proof_sha256,
        decoded.digests.entries["split_proof.json"]
    );
    assert_eq!(
        projection
            .package_binding
            .artifact_digests
            .exchange_sha256,
        decoded.split_proof.exchange_sha256
    );
    let adjudication = &bundle.adjudications["adj-1"];
    assert_eq!(adjudication.supporting_spans.len(), 2);
    assert!(adjudication.supporting_spans.iter().any(|span| {
        span.side == Side::Left
            && span.file_id == original_spans[0].file_id
            && span.content_sha256 == original_spans[0].content_sha256
            && span.start_byte == original_spans[0].start_byte
            && span.end_byte == original_spans[0].end_byte
    }));
    assert!(adjudication.supporting_spans.iter().any(|span| {
        span.side == Side::Right
            && span.file_id == original_spans[1].file_id
            && span.content_sha256 == original_spans[1].content_sha256
            && span.start_byte == original_spans[1].start_byte
            && span.end_byte == original_spans[1].end_byte
    }));
}

fn replace_json(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let text = std::str::from_utf8(bytes).expect("json artifact should be utf-8");
    assert!(text.contains(from), "missing fragment {from}");
    text.replacen(from, to, 1).into_bytes()
}
