//! Reusable evaluation-boundary fixtures built from the committed public
//! synthetic development fixture (`datasets/fixtures/m1-synthetic-v2`) and the
//! real prepared Core pipeline.
//!
//! These fixtures are structural development material only: the Core pipeline
//! is run lexical-only (`PipelineOptions::lexical_only`), so every
//! `PairHandoff` keeps `raw_score == None` unless a real compatible scorer is
//! supplied later. Authorized fixture bytes are exposed only through the
//! authorized content resolver.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyList, PyModule};

use homework_core::coverage::{ExhaustiveRecallReference, eligible_pair_ids};
use homework_core::evaluation::bridge::{CalibrationFileBinding, run_package_evaluation};
use homework_core::evaluation::{EvaluationInput, EvaluationSpan, EvaluationValue, run_evaluation};
use homework_core::pipeline::{PipelineOptions, PipelineOutput, run_pipeline};
use homework_core::policy::{
    ApplicabilityRange, ArtifactProvenance, CalibrationArtifact, CalibrationInput,
    CalibrationSupportRecord, PlattParameters,
};
use homework_core::{
    CandidatePolicy, CandidateSignal, ComparisonMode, DetectionError, MediaType, PreparedRun,
    RawFile, RunManifest, Submission,
};
use homework_datasets::{
    Adjudication, AuthorizedContentResolver, CalibrationPart, ConflictResolutionRecord,
    ContentAccessLogEntry, ContentManifest, ContentManifestEntry, ContentRequest, DatasetError,
    DatasetScope, DatasetSplitExchange, DecodedPackage, EvaluationBundle, ExampleStratum,
    HardNegativeClass, InMemoryAuthorizedContentResolver, Label, LeakageUnit, LeakageUnitKind,
    NEAR_DUPLICATE_VERSION, PACKAGE_SCHEMA_VERSION, PackageAnnotationRecord, PackageCompanionRecord,
    PackageFileReference, PackageKind, PackageManifest, PackageSubmission, ProjectedPackage,
    ResolvedContent, Side, Split, SplitExample, SplitProof, StoredContentFile,
    StoredExampleContent, SupportingSpan, build_development_subset_files,
    build_full_package_files, decode_package_files, detect_near_duplicates,
    project_development_package_files, project_package_files,
};

use super::{
    RUN_ASSIGNMENT, RUN_COHORT, encode, input_with, manifest_for, memberships, param, seal,
    sha256_hex,
};

pub const FIXTURE_RELATIVE_DIR: &str = "../datasets/fixtures/m1-synthetic-v2";
pub const FIXTURE_VERSION: &str = "1.0.0";
pub const BUNDLE_ID: &str = "m1-synthetic-evaluation-bundle";
pub const SPLIT_POLICY_VERSION: &str = "grouped-split/1";
pub const SPLIT_SEED: &str = "m1-synthetic-development-seed-v1";
pub const PACKAGE_ID: &str = "m1-synthetic-development-package";
pub const PACKAGE_VERSION: &str = "1.0.0";
pub const DEVELOPMENT_SUBSET_ID: &str = "m1-synthetic-development-subset";
pub const DEVELOPMENT_SUBSET_VERSION: &str = "1.0.1";
pub const DEVELOPMENT_SUBSET_SCHEMA_VERSION: &str = "2";

/// Convenience example ids exercised by boundary tests.
pub const REVERSED_PAIR_EXAMPLE: &str = "syn2-ex-001";
pub const EXACT_DUPLICATE_EXAMPLE: &str = "syn2-ex-002";
pub const CODE_PAIR_EXAMPLE: &str = "syn2-ex-003";
pub const MULTIBYTE_EXAMPLE: &str = "syn2-ex-021";
pub const HARD_NEGATIVE_EXAMPLE: &str = "syn2-ex-006";

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_RELATIVE_DIR)
}

// ---------------------------------------------------------------------------
// Fixture JSON loading via the embedded Python standard library json module
// ---------------------------------------------------------------------------

fn read_fixture_json_text(root: &Path, name: &str) -> String {
    let path = root.join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read fixture `{}`: {error}", path.display()))
}

fn json_string(object: &Bound<'_, PyAny>, key: &str) -> PyResult<String> {
    object.get_item(key)?.extract::<String>()
}

fn json_optional_string(object: &Bound<'_, PyAny>, key: &str) -> PyResult<Option<String>> {
    let value = object.get_item(key)?;
    if value.is_none() {
        Ok(None)
    } else {
        value.extract::<String>().map(Some)
    }
}

fn json_u64(object: &Bound<'_, PyAny>, key: &str) -> PyResult<u64> {
    object.get_item(key)?.extract::<u64>()
}

fn json_bool(object: &Bound<'_, PyAny>, key: &str) -> PyResult<bool> {
    object.get_item(key)?.extract::<bool>()
}

fn parse_py_adjudication(value: &Bound<'_, PyAny>) -> PyResult<Adjudication> {
    let mut supporting_spans = Vec::new();
    for span in value.get_item("supporting_spans")?.try_iter()? {
        let span = span?;
        let side_text = json_string(&span, "side")?;
        supporting_spans.push(SupportingSpan {
            side: parse_side(&side_text),
            file_id: json_string(&span, "file_id")?,
            content_sha256: json_string(&span, "content_sha256")?,
            start_byte: json_u64(&span, "start_byte")?,
            end_byte: json_u64(&span, "end_byte")?,
        });
    }
    Ok(Adjudication {
        adjudication_id: json_string(value, "adjudication_id")?,
        definition_version: json_string(value, "definition_version")?,
        rationale: json_string(value, "rationale")?,
        supporting_spans,
        group_id: json_optional_string(value, "group_id")?,
    })
}

// ---------------------------------------------------------------------------
// Public synthetic development fixture model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SyntheticFile {
    pub file_id: String,
    pub package_path: String,
    pub media_type: MediaType,
    pub language: Option<String>,
    pub content_sha256: String,
    pub byte_length: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct SyntheticSubmission {
    pub submission_id: String,
    pub language: Option<String>,
    pub files: Vec<SyntheticFile>,
}

#[derive(Clone, Debug)]
pub struct SyntheticExample {
    pub example_id: String,
    pub left_id: String,
    pub right_id: String,
    pub label: Label,
    pub source_group_id: String,
    pub hard_negative_class: Option<HardNegativeClass>,
    pub synthetic: bool,
    pub adjudication_id: String,
    pub adjudication: Adjudication,
    pub stratum: ExampleStratum,
    pub left_files: Vec<SyntheticFile>,
    pub right_files: Vec<SyntheticFile>,
}

/// All committed public synthetic development examples plus verified raw bytes.
#[derive(Clone, Debug)]
pub struct SyntheticFixture {
    pub root: PathBuf,
    pub ontology_version: String,
    pub examples: BTreeMap<String, SyntheticExample>,
    pub submissions: BTreeMap<String, SyntheticSubmission>,
}

impl SyntheticFixture {
    /// Load and verify the committed synthetic v2 fixture from disk.
    ///
    /// JSON metadata is parsed only by the embedded Python standard library
    /// `json` module; content bytes are read directly from the committed
    /// fixture directory and verified against the declared lengths/hashes.
    pub fn load() -> Self {
        let root = fixture_root();
        let manifest_text = read_fixture_json_text(&root, "manifest.json");
        let content_manifest_text = read_fixture_json_text(&root, "content_manifest.json");
        let companion_text = read_fixture_json_text(&root, "companion_metadata.json");
        let strata_text = read_fixture_json_text(&root, "strata.json");
        let adjudications_text = read_fixture_json_text(&root, "adjudications.json");
        let exchange_text = read_fixture_json_text(&root, "exchange.json");
        Python::initialize();
        Python::attach(|py| -> PyResult<Self> {
            let json = PyModule::import(py, "json")?;
            let loads = json.getattr("loads")?;
            let manifest = loads.call1((manifest_text.as_str(),))?;
            let content_manifest = loads.call1((content_manifest_text.as_str(),))?;
            let companion = loads.call1((companion_text.as_str(),))?;
            let strata = loads.call1((strata_text.as_str(),))?;
            let adjudications = loads.call1((adjudications_text.as_str(),))?;
            let exchange = loads.call1((exchange_text.as_str(),))?;

            assert_eq!(
                json_string(&manifest, "schema_version")?,
                "2",
                "fixture manifest must use the lean fixture schema version"
            );
            assert_eq!(
                json_string(&manifest, "fixture_version")?,
                FIXTURE_VERSION
            );
            let ontology_version = json_string(&manifest, "ontology_version")?;
            let artifact_hashes = manifest.get_item("artifact_sha256")?;
            let mut declared_artifacts = BTreeSet::new();
            for (key, _) in artifact_hashes.cast::<PyDict>()?.iter() {
                declared_artifacts.insert(key.extract::<String>()?);
            }
            assert_eq!(
                declared_artifacts.len(),
                5,
                "fixture manifest artifact_sha256 must cover exactly the non-manifest JSON artifacts"
            );
            for (name, text) in [
                ("exchange.json", exchange_text.as_str()),
                ("companion_metadata.json", companion_text.as_str()),
                ("adjudications.json", adjudications_text.as_str()),
                ("content_manifest.json", content_manifest_text.as_str()),
                ("strata.json", strata_text.as_str()),
            ] {
                let declared = json_string(&artifact_hashes, name)?;
                assert_eq!(
                    sha256_hex(text.as_bytes()),
                    declared,
                    "fixture artifact hash mismatch for `{name}`"
                );
            }

            let mut submissions: BTreeMap<String, SyntheticSubmission> = BTreeMap::new();
            for entry in content_manifest.get_item("files")?.try_iter()? {
                let entry = entry?;
                let submission_id = json_string(&entry, "submission_id")?;
                let package_path = json_string(&entry, "path")?;
                let bytes = fs::read(root.join(&package_path)).unwrap_or_else(|error| {
                    panic!("cannot read fixture content `{package_path}`: {error}")
                });
                let declared_sha = json_string(&entry, "content_sha256")?;
                let declared_length = json_u64(&entry, "byte_length")?;
                assert_eq!(
                    bytes.len() as u64,
                    declared_length,
                    "fixture byte length mismatch for `{package_path}`"
                );
                assert_eq!(
                    sha256_hex(&bytes),
                    declared_sha,
                    "fixture content hash mismatch for `{package_path}`"
                );
                assert!(
                    std::str::from_utf8(&bytes).is_ok(),
                    "fixture content must be UTF-8: `{package_path}`"
                );
                let media_text = json_string(&entry, "media_type")?;
                let media_type = match media_text.as_str() {
                    "text" => MediaType::Text,
                    "code" => MediaType::Code,
                    "mixed" => MediaType::Mixed,
                    other => panic!("unsupported fixture media type `{other}`"),
                };
                let language = json_optional_string(&entry, "language")?;
                let file = SyntheticFile {
                    file_id: json_string(&entry, "file_id")?,
                    package_path,
                    media_type,
                    language: language.clone(),
                    content_sha256: declared_sha,
                    byte_length: declared_length,
                    bytes,
                };
                let submission = submissions.entry(submission_id.clone()).or_insert_with(|| {
                    SyntheticSubmission {
                        submission_id,
                        language: language.clone(),
                        files: Vec::new(),
                    }
                });
                if submission.language.is_none() {
                    submission.language = language;
                }
                submission.files.push(file);
            }

            let mut examples = BTreeMap::new();
            for row in exchange.get_item("examples")?.try_iter()? {
                let row = row?;
                let example_id = json_string(&row, "example_id")?;
                let left_id = json_string(&row, "left_id")?;
                let right_id = json_string(&row, "right_id")?;
                let label_text = json_string(&row, "label")?;
                let label = parse_label(&label_text);
                let split = json_string(&row, "split")?;
                assert_eq!(split, "train", "synthetic fixture rows must be train only");
                let source_group_id = json_string(&row, "source_group_id")?;

                let metadata = companion.get_item(example_id.as_str())?;
                let hard_negative_class =
                    match json_optional_string(&metadata, "hard_negative_class")? {
                        Some(value) => Some(parse_hard_negative(&value)),
                        None => None,
                    };
                let synthetic = json_bool(&metadata, "synthetic")?;
                assert!(synthetic, "synthetic fixture rows must declare synthetic");
                let adjudication_id = json_string(&metadata, "adjudication_id")?;

                let stratum_json = strata.get_item(example_id.as_str())?;
                let stratum = ExampleStratum {
                    modality: json_optional_string(&stratum_json, "modality")?,
                    language: json_optional_string(&stratum_json, "language")?,
                    length_regime: json_optional_string(&stratum_json, "length_regime")?,
                    cohort_size_regime: json_optional_string(&stratum_json, "cohort_size_regime")?,
                    group_size_regime: json_optional_string(&stratum_json, "group_size_regime")?,
                    assignment_family: json_optional_string(&stratum_json, "assignment_family")?,
                };

                let adjudication_json = adjudications.get_item(adjudication_id.as_str())?;
                let adjudication = parse_py_adjudication(&adjudication_json)?;
                assert_eq!(adjudication.adjudication_id, adjudication_id);
                assert_eq!(adjudication.definition_version, ontology_version);

                let left_submission = submissions
                    .get(&left_id)
                    .unwrap_or_else(|| panic!("missing fixture submission `{left_id}`"));
                let right_submission = submissions
                    .get(&right_id)
                    .unwrap_or_else(|| panic!("missing fixture submission `{right_id}`"));
                assert!(!left_submission.files.is_empty());
                assert!(!right_submission.files.is_empty());

                let example = SyntheticExample {
                    example_id: example_id.clone(),
                    left_id,
                    right_id,
                    label,
                    source_group_id,
                    hard_negative_class,
                    synthetic,
                    adjudication_id,
                    adjudication,
                    stratum,
                    left_files: left_submission.files.clone(),
                    right_files: right_submission.files.clone(),
                };
                verify_example_gold_spans(&example);
                examples.insert(example_id, example);
            }
            assert!(!examples.is_empty(), "fixture must contain examples");
            Ok(Self {
                root,
                ontology_version,
                examples,
                submissions,
            })
        })
        .expect("fixture JSON must load through Python stdlib json")
    }

    pub fn example(&self, example_id: &str) -> &SyntheticExample {
        self.examples
            .get(example_id)
            .unwrap_or_else(|| panic!("unknown synthetic fixture example `{example_id}`"))
    }

    pub fn selected(&self, example_ids: &[&str]) -> Vec<SyntheticExample> {
        let mut selected: Vec<SyntheticExample> = example_ids
            .iter()
            .map(|id| self.example(id).clone())
            .collect();
        selected.sort_by(|left, right| left.example_id.cmp(&right.example_id));
        selected
    }
}

fn parse_label(value: &str) -> Label {
    match value {
        "copying_positive" => Label::CopyingPositive,
        "shared_source_negative" => Label::SharedSourceNegative,
        "permitted_collaboration_negative" => Label::PermittedCollaborationNegative,
        "unrelated_negative" => Label::UnrelatedNegative,
        "uncertain" => Label::Uncertain,
        other => panic!("unsupported fixture label `{other}`"),
    }
}

fn parse_hard_negative(value: &str) -> HardNegativeClass {
    HardNegativeClass::ALL
        .into_iter()
        .find(|class| class.as_str() == value)
        .unwrap_or_else(|| panic!("unsupported fixture hard-negative class `{value}`"))
}

fn parse_side(value: &str) -> Side {
    match value {
        "left" => Side::Left,
        "right" => Side::Right,
        other => panic!("unsupported fixture side `{other}`"),
    }
}

fn side_files_for<'a>(example: &'a SyntheticExample, side: Side) -> &'a [SyntheticFile] {
    match side {
        Side::Left => &example.left_files,
        Side::Right => &example.right_files,
    }
}

fn verify_example_gold_spans(example: &SyntheticExample) {
    for span in &example.adjudication.supporting_spans {
        let file = side_files_for(example, span.side)
            .iter()
            .find(|file| file.file_id == span.file_id && file.content_sha256 == span.content_sha256)
            .unwrap_or_else(|| {
                panic!(
                    "fixture gold span does not resolve for {} side {:?} file {}",
                    example.example_id, span.side, span.file_id
                )
            });
        let text = std::str::from_utf8(&file.bytes).expect("fixture UTF-8 verified");
        let start = span.start_byte as usize;
        let end = span.end_byte as usize;
        assert!(
            start < end && end <= file.bytes.len(),
            "fixture gold span offsets must be in bounds for {}",
            example.example_id
        );
        assert!(
            text.is_char_boundary(start) && text.is_char_boundary(end),
            "fixture gold span offsets must lie on UTF-8 scalar boundaries for {}",
            example.example_id
        );
    }
}

/// Deterministic leakage component identifier from REQ-030.
pub fn component_id_for(member_example_ids: &[&str]) -> String {
    let mut bytes = b"homework-datasets/component-id/v1\n".to_vec();
    let mut members = member_example_ids.to_vec();
    members.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    for member in members {
        bytes.extend_from_slice(format!("{}:", member.len()).as_bytes());
        bytes.extend_from_slice(member.as_bytes());
        bytes.push(b'\n');
    }
    format!("component-{}", sha256_hex(&bytes))
}

/// Deterministic component priority used by the canonical package split-proof
/// allocation-order validation.
fn fnv1a_component_priority(policy_version: &str, seed: &str, canonical_key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for bytes in [
        b"homework-datasets/split/components/v1".as_slice(),
        &[0],
        policy_version.as_bytes(),
        &[0xff],
        seed.as_bytes(),
        &[0xfe],
        canonical_key.as_bytes(),
    ] {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn single_example_component_priority(example: &SyntheticExample) -> u64 {
    let canonical_key = format!("{}:{}|", example.example_id.len(), example.example_id);
    fnv1a_component_priority(SPLIT_POLICY_VERSION, SPLIT_SEED, &canonical_key)
}

fn assigned_split_priorities(
    fixture: &SyntheticFixture,
    split_by_id: &BTreeMap<String, Split>,
    split: Split,
) -> Vec<u64> {
    split_by_id
        .iter()
        .filter(|(_, assigned)| **assigned == split)
        .map(|(example_id, _)| {
            single_example_component_priority(fixture.example(example_id.as_str()))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Real datasets EvaluationBundle construction
// ---------------------------------------------------------------------------

fn media_type_name(media_type: MediaType) -> &'static str {
    match media_type {
        MediaType::Text => "text",
        MediaType::Code => "code",
        MediaType::Mixed => "mixed",
    }
}

/// Mutable typed inputs for one canonical full package build.
#[derive(Clone)]
pub struct PackageBuildParts {
    pub manifest: PackageManifest,
    pub annotations: BTreeMap<String, PackageAnnotationRecord>,
    pub companion: BTreeMap<String, PackageCompanionRecord>,
    pub content_manifest: ContentManifest,
    pub exchange: DatasetSplitExchange,
    pub split_proof: SplitProof,
    pub conflict_resolutions: Vec<ConflictResolutionRecord>,
    pub original_files: BTreeMap<String, Vec<u8>>,
}

/// Clone a package annotation as a retained historical prior with a new
/// adjudication identity, conflicting label, group, and supporting spans.
pub fn historical_annotation_record(
    template: &PackageAnnotationRecord,
    adjudication_id: &str,
    label: Label,
    group_id: Option<&str>,
    supporting_spans: Vec<SupportingSpan>,
) -> PackageAnnotationRecord {
    PackageAnnotationRecord {
        adjudication_id: adjudication_id.to_owned(),
        group_id: group_id.map(str::to_owned),
        label,
        hard_negative_class: None,
        supporting_spans,
        ..template.clone()
    }
}

/// Active leakage-graph component identifiers recomputed from the actual
/// package payload relations.
///
/// Implements the same graph as package validation: shared submission IDs,
/// shared `source_group_id`, shared non-null confirmed annotation `group_id`
/// resolved through companion `adjudication_id`, shared effective typed
/// leakage units (supplemental companion `leakage_units` union automatic
/// `Author(author_key)` units in one typed Author namespace), equal content
/// SHA-256 among referenced files, and near-duplicate edges recomputed from raw
/// content.
pub fn recompute_active_component_ids(
    parts: &PackageBuildParts,
) -> Result<BTreeMap<String, String>, DatasetError> {
    fn find(parent: &mut [usize], item: usize) -> usize {
        if parent[item] != item {
            let root = find(parent, parent[item]);
            parent[item] = root;
        }
        parent[item]
    }
    fn union(parent: &mut [usize], left: usize, right: usize) {
        let left_root = find(parent, left);
        let right_root = find(parent, right);
        if left_root != right_root {
            parent[right_root] = left_root;
        }
    }
    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
    enum Token {
        Submission(String),
        SourceGroup(String),
        AnnotationGroup(String),
        Unit(LeakageUnit),
        ContentHash(String),
    }

    let submissions: BTreeMap<&str, &PackageSubmission> = parts
        .manifest
        .submissions
        .iter()
        .map(|submission| (submission.submission_id.as_str(), submission))
        .collect();
    let paths_by_file_id: BTreeMap<&str, &str> = parts
        .manifest
        .submissions
        .iter()
        .flat_map(|submission| {
            submission
                .files
                .iter()
                .map(|file| (file.file_id.as_str(), file.path.as_str()))
        })
        .collect();
    let rows = &parts.exchange.examples;
    let mut parent: Vec<usize> = (0..rows.len()).collect();
    let mut index_by_id: BTreeMap<&str, usize> = BTreeMap::new();
    let mut first_by_token: BTreeMap<Token, usize> = BTreeMap::new();

    for (index, row) in rows.iter().enumerate() {
        index_by_id.insert(row.example_id.as_str(), index);
        let companion = parts
            .companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        let annotation = parts
            .annotations
            .get(&companion.adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_annotation_record"))?;
        let mut tokens = vec![
            Token::Submission(row.left_id.clone()),
            Token::Submission(row.right_id.clone()),
            Token::SourceGroup(row.source_group_id.clone()),
        ];
        if let Some(group_id) = annotation.group_id.as_deref()
            && !group_id.is_empty()
        {
            tokens.push(Token::AnnotationGroup(group_id.to_owned()));
        }
        for unit in &companion.leakage_units {
            tokens.push(Token::Unit(unit.clone()));
        }
        for side_id in [row.left_id.as_str(), row.right_id.as_str()] {
            let submission = submissions
                .get(side_id)
                .ok_or(DatasetError::InvalidInput("unknown_exchange_submission"))?;
            if let Some(author_key) = submission.author_key.as_deref()
                && !author_key.is_empty()
            {
                tokens.push(Token::Unit(LeakageUnit {
                    kind: LeakageUnitKind::Author,
                    id: author_key.to_owned(),
                }));
            }
        }
        for entry in &parts.content_manifest.entries {
            if entry.example_id == row.example_id {
                tokens.push(Token::ContentHash(entry.content_sha256.clone()));
            }
        }
        for token in tokens {
            match first_by_token.get(&token) {
                Some(&first) => union(&mut parent, index, first),
                None => {
                    first_by_token.insert(token, index);
                }
            }
        }
    }

    let mut documents: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for row in rows {
        let mut files = Vec::new();
        for entry in &parts.content_manifest.entries {
            if entry.example_id != row.example_id {
                continue;
            }
            let path = paths_by_file_id
                .get(entry.file_id.as_str())
                .ok_or(DatasetError::InvalidInput("unknown_content_file"))?;
            let bytes = parts
                .original_files
                .get(*path)
                .ok_or(DatasetError::InvalidInput("missing_package_file"))?;
            files.push(bytes.clone());
        }
        if files.is_empty() {
            return Err(DatasetError::InvalidInput("missing_example_files"));
        }
        documents.insert(row.example_id.clone(), files);
    }
    let near_duplicates = detect_near_duplicates(&documents)?;
    for edge in &near_duplicates.edges {
        let left = index_by_id
            .get(edge.left_example_id.as_str())
            .copied()
            .ok_or(DatasetError::InvalidInput("unknown_near_duplicate_example"))?;
        let right = index_by_id
            .get(edge.right_example_id.as_str())
            .copied()
            .ok_or(DatasetError::InvalidInput("unknown_near_duplicate_example"))?;
        union(&mut parent, left, right);
    }

    let mut members_by_root: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (index, row) in rows.iter().enumerate() {
        let root = find(&mut parent, index);
        members_by_root
            .entry(root)
            .or_default()
            .insert(row.example_id.clone());
    }
    let mut component_by_example = BTreeMap::new();
    for members in members_by_root.values() {
        let member_refs: Vec<&str> = members.iter().map(String::as_str).collect();
        let component_id = component_id_for(&member_refs);
        for example_id in members {
            component_by_example.insert(example_id.clone(), component_id.clone());
        }
    }
    Ok(component_by_example)
}

fn canonical_component_key(members: &BTreeSet<String>) -> String {
    let mut key = String::new();
    for id in members {
        key.push_str(&id.len().to_string());
        key.push(':');
        key.push_str(id);
        key.push('|');
    }
    key
}

/// Recompute the canonical calibration fit/check partition from the active
/// component memberships and their canonical eligible order.
pub fn recompute_active_calibration_parts(
    parts: &PackageBuildParts,
    component_by_example: &BTreeMap<String, String>,
) -> BTreeMap<String, Option<CalibrationPart>> {
    let rows_by_example: BTreeMap<&str, &SplitExample> = parts
        .exchange
        .examples
        .iter()
        .map(|row| (row.example_id.as_str(), row))
        .collect();
    let mut members_by_component: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for row in &parts.exchange.examples {
        if let Some(component_id) = component_by_example.get(&row.example_id) {
            members_by_component
                .entry(component_id.as_str())
                .or_default()
                .insert(row.example_id.clone());
        }
    }
    let mut calibration_components: Vec<(u64, String, String, String)> = Vec::new();
    for (component_id, members) in &members_by_component {
        let mut source_groups: Vec<&str> = Vec::new();
        let mut all_calibration = true;
        for example_id in members {
            let Some(row) = rows_by_example.get(example_id.as_str()) else {
                all_calibration = false;
                break;
            };
            if row.split != Split::Calibration {
                all_calibration = false;
                break;
            }
            source_groups.push(row.source_group_id.as_str());
        }
        if !all_calibration {
            continue;
        }
        let min_source_group_id = source_groups.into_iter().min().unwrap_or("").to_owned();
        let min_example_id = members.iter().next().cloned().unwrap_or_default();
        let priority = fnv1a_component_priority(
            &parts.split_proof.policy_version,
            &parts.split_proof.seed,
            &canonical_component_key(members),
        );
        calibration_components.push((
            priority,
            min_source_group_id,
            min_example_id,
            (*component_id).to_owned(),
        ));
    }
    calibration_components.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    let fit_count = calibration_components.len().div_ceil(2);
    let mut parts_by_component = BTreeMap::new();
    for (position, component) in calibration_components.iter().enumerate() {
        parts_by_component.insert(
            component.3.clone(),
            if position < fit_count {
                CalibrationPart::Fit
            } else {
                CalibrationPart::Check
            },
        );
    }
    parts
        .exchange
        .examples
        .iter()
        .map(|row| {
            let part = if row.split == Split::Calibration {
                component_by_example
                    .get(&row.example_id)
                    .and_then(|component_id| parts_by_component.get(component_id).copied())
            } else {
                None
            };
            (row.example_id.clone(), part)
        })
        .collect()
}

/// Build canonical full-package file bytes over selected public synthetic
/// examples using the real package writer. `rows` assigns each selected
/// example to a split; all three split names are represented in the full proof.
pub fn build_full_package_files_for(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
) -> BTreeMap<String, Vec<u8>> {
    build_full_package_files_with(fixture, rows, reversed, |_| {})
}

/// Build canonical full-package file bytes after a test configures the typed
/// package inputs (for example to alter a gold span before the real writer
/// validates and seals the package).
pub fn build_full_package_files_with(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
    configure: impl FnOnce(&mut PackageBuildParts),
) -> BTreeMap<String, Vec<u8>> {
    let mut parts = package_build_parts(fixture, rows, reversed);
    configure(&mut parts);
    build_package_parts(&parts).expect("canonical synthetic package must build and validate")
}

/// Seal typed package inputs through the real canonical package writer after
/// actively recomputing each example's leakage component from the actual
/// payload relations (including configured supplemental leakage units and
/// side submission author keys).
pub fn build_package_parts(
    parts: &PackageBuildParts,
) -> Result<BTreeMap<String, Vec<u8>>, DatasetError> {
    let component_ids = recompute_active_component_ids(parts)?;
    let calibration_parts = recompute_active_calibration_parts(parts, &component_ids);
    let mut companion = parts.companion.clone();
    for (example_id, record) in companion.iter_mut() {
        if let Some(component_id) = component_ids.get(example_id) {
            record.component_id = component_id.clone();
        }
        record.calibration_part = calibration_parts
            .get(example_id)
            .copied()
            .flatten();
    }
    build_full_package_files(
        &parts.manifest,
        &parts.annotations,
        &companion,
        &parts.content_manifest,
        &parts.exchange,
        &parts.split_proof,
        &parts.conflict_resolutions,
        &parts.original_files,
    )
}

/// Assemble typed canonical package inputs over selected public synthetic
/// examples without writing or sealing them.
pub fn package_build_parts(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
) -> PackageBuildParts {
    assert!(
        !rows.is_empty(),
        "package fixture requires at least one example"
    );
    let mut split_by_id: BTreeMap<String, Split> = BTreeMap::new();
    for (example_id, split) in rows {
        assert!(
            fixture.examples.contains_key(*example_id),
            "unknown synthetic fixture example `{example_id}`"
        );
        assert!(
            split_by_id.insert((*example_id).to_owned(), *split).is_none(),
            "split selection must be unique"
        );
    }

    // Strict package proof validation requires a full package to carry
    // non-empty train, calibration, and test splits. Fill omitted splits with
    // unused committed fixture examples in the deterministic component
    // allocation order while preserving any explicitly assigned rows.
    let mut unused: Vec<(&SyntheticExample, u64)> = fixture
        .examples
        .values()
        .filter(|example| !split_by_id.contains_key(example.example_id.as_str()))
        .map(|example| (example, single_example_component_priority(example)))
        .collect();
    unused.sort_by(|left, right| {
        left.1
            .cmp(&right.1)
            .then_with(|| left.0.source_group_id.cmp(&right.0.source_group_id))
            .then_with(|| left.0.example_id.cmp(&right.0.example_id))
    });
    if !assigned_split_priorities(fixture, &split_by_id, Split::Calibration).is_empty()
        && !assigned_split_priorities(fixture, &split_by_id, Split::Test).is_empty()
    {
        assert!(
            assigned_split_priorities(fixture, &split_by_id, Split::Calibration)
                .iter()
                .max()
                .expect("calibration priorities non-empty")
                < assigned_split_priorities(fixture, &split_by_id, Split::Test)
                    .iter()
                    .min()
                    .expect("test priorities non-empty"),
            "explicit fixture split assignment violates allocation order"
        );
    }
    if !split_by_id.values().any(|split| *split == Split::Calibration) {
        let (filler, _) = unused
            .first()
            .copied()
            .expect("fixture has an unused example for calibration");
        let filler_id = filler.example_id.clone();
        assert!(
            assigned_split_priorities(fixture, &split_by_id, Split::Test)
                .into_iter()
                .min()
                .is_none_or(|test_priority| {
                    single_example_component_priority(filler) < test_priority
                }),
            "committed fixture has no calibration filler ordered before test rows"
        );
        split_by_id.insert(filler_id.clone(), Split::Calibration);
        unused.retain(|(example, _)| example.example_id.as_str() != filler_id.as_str());
    }
    if !split_by_id.values().any(|split| *split == Split::Test) {
        let (filler, _) = unused
            .last()
            .copied()
            .expect("fixture has an unused example for test");
        let filler_priority = single_example_component_priority(filler);
        let max_calibration = split_by_id
            .iter()
            .filter(|(_, assigned)| **assigned == Split::Calibration)
            .map(|(example_id, _)| {
                single_example_component_priority(fixture.example(example_id.as_str()))
            })
            .max();
        assert!(
            max_calibration.is_none_or(|calibration| calibration < filler_priority),
            "committed fixture has no test filler ordered after calibration rows"
        );
        let filler_id = filler.example_id.clone();
        split_by_id.insert(filler_id.clone(), Split::Test);
        unused.retain(|(example, _)| example.example_id.as_str() != filler_id.as_str());
    }
    if !split_by_id.values().any(|split| *split == Split::Train) {
        let (filler, _) = unused
            .pop()
            .expect("fixture has an unused example for train");
        let filler_id = filler.example_id.clone();
        split_by_id.insert(filler_id.clone(), Split::Train);
    }
    let example_ids: Vec<&str> = split_by_id.keys().map(String::as_str).collect();
    let selected = fixture.selected(&example_ids);
    assert_eq!(
        split_by_id.len(),
        selected.len(),
        "split selection must be unique and complete"
    );
    let reversed_set: BTreeSet<&str> = reversed.iter().copied().collect();

    let mut submission_ids: BTreeSet<String> = BTreeSet::new();
    for example in &selected {
        submission_ids.insert(example.left_id.clone());
        submission_ids.insert(example.right_id.clone());
    }
    let mut original_files = BTreeMap::new();
    let mut submissions = Vec::with_capacity(submission_ids.len());
    for submission_id in &submission_ids {
        let submission = fixture
            .submissions
            .get(submission_id)
            .unwrap_or_else(|| panic!("missing fixture submission `{submission_id}`"));
        let mut files = Vec::with_capacity(submission.files.len());
        for file in &submission.files {
            original_files.insert(file.package_path.clone(), file.bytes.clone());
            files.push(PackageFileReference {
                file_id: file.file_id.clone(),
                path: file.package_path.clone(),
                media_type: media_type_name(file.media_type).to_owned(),
                encoding: "utf-8".to_owned(),
                byte_length: file.byte_length,
                content_sha256: file.content_sha256.clone(),
            });
        }
        submissions.push(PackageSubmission {
            submission_id: submission.submission_id.clone(),
            author_key: None,
            cohort_id: RUN_COHORT.to_owned(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            files,
        });
    }
    submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));

    let mut exchange_rows = Vec::with_capacity(selected.len());
    let mut companion = BTreeMap::new();
    let mut annotations = BTreeMap::new();
    let mut entries = Vec::new();

    for example in &selected {
        let row_split = *split_by_id
            .get(example.example_id.as_str())
            .expect("every selected example has a split assignment");
        let reversed_row = reversed_set.contains(example.example_id.as_str());
        let (left_id, right_id) = if reversed_row {
            (example.right_id.clone(), example.left_id.clone())
        } else {
            (example.left_id.clone(), example.right_id.clone())
        };
        exchange_rows.push(SplitExample {
            example_id: example.example_id.clone(),
            left_id: left_id.clone(),
            right_id: right_id.clone(),
            label: example.label,
            split: row_split,
            source_group_id: example.source_group_id.clone(),
        });

        let synthetic = example.synthetic && row_split == Split::Train;
        companion.insert(
            example.example_id.clone(),
            PackageCompanionRecord {
                hard_negative_class: example.hard_negative_class,
                synthetic,
                adjudication_id: example.adjudication_id.clone(),
                component_id: component_id_for(&[example.example_id.as_str()]),
                leakage_units: Vec::new(),
                stratum: example.stratum.clone(),
                calibration_part: None,
            },
        );

        let mut supporting_spans = example.adjudication.supporting_spans.clone();
        if reversed_row {
            for span in &mut supporting_spans {
                span.side = swapped_side(span.side);
            }
        }
        supporting_spans.sort_by(|left, right| {
            (
                left.side,
                left.file_id.as_str(),
                left.start_byte,
                left.end_byte,
            )
                .cmp(&(
                    right.side,
                    right.file_id.as_str(),
                    right.start_byte,
                    right.end_byte,
                ))
        });
        annotations.insert(
            example.adjudication_id.clone(),
            PackageAnnotationRecord {
                adjudication_id: example.adjudication_id.clone(),
                left_id: left_id.clone(),
                right_id: right_id.clone(),
                group_id: example.adjudication.group_id.clone(),
                label: example.label,
                hard_negative_class: example.hard_negative_class,
                definition_version: example.adjudication.definition_version.clone(),
                rationale: example.adjudication.rationale.clone(),
                supporting_spans,
            },
        );

        for side in [Side::Left, Side::Right] {
            for file in exchange_side_files(example, reversed_row, side) {
                entries.push(ContentManifestEntry {
                    example_id: example.example_id.clone(),
                    side,
                    file_id: file.file_id.clone(),
                    cohort_id: RUN_COHORT.to_owned(),
                    content_sha256: file.content_sha256.clone(),
                    byte_length: file.byte_length,
                });
            }
        }
    }
    entries.sort_by(|left, right| {
        (left.example_id.as_str(), left.side, left.file_id.as_str()).cmp(&(
            right.example_id.as_str(),
            right.side,
            right.file_id.as_str(),
        ))
    });

    let split_proof = SplitProof {
        policy_version: SPLIT_POLICY_VERSION.to_owned(),
        seed: SPLIT_SEED.to_owned(),
        ontology_version: fixture.ontology_version.clone(),
        near_duplicate_version: NEAR_DUPLICATE_VERSION.to_owned(),
        held_out_unit_kind: None,
        held_out_example_ids: None,
        immutable_version: format!("split-proof/{PACKAGE_VERSION}"),
        package_kind: PackageKind::Full,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };

    let mut parts = PackageBuildParts {
        manifest: PackageManifest {
            package_id: PACKAGE_ID.to_owned(),
            package_version: PACKAGE_VERSION.to_owned(),
            schema_version: PACKAGE_SCHEMA_VERSION.to_owned(),
            package_kind: PackageKind::Full,
            ontology_version: fixture.ontology_version.clone(),
            scope: DatasetScope {
                assignment_id: RUN_ASSIGNMENT.to_owned(),
                cohort_ids: vec![RUN_COHORT.to_owned()],
            },
            submissions,
        },
        annotations,
        companion,
        content_manifest: ContentManifest { entries },
        exchange: DatasetSplitExchange {
            examples: exchange_rows,
        },
        split_proof,
        conflict_resolutions: Vec::new(),
        original_files,
    };
    let component_ids = recompute_active_component_ids(&parts)
        .expect("committed synthetic fixture components must recompute");
    let calibration_parts = recompute_active_calibration_parts(&parts, &component_ids);
    for (example_id, record) in parts.companion.iter_mut() {
        if let Some(component_id) = component_ids.get(example_id) {
            record.component_id = component_id.clone();
        }
        record.calibration_part = calibration_parts
            .get(example_id)
            .copied()
            .flatten();
    }
    parts
}

/// Canonical full package files, a development subset built through the real
/// package builder, and both independently decoded representations.
pub struct CanonicalPackageFixture {
    pub full_files: BTreeMap<String, Vec<u8>>,
    pub subset_files: BTreeMap<String, Vec<u8>>,
    pub decoded_full: DecodedPackage,
    pub decoded_subset: DecodedPackage,
}

/// Build the real full package and its development subset over selected
/// public synthetic examples, then decode and validate both via the reader.
pub fn canonical_package_fixture(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
) -> CanonicalPackageFixture {
    canonical_package_fixture_with(fixture, rows, reversed, |_| {})
}

/// Same as `canonical_package_fixture` after configuring typed package inputs
/// before the real writer seals the full package.
pub fn canonical_package_fixture_with(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
    configure: impl FnOnce(&mut PackageBuildParts),
) -> CanonicalPackageFixture {
    let full_files = build_full_package_files_with(fixture, rows, reversed, configure);
    let subset_files = build_development_subset_files(
        &full_files,
        DEVELOPMENT_SUBSET_ID,
        DEVELOPMENT_SUBSET_VERSION,
    )
    .expect("full synthetic package must yield a development subset");
    let decoded_full =
        decode_package_files(&full_files).expect("canonical full package must decode and verify");
    let decoded_subset = decode_package_files(&subset_files)
        .expect("canonical development subset package must decode and verify");
    assert_eq!(decoded_full.manifest.package_kind, PackageKind::Full);
    assert_eq!(
        decoded_full.manifest.schema_version,
        PACKAGE_SCHEMA_VERSION
    );
    assert_eq!(
        decoded_subset.manifest.package_kind,
        PackageKind::DevelopmentSubset
    );
    assert_eq!(
        decoded_subset.manifest.schema_version,
        DEVELOPMENT_SUBSET_SCHEMA_VERSION
    );
    assert_eq!(
        decoded_subset.split_proof.source_package_sha256.as_deref(),
        Some(decoded_full.digests.package_sha256.as_str())
    );
    assert!(
        decoded_subset
            .exchange
            .examples
            .iter()
            .all(|row| row.split != Split::Test)
    );
    CanonicalPackageFixture {
        full_files,
        subset_files,
        decoded_full,
        decoded_subset,
    }
}

fn swapped_side(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}

fn exchange_side_files<'a>(
    example: &'a SyntheticExample,
    reversed: bool,
    side: Side,
) -> &'a [SyntheticFile] {
    let original_side = if reversed { swapped_side(side) } else { side };
    side_files_for(example, original_side)
}

/// Build a real, sealed `EvaluationBundle` over the selected public synthetic
/// fixture examples. Examples named in `reversed` are emitted with exchange
/// left/right submission ids and exchange-oriented span/manifest sides swapped,
/// producing an exchange row whose `left_id > right_id` relative to canonical
/// Core order while preserving distinct per-side file identities.
pub fn build_bundle(
    fixture: &SyntheticFixture,
    example_ids: &[&str],
    reversed: &[&str],
) -> EvaluationBundle {
    let rows: Vec<(&str, Split)> = example_ids.iter().map(|id| (*id, Split::Train)).collect();
    build_bundle_with_splits(fixture, &rows, reversed)
}

/// Build a real package-projected `EvaluationBundle` with explicit
/// per-example split assignment. The original package proof and linked
/// projection provenance are preserved unchanged.
///
/// Off-train rows in this development fixture are marked non-synthetic in
/// companion metadata so the full package validates under the synthetic
/// train-only rule; this exists only to construct split-isolation rejection
/// cases over committed fixture bytes. Omitted splits are populated with
/// unused committed fixture examples so the full package carries non-empty
/// train, calibration, and test splits.
pub fn build_bundle_with_splits(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
) -> EvaluationBundle {
    let full_files = build_full_package_files_for(fixture, rows, reversed);
    project_package_files(&full_files)
        .expect("canonical package must project")
        .into_parts()
        .0
}

/// Build a real `InMemoryAuthorizedContentResolver` whose example/side/file
/// layout matches the sealed bundle's exchange orientation.
pub fn build_resolver(
    fixture: &SyntheticFixture,
    bundle: &EvaluationBundle,
) -> InMemoryAuthorizedContentResolver {
    build_resolver_with(fixture, bundle, |_, _, _, _| {})
}

/// Build the authorized resolver while allowing a test to transform one stored
/// file's immutable bytes. Transformations mutate only the in-memory resolver
/// payload so hash/verification rejection paths can be exercised.
pub fn build_resolver_with(
    fixture: &SyntheticFixture,
    bundle: &EvaluationBundle,
    mut transform: impl FnMut(&str, Side, &str, &mut Vec<u8>),
) -> InMemoryAuthorizedContentResolver {
    let mut examples = Vec::with_capacity(bundle.exchange.examples.len());
    for row in &bundle.exchange.examples {
        let left = fixture.submissions.get(&row.left_id).unwrap_or_else(|| {
            panic!("bundle row references unknown submission `{}`", row.left_id)
        });
        let right = fixture.submissions.get(&row.right_id).unwrap_or_else(|| {
            panic!(
                "bundle row references unknown submission `{}`",
                row.right_id
            )
        });
        let mut files = Vec::new();
        for (side, submission) in [(Side::Left, left), (Side::Right, right)] {
            for file in &submission.files {
                let mut bytes = file.bytes.clone();
                transform(
                    row.example_id.as_str(),
                    side,
                    file.file_id.as_str(),
                    &mut bytes,
                );
                files.push(StoredContentFile {
                    side,
                    file_id: file.file_id.clone(),
                    package_path: file.package_path.clone(),
                    is_symlink: false,
                    bytes,
                });
            }
        }
        examples.push(StoredExampleContent {
            example_id: row.example_id.clone(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            left_cohort_id: RUN_COHORT.to_owned(),
            right_cohort_id: RUN_COHORT.to_owned(),
            files,
        });
    }
    InMemoryAuthorizedContentResolver::new(examples)
        .expect("synthetic authorized content resolver fixture must construct")
}

/// Wrapper around a real authorized content resolver that records every actual
/// `resolve` invocation, including denials, so tests can assert preflight
/// rejection occurred before any content resolution.
pub struct CountingResolver<R> {
    inner: R,
    calls: usize,
}

impl<R: AuthorizedContentResolver> CountingResolver<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, calls: 0 }
    }

    pub fn calls(&self) -> usize {
        self.calls
    }

    pub fn access_log(&self) -> &[ContentAccessLogEntry] {
        self.inner.access_log()
    }
}

impl<R: AuthorizedContentResolver> AuthorizedContentResolver for CountingResolver<R> {
    fn resolve(
        &mut self,
        authorization: &DatasetScope,
        request: &ContentRequest,
    ) -> Result<ResolvedContent, DatasetError> {
        self.calls += 1;
        self.inner.resolve(authorization, request)
    }

    fn access_log(&self) -> &[ContentAccessLogEntry] {
        self.inner.access_log()
    }
}

// ---------------------------------------------------------------------------
// Real prepared Core run and lexical pipeline execution
// ---------------------------------------------------------------------------

pub fn raw_file_for(file: &SyntheticFile) -> RawFile {
    RawFile {
        file_id: file.file_id.clone(),
        filename: file.package_path.clone(),
        media_type: file.media_type,
        content_base64: encode(&file.bytes),
        content_sha256: sha256_hex(&file.bytes),
    }
}

/// Raw file whose declared digest does not match its bytes, so preparation
/// isolates it and affected pairs become `partial` (or `not_evaluated`).
pub fn mismatched_file(file_id: &str, content: &[u8]) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: "excluded.txt".to_owned(),
        media_type: MediaType::Text,
        content_base64: encode(content),
        content_sha256: "0".repeat(64),
    }
}

/// Raw file with invalid standard base64, isolated before admission.
pub fn invalid_base64_file(file_id: &str) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: "excluded.txt".to_owned(),
        media_type: MediaType::Text,
        content_base64: "!!!".to_owned(),
        content_sha256: "0".repeat(64),
    }
}

/// One submission per unique selected example side, carrying fixture files.
pub fn submissions_for(fixture: &SyntheticFixture, example_ids: &[&str]) -> Vec<Submission> {
    let selected = fixture.selected(example_ids);
    let mut submission_ids = BTreeSet::new();
    for example in &selected {
        submission_ids.insert(example.left_id.clone());
        submission_ids.insert(example.right_id.clone());
    }
    submission_ids
        .into_iter()
        .map(|submission_id| {
            let submission = fixture
                .submissions
                .get(&submission_id)
                .unwrap_or_else(|| panic!("missing fixture submission `{submission_id}`"));
            Submission {
                submission_id,
                author_key: None,
                language: submission.language.clone(),
                files: submission.files.iter().map(raw_file_for).collect(),
            }
        })
        .collect()
}

/// Prepare a real sealed Core run over arbitrary submissions. Callers supply
/// every extra excluded file or modified content explicitly; no fixture input
/// is substituted or fabricated.
pub fn prepare_fixture_run(
    submissions: Vec<Submission>,
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    assert!(
        !submissions.is_empty(),
        "fixture run requires at least one submission"
    );
    let cohorts = memberships(
        &submissions
            .iter()
            .map(|submission| (submission.submission_id.as_str(), RUN_COHORT))
            .collect::<Vec<_>>(),
    );
    let mut manifest = manifest_for(&[RUN_COHORT]);
    configure(&mut manifest);
    let run = seal(input_with(submissions, cohorts, manifest));
    let manifest = run.manifest.clone();
    let prepared = run
        .prepare()
        .expect("synthetic fixture run must prepare through real validation");
    (prepared, manifest)
}

/// Run configuration for the fixture helper.
#[derive(Clone, Debug, Default)]
pub struct FixtureRunOptions {
    pub mode: Option<ComparisonMode>,
    pub candidate_budget: Option<u64>,
    /// Extra files appended to named submissions; they are intentionally
    /// isolated during real preparation.
    pub extra_files: Vec<(String, RawFile)>,
}

impl FixtureRunOptions {
    pub fn exhaustive() -> Self {
        Self::default()
    }

    pub fn candidate(budget_pair_ceiling: Option<u64>) -> Self {
        Self {
            mode: Some(ComparisonMode::Candidate),
            candidate_budget: budget_pair_ceiling,
            extra_files: Vec::new(),
        }
    }

    pub fn with_extra_file(mut self, submission_id: &str, file: RawFile) -> Self {
        self.extra_files.push((submission_id.to_owned(), file));
        self
    }
}

/// Configure a manifest for candidate mode with the frozen v1 policy shape.
pub fn configure_candidate_manifest(manifest: &mut RunManifest, budget_pair_ceiling: Option<u64>) {
    manifest.mode = ComparisonMode::Candidate;
    manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
    manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    manifest.candidate_policy = Some(CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        budget_pair_ceiling,
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: None,
    });
}

/// Prepare a real sealed Core run over the selected public synthetic fixture
/// examples, optionally appending excluded files to produce partial/not-evaluated
/// coverage through the actual preparation pipeline.
pub fn build_prepared(
    fixture: &SyntheticFixture,
    example_ids: &[&str],
    options: &FixtureRunOptions,
) -> (PreparedRun, RunManifest) {
    let mut submissions = submissions_for(fixture, example_ids);
    for (submission_id, file) in &options.extra_files {
        let submission = submissions
            .iter_mut()
            .find(|submission| submission.submission_id == *submission_id)
            .unwrap_or_else(|| panic!("extra file targets unknown submission `{submission_id}`"));
        submission.files.push(file.clone());
    }
    let mode = options.mode.unwrap_or(ComparisonMode::Exhaustive);
    let budget = options.candidate_budget;
    prepare_fixture_run(submissions, |manifest| {
        if mode == ComparisonMode::Candidate {
            configure_candidate_manifest(manifest, budget);
        }
    })
}

/// Run the real lexical-only offline pipeline (no model boundary, no scorer,
/// no fabricated score). Returns the complete `PipelineOutput`.
pub fn run_lexical(prepared: &PreparedRun, manifest: &RunManifest) -> PipelineOutput {
    run_pipeline(prepared, PipelineOptions::lexical_only(manifest))
        .expect("lexical-only fixture pipeline must succeed")
}

/// Run the lexical-only pipeline with an actual exhaustive recall reference
/// bound to the prepared run's verified snapshot and scope, returning binding
/// errors to the caller.
pub fn try_run_lexical_with_reference(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    reference: &ExhaustiveRecallReference,
) -> Result<PipelineOutput, DetectionError> {
    run_pipeline(
        prepared,
        PipelineOptions::lexical_only(manifest).with_recall_reference(reference),
    )
}

/// Run the lexical-only pipeline with an actual exhaustive recall reference
/// bound to the prepared run's verified snapshot and scope.
pub fn run_lexical_with_reference(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    reference: &ExhaustiveRecallReference,
) -> PipelineOutput {
    try_run_lexical_with_reference(prepared, manifest, reference)
        .expect("lexical-only fixture pipeline with reference must succeed")
}

/// All eligible canonical pair ids of a prepared run in canonical order.
pub fn all_eligible_pair_ids(prepared: &PreparedRun) -> Vec<String> {
    eligible_pair_ids(prepared).collect()
}

/// Exhaustive reference over every eligible pair of the prepared run.
pub fn reference_for(prepared: &PreparedRun, label: &str) -> ExhaustiveRecallReference {
    ExhaustiveRecallReference::for_prepared(
        prepared,
        all_eligible_pair_ids(prepared),
        label.to_owned(),
    )
}

/// Complete real fixture binding canonical package files, the decoded package,
/// the linked development projection, one prepared run, and one lexical
/// pipeline output. Tests may clone the bundle/output to exercise rejection of
/// inconsistent snapshots, scopes, hashes, offsets, and references.
pub struct EvaluationFixture {
    pub fixture: SyntheticFixture,
    pub example_ids: Vec<String>,
    pub reversed: BTreeSet<String>,
    pub package_files: BTreeMap<String, Vec<u8>>,
    pub full_package_files: BTreeMap<String, Vec<u8>>,
    pub decoded_package: DecodedPackage,
    pub bundle: EvaluationBundle,
    pub prepared: PreparedRun,
    pub manifest: RunManifest,
    pub output: PipelineOutput,
    pub recall_reference: Option<ExhaustiveRecallReference>,
}

/// Produce a fresh verified package projection and its authorized resolver over
/// the fixture's canonical development-subset package files.
pub fn fresh_package_projection(fixture: &EvaluationFixture) -> ProjectedPackage {
    project_development_package_files(&fixture.package_files)
        .expect("canonical development package must project")
}

/// Build a complete fixture from selected public synthetic examples.
pub fn evaluation_fixture(
    example_ids: &[&str],
    reversed: &[&str],
    options: &FixtureRunOptions,
    with_exhaustive_reference: bool,
) -> EvaluationFixture {
    evaluation_fixture_with(
        example_ids,
        reversed,
        options,
        with_exhaustive_reference,
        |_| {},
    )
}

/// Build a complete package-based fixture after configuring the typed package
/// inputs before the real package writer seals them.
pub fn evaluation_fixture_with(
    example_ids: &[&str],
    reversed: &[&str],
    options: &FixtureRunOptions,
    with_exhaustive_reference: bool,
    configure: impl FnOnce(&mut PackageBuildParts),
) -> EvaluationFixture {
    let fixture = SyntheticFixture::load();
    let rows: Vec<(&str, Split)> = example_ids.iter().map(|id| (*id, Split::Train)).collect();
    let package = canonical_package_fixture_with(&fixture, &rows, reversed, configure);
    let projected = project_development_package_files(&package.subset_files)
        .expect("canonical development_subset package must project");
    let bundle = projected.into_parts().0;
    assert!(
        bundle.package_projection.is_some(),
        "development package projection must carry linked provenance"
    );
    bundle
        .verify_linked_projection()
        .expect("linked package projection must verify");
    assert_eq!(
        bundle.split_proof, package.decoded_subset.split_proof,
        "original package proof must be preserved unchanged"
    );
    assert_eq!(
        bundle.exchange, package.decoded_subset.exchange,
        "six-field exchange rows must be preserved unchanged"
    );
    let (prepared, manifest) = build_prepared(&fixture, example_ids, options);
    let recall_reference = with_exhaustive_reference
        .then(|| reference_for(&prepared, "synthetic-exhaustive-development-reference"));
    let output = match recall_reference.as_ref() {
        Some(reference) => run_lexical_with_reference(&prepared, &manifest, reference),
        None => run_lexical(&prepared, &manifest),
    };
    assert_eq!(
        output.provenance.input_snapshot_sha256,
        prepared
            .verify_input_snapshot_sha256()
            .expect("prepared fixture snapshot verifies")
    );
    EvaluationFixture {
        fixture,
        example_ids: example_ids
            .iter()
            .map(|id| (*id).to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        reversed: reversed.iter().map(|id| (*id).to_owned()).collect(),
        package_files: package.subset_files,
        full_package_files: package.full_files,
        decoded_package: package.decoded_subset,
        bundle,
        prepared,
        manifest,
        output,
        recall_reference,
    }
}

/// Independently computed file-aware evidence metrics over projected
/// exchange-oriented spans for the examples the evaluator retrieves.
///
/// Matching follows the frozen protocol: spans are grouped per exchange side,
/// must share canonical file identity (`file_id` plus `content_sha256`), and
/// must overlap positively before greedy descending-IoU selection with
/// `(predicted, gold)` index tie-breaks. The projection has already verified
/// hashes, lengths, and UTF-8 boundaries, so only retrieved examples contribute
/// and offset/hash validity are 1.0 whenever spans are present.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpectedEvidenceMetrics {
    pub total_spans: usize,
    pub offset_validity: f64,
    pub hash_validity: Option<f64>,
    pub span_precision: Option<f64>,
    pub span_recall: Option<f64>,
    pub mean_iou: Option<f64>,
    pub matched_spans: usize,
    pub predicted_spans: usize,
    pub gold_spans: usize,
    pub top_evidence_contains_copied_passage_rate: Option<f64>,
    pub top_evidence_examples: usize,
}

pub fn expected_evidence_metrics(
    input: &EvaluationInput<'_>,
    retrieved_ids: &BTreeSet<&str>,
) -> ExpectedEvidenceMetrics {
    fn same_identity(left: &EvaluationSpan<'_>, right: &EvaluationSpan<'_>) -> bool {
        left.file_id == right.file_id && left.content_sha256 == right.content_sha256
    }

    let mut retrieved: Vec<&str> = retrieved_ids.iter().copied().collect();
    retrieved.sort_unstable();
    let mut matched_pairs: Vec<f64> = Vec::new();
    let mut predicted_total = 0usize;
    let mut gold_total = 0usize;
    let mut top_evidence_examples = 0usize;
    let mut top_evidence_hits = 0usize;
    for example_id in retrieved {
        let gold = input
            .gold_spans
            .get(example_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let predicted = input
            .predicted_spans
            .get(example_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for side in [Side::Left, Side::Right] {
            let gold_side: Vec<&EvaluationSpan<'_>> =
                gold.iter().filter(|span| span.side == side).collect();
            let predicted_side: Vec<&EvaluationSpan<'_>> =
                predicted.iter().filter(|span| span.side == side).collect();
            gold_total += gold_side.len();
            predicted_total += predicted_side.len();
            let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
            for (predicted_index, predicted_span) in predicted_side.iter().enumerate() {
                for (gold_index, gold_span) in gold_side.iter().enumerate() {
                    if !same_identity(predicted_span, gold_span) {
                        continue;
                    }
                    let overlap = predicted_span.end_byte.min(gold_span.end_byte) as i64
                        - predicted_span.start_byte.max(gold_span.start_byte) as i64;
                    if overlap > 0 {
                        let union = predicted_span.end_byte.max(gold_span.end_byte) as i64
                            - predicted_span.start_byte.min(gold_span.start_byte) as i64;
                        candidates.push((
                            overlap as f64 / union as f64,
                            predicted_index,
                            gold_index,
                        ));
                    }
                }
            }
            candidates.sort_by(|left, right| {
                right
                    .0
                    .total_cmp(&left.0)
                    .then(left.1.cmp(&right.1))
                    .then(left.2.cmp(&right.2))
            });
            let mut used_predicted = BTreeSet::new();
            let mut used_gold = BTreeSet::new();
            for (iou, predicted_index, gold_index) in candidates {
                if used_predicted.contains(&predicted_index) || used_gold.contains(&gold_index) {
                    continue;
                }
                used_predicted.insert(predicted_index);
                used_gold.insert(gold_index);
                matched_pairs.push(iou);
            }
            if !gold_side.is_empty() {
                top_evidence_examples += 1;
                if let Some(top) = predicted_side.first()
                    && gold_side.iter().any(|gold_span| {
                        same_identity(top, gold_span)
                            && top.end_byte.min(gold_span.end_byte) as i64
                                - top.start_byte.max(gold_span.start_byte) as i64
                                > 0
                    })
                {
                    top_evidence_hits += 1;
                }
            }
        }
    }
    let total_spans = gold_total + predicted_total;
    let matched = matched_pairs.len();
    ExpectedEvidenceMetrics {
        total_spans,
        offset_validity: if total_spans > 0 { 1.0 } else { 0.0 },
        hash_validity: (total_spans > 0).then_some(1.0),
        span_precision: (predicted_total > 0).then(|| matched as f64 / predicted_total as f64),
        span_recall: (gold_total > 0).then(|| matched as f64 / gold_total as f64),
        mean_iou: (matched > 0).then(|| matched_pairs.iter().sum::<f64>() / matched as f64),
        matched_spans: matched,
        predicted_spans: predicted_total,
        gold_spans: gold_total,
        top_evidence_contains_copied_passage_rate: (top_evidence_examples > 0)
            .then(|| top_evidence_hits as f64 / top_evidence_examples as f64),
        top_evidence_examples,
    }
}

/// Scalar metric estimate projected from the real evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct RealMetricView {
    pub value: Option<f64>,
    pub n: usize,
    pub status: String,
}

impl RealMetricView {
    pub fn new(value: Option<f64>, n: usize, status: impl Into<String>) -> Self {
        Self {
            value,
            n,
            status: status.into(),
        }
    }
}

/// Candidate coverage recall estimate projected from the real evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct RealRecallView {
    pub value: Option<f64>,
    pub n: usize,
    pub status: String,
}

/// Coverage section projected from the real evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct RealCoverageView {
    pub mode: String,
    pub status: String,
    pub recall: RealRecallView,
    pub copying_positive_recall: RealRecallView,
    pub missed_positive_count: Option<usize>,
    pub missed_positive_ids: Option<Vec<String>>,
    pub ledger: BTreeMap<String, i64>,
    pub scoring_coverage: EvaluationValue,
    pub retrieval_coverage: EvaluationValue,
}

/// Precision-target status projected from the real evaluator report.
#[derive(Clone, Debug, PartialEq)]
pub struct RealPrecisionTargetView {
    pub target_precision: f64,
    pub recall_at_target_precision: Option<f64>,
    pub status: String,
    pub reason: Option<String>,
    pub fallback_to: Vec<String>,
    pub fallback_output: Option<String>,
    pub raw_score_threshold: Option<f64>,
    pub precision_at_target_precision: Option<f64>,
    pub calibration_artifact_id: Option<String>,
    pub calibration_artifact_sha256: Option<String>,
}

/// Aggregate view of one real `ModelEvaluator.evaluate` report for integration
/// assertions.
#[derive(Clone, Debug, PartialEq)]
pub struct RealEvaluationView {
    pub evidence: ExpectedEvidenceMetrics,
    pub evidence_status: String,
    pub evidence_excluded_missing_prediction_examples: Option<u64>,
    pub evidence_excluded_skipped_gold_examples: Option<u64>,
    pub evidence_exclusion_reason_counts: BTreeMap<String, u64>,
    pub coverage: RealCoverageView,
    pub average_precision: RealMetricView,
    pub metrics: BTreeMap<String, RealMetricView>,
    pub precision_target: RealPrecisionTargetView,
    pub calibration: EvaluationValue,
    pub provenance: BTreeMap<String, String>,
    pub n_usable: usize,
    pub exclusions_not_evaluated: usize,
    pub evaluator_version: String,
    /// Verified input snapshot digest exposed through evaluator provenance.
    pub content_snapshot_digest: String,
}

/// Build lexical-only pipeline options with an optional explicit recall
/// reference.
pub fn evaluation_options<'a>(
    manifest: &'a RunManifest,
    recall_reference: Option<&'a ExhaustiveRecallReference>,
) -> PipelineOptions<'a> {
    let mut options = PipelineOptions::lexical_only(manifest);
    if let Some(reference) = recall_reference {
        options = options.with_recall_reference(reference);
    }
    options
}

/// Invoke the real in-process evaluator through the public Bridge runner using
/// the lexical-only pipeline options and an optional explicit recall reference.
///
/// The runner preflights split isolation, runs the real pipeline, projects the
/// validated evaluation input internally, and calls the real Python
/// `ModelEvaluator.evaluate`; this helper only maps the report into test-facing
/// aggregate fields.
pub fn run_real_evaluation(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut dyn AuthorizedContentResolver,
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<RealEvaluationView, DetectionError> {
    let options = evaluation_options(manifest, recall_reference);
    let report = run_evaluation(prepared, options, bundle, split, resolver)?;
    Ok(real_evaluation_view(report))
}

/// Invoke the real evaluator through the verified package-based runner over
/// the fixture's canonical development-subset package and its authorized
/// package resolver.
pub fn evaluate_fixture_real(
    fixture: &EvaluationFixture,
    split: Split,
) -> Result<RealEvaluationView, DetectionError> {
    let mut projected = fresh_package_projection(fixture);
    let options = evaluation_options(&fixture.manifest, fixture.recall_reference.as_ref());
    let report = run_package_evaluation(
        &fixture.prepared,
        options,
        &mut projected,
        split,
        None,
        None,
    )?;
    Ok(real_evaluation_view(report))
}

pub fn real_evaluation_view(
    report: homework_core::evaluation::EvaluationReport,
) -> RealEvaluationView {
    let evidence = &report.evidence;
    let (copying_value, copying_n, copying_status) = match &report.coverage.copying_positive_recall
    {
        Some(recall) => (recall.value, recall.n as usize, recall.status.clone()),
        None => (None, 0, "unavailable".to_owned()),
    };
    let average_precision = match report.metrics.get("average_precision") {
        Some(metric) => RealMetricView {
            value: metric.value,
            n: metric.n as usize,
            status: metric.status.clone(),
        },
        None => RealMetricView {
            value: None,
            n: 0,
            status: "missing".to_owned(),
        },
    };
    let evidence = ExpectedEvidenceMetrics {
        total_spans: evidence.total_spans.unwrap_or(0) as usize,
        offset_validity: evidence.offset_validity.unwrap_or(0.0),
        hash_validity: evidence.hash_validity,
        span_precision: evidence.span_precision,
        span_recall: evidence.span_recall,
        mean_iou: evidence.mean_iou,
        matched_spans: evidence.matched_spans.unwrap_or(0) as usize,
        predicted_spans: evidence.predicted_spans.unwrap_or(0) as usize,
        gold_spans: evidence.gold_spans.unwrap_or(0) as usize,
        top_evidence_contains_copied_passage_rate: evidence
            .top_evidence_contains_copied_passage_rate,
        top_evidence_examples: evidence.top_evidence_examples.unwrap_or(0) as usize,
    };
    RealEvaluationView {
        evidence,
        evidence_status: report.evidence.status.clone(),
        evidence_excluded_missing_prediction_examples: report
            .evidence
            .excluded_missing_prediction_examples,
        evidence_excluded_skipped_gold_examples: report.evidence.excluded_skipped_gold_examples,
        evidence_exclusion_reason_counts: report.evidence.exclusion_reason_counts.clone(),
        coverage: RealCoverageView {
            mode: report.coverage.mode.clone(),
            status: report.coverage.status.clone(),
            recall: RealRecallView {
                value: report.coverage.recall.value,
                n: report.coverage.recall.n as usize,
                status: report.coverage.recall.status.clone(),
            },
            copying_positive_recall: RealRecallView {
                value: copying_value,
                n: copying_n,
                status: copying_status,
            },
            missed_positive_count: report
                .coverage
                .missed_positive_count
                .map(|count| count as usize),
            missed_positive_ids: report.coverage.missed_positive_ids.clone(),
            ledger: report
                .coverage
                .ledger
                .iter()
                .map(|(key, value)| (key.clone(), *value as i64))
                .collect(),
            scoring_coverage: report.coverage.scoring_coverage.clone(),
            retrieval_coverage: report.coverage.retrieval_coverage.clone(),
        },
        average_precision,
        metrics: report
            .metrics
            .iter()
            .map(|(key, metric)| {
                (
                    key.clone(),
                    RealMetricView {
                        value: metric.value,
                        n: metric.n as usize,
                        status: metric.status.clone(),
                    },
                )
            })
            .collect(),
        precision_target: RealPrecisionTargetView {
            target_precision: report.precision_target.target_precision,
            recall_at_target_precision: report.precision_target.recall_at_target_precision,
            status: report.precision_target.status.clone(),
            reason: report.precision_target.reason.clone(),
            fallback_to: report.precision_target.fallback_to.clone(),
            fallback_output: report.precision_target.fallback_output.clone(),
            raw_score_threshold: report.precision_target.raw_score_threshold,
            precision_at_target_precision: report.precision_target.precision_at_target_precision,
            calibration_artifact_id: report.precision_target.calibration_artifact_id.clone(),
            calibration_artifact_sha256: report
                .precision_target
                .calibration_artifact_sha256
                .clone(),
        },
        calibration: report.calibration.clone(),
        provenance: report.provenance.clone(),
        n_usable: report.dataset.n_usable as usize,
        exclusions_not_evaluated: report.exclusions.get("not_evaluated").copied().unwrap_or(0)
            as usize,
        evaluator_version: report.evaluator_version.clone(),
        content_snapshot_digest: report
            .provenance
            .get("content_snapshot_digest")
            .cloned()
            .unwrap_or_default(),
    }
}

static NEXT_CALIBRATION_DIR: AtomicU64 = AtomicU64::new(0);

/// Verified calibration files generated by A's real development-package
/// artifact builder. The directory is removed on drop.
pub struct GeneratedCalibration {
    directory: PathBuf,
    pub artifact_path: PathBuf,
    pub quality_report_path: PathBuf,
    pub artifact_id: String,
    pub version: String,
    pub schema: String,
    pub target: String,
    pub reference_population: String,
    pub base_rate: f64,
    pub artifact_sha256: String,
    pub quality_report_sha256: String,
    pub scorer_path: PathBuf,
    pub scorer_sha256: String,
    pub artifact: CalibrationArtifact,
    pub provenance: ArtifactProvenance,
}

impl Drop for GeneratedCalibration {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl GeneratedCalibration {
    pub fn binding(&self) -> CalibrationFileBinding {
        CalibrationFileBinding {
            artifact_path: self.artifact_path.clone(),
            expected_artifact_sha256: self.artifact_sha256.clone(),
            quality_report_path: Some(self.quality_report_path.clone()),
            expected_quality_report_sha256: Some(self.quality_report_sha256.clone()),
            scorer_path: Some(self.scorer_path.clone()),
            expected_scorer_sha256: Some(self.scorer_sha256.clone()),
        }
    }

    pub fn calibration_input(&self) -> CalibrationInput<'_> {
        CalibrationInput::Supplied {
            artifact: &self.artifact,
            provenance: &self.provenance,
        }
    }
}

fn write_package_files_to_directory(
    root: &Path,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for (relative, bytes) in files {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::write(&path, bytes).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn extract_platt_parameters(value: &Bound<'_, PyAny>) -> PyResult<PlattParameters> {
    Ok(PlattParameters {
        slope: value.get_item("slope")?.extract()?,
        intercept: value.get_item("intercept")?.extract()?,
    })
}

fn extract_calibration_artifact(artifact: &Bound<'_, PyAny>) -> PyResult<CalibrationArtifact> {
    let global_value = artifact.get_item("global_params")?;
    let global_params = if global_value.is_none() {
        None
    } else {
        Some(extract_platt_parameters(&global_value)?)
    };
    let strata_value = artifact.get_item("strata_params")?;
    let strata_dict = strata_value.cast::<PyDict>()?;
    let mut strata_params = BTreeMap::new();
    for (key, value) in strata_dict.iter() {
        strata_params.insert(key.extract::<String>()?, extract_platt_parameters(&value)?);
    }
    let mut support_records = Vec::new();
    for item in artifact.get_item("support_records")?.try_iter()? {
        let record = item?;
        let reason_value = record.get_item("reason")?;
        let reason = if reason_value.is_none() {
            None
        } else {
            Some(reason_value.extract::<String>()?)
        };
        support_records.push(CalibrationSupportRecord {
            key: record.get_item("key")?.extract()?,
            fit_positives: record.get_item("fit_positives")?.extract()?,
            fit_negatives: record.get_item("fit_negatives")?.extract()?,
            fit_groups: record.get_item("fit_groups")?.extract()?,
            check_positives: record.get_item("check_positives")?.extract()?,
            check_negatives: record.get_item("check_negatives")?.extract()?,
            check_groups: record.get_item("check_groups")?.extract()?,
            supported: record.get_item("supported")?.extract()?,
            reason,
        });
    }
    let mut stratum_names = Vec::new();
    for item in artifact.get_item("stratum_names")?.try_iter()? {
        stratum_names.push(item?.extract::<String>()?);
    }
    let applicability_value = artifact.get_item("applicability")?;
    let applicability_dict = applicability_value.cast::<PyDict>()?;
    let mut applicability = BTreeMap::new();
    for (key, value) in applicability_dict.iter() {
        let bounds = value.cast::<PyList>()?;
        applicability.insert(
            key.extract::<String>()?,
            ApplicabilityRange {
                lower: bounds.get_item(0)?.extract()?,
                upper: bounds.get_item(1)?.extract()?,
            },
        );
    }
    Ok(CalibrationArtifact {
        schema: artifact.get_item("schema")?.extract()?,
        artifact_id: artifact.get_item("artifact_id")?.extract()?,
        version: artifact.get_item("version")?.extract()?,
        target: artifact.get_item("target")?.extract()?,
        reference_population: artifact.get_item("reference_population")?.extract()?,
        base_rate: artifact.get_item("base_rate")?.extract()?,
        global_params,
        strata_params,
        support_records,
        stratum_names,
        applicability,
        min_positives: artifact.get_item("min_positives")?.extract()?,
        min_negatives: artifact.get_item("min_negatives")?.extract()?,
        min_groups: artifact.get_item("min_groups")?.extract()?,
        uncertainty_z: artifact.get_item("uncertainty_z")?.extract()?,
    })
}

/// Generate a real calibration artifact and separate quality report from a
/// canonical `development_subset` package directory using A's Python builder.
/// The returned Rust artifact is decoded from the exact verified file fields so
/// the bridge can compare loaded and supplied artifacts field-for-field.
pub fn generate_calibration_files(
    package_files: &BTreeMap<String, Vec<u8>>,
) -> GeneratedCalibration {
    let sequence = NEXT_CALIBRATION_DIR.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "homework-evaluation-calibration-{}-{sequence}",
        std::process::id()
    ));
    let package_dir = directory.join("package");
    let artifact_dir = directory.join("artifacts");
    fs::create_dir_all(&package_dir).expect("calibration package directory must be creatable");
    fs::create_dir_all(&artifact_dir).expect("calibration artifact directory must be creatable");
    write_package_files_to_directory(&package_dir, package_files)
        .expect("canonical package files must be writable to the calibration directory");

    let model_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/src");
    let (artifact, report_sha256, artifact_sha256, scorer_sha256) = Python::attach(
        |py| -> PyResult<(CalibrationArtifact, String, String, String)> {
            let sys = PyModule::import(py, "sys")?;
            sys.getattr("path")?
                .call_method1("insert", (0, model_src.to_string_lossy().to_string()))?;
            let development = PyModule::import(py, "homework_model.development_package")?;
            let debug = PyModule::import(py, "homework_model.debug")?;
            let built = development.call_method1(
                "build_development_artifacts",
                (package_dir.to_string_lossy().to_string(),),
            )?;
            debug.call_method1(
                "write_artifacts",
                (built, artifact_dir.to_string_lossy().to_string()),
            )?;
            let json = PyModule::import(py, "json")?;
            let path_class = PyModule::import(py, "pathlib")?.getattr("Path")?;
            let artifact_text: String = path_class
                .call1((artifact_dir
                    .join("calibrator.json")
                    .to_string_lossy()
                    .to_string(),))?
                .call_method0("read_text")?
                .extract()?;
            let manifest_text: String = path_class
                .call1((artifact_dir
                    .join("manifest.json")
                    .to_string_lossy()
                    .to_string(),))?
                .call_method0("read_text")?
                .extract()?;
            let artifact = json.call_method1("loads", (artifact_text,))?;
            let manifest = json.call_method1("loads", (manifest_text,))?;
            let artifacts = manifest.get_item("artifacts")?;
            let calibration_entry = artifacts.get_item("calibration_report")?;
            let scorer_entry = artifacts.get_item("scorer")?;
            let report_sha256: String = calibration_entry.get_item("sha256")?.extract()?;
            let artifact_sha256: String =
                calibration_entry.get_item("artifact_sha256")?.extract()?;
            let scorer_sha256: String = scorer_entry.get_item("sha256")?.extract()?;
            Ok((
                extract_calibration_artifact(&artifact)?,
                report_sha256,
                artifact_sha256,
                scorer_sha256,
            ))
        },
    )
    .expect("real calibration artifact generation must succeed");

    let artifact_path = artifact_dir.join("calibrator.json");
    let quality_report_path = artifact_dir.join("calibration_report.json");
    let scorer_path = artifact_dir.join("scorer.json");
    assert_eq!(
        sha256_hex(&fs::read(&artifact_path).expect("calibrator file must exist")),
        artifact_sha256
    );
    assert_eq!(
        sha256_hex(&fs::read(&quality_report_path).expect("calibration report file must exist")),
        report_sha256
    );
    assert_eq!(
        sha256_hex(&fs::read(&scorer_path).expect("scorer file must exist")),
        scorer_sha256
    );
    let schema = artifact.schema.clone();
    let artifact_id = artifact.artifact_id.clone();
    let version = artifact.version.clone();
    let target = artifact.target.clone();
    let reference_population = artifact.reference_population.clone();
    let base_rate = artifact.base_rate;
    artifact
        .validate()
        .expect("decoded Rust calibration artifact must validate");
    let provenance = ArtifactProvenance {
        artifact_id: artifact_id.clone(),
        version: version.clone(),
        artifact_sha256: artifact_sha256.clone(),
    };
    GeneratedCalibration {
        directory,
        artifact_path,
        quality_report_path,
        artifact_id,
        version,
        schema,
        target,
        reference_population,
        base_rate,
        artifact_sha256,
        quality_report_sha256: report_sha256,
        scorer_path,
        scorer_sha256,
        artifact,
        provenance,
    }
}

/// Calibration package rows: a replay-valid `grouped-split/1` allocation over
/// public synthetic development examples. Fourteen synthetic `train` rows
/// exercise both classes, three eligible `calibration` components put both
/// classes in the fit partition with a non-empty check partition, and three
/// eligible `test` rows complete the full package. No rows are fabricated.
pub const CALIBRATION_PACKAGE_ROWS: &[(&str, Split)] = &[
    ("syn2-ex-001", Split::Train),
    ("syn2-ex-002", Split::Train),
    ("syn2-ex-003", Split::Train),
    ("syn2-ex-004", Split::Train),
    ("syn2-ex-005", Split::Train),
    ("syn2-ex-006", Split::Train),
    ("syn2-ex-007", Split::Train),
    ("syn2-ex-008", Split::Calibration),
    ("syn2-ex-009", Split::Test),
    ("syn2-ex-010", Split::Test),
    ("syn2-ex-011", Split::Train),
    ("syn2-ex-012", Split::Train),
    ("syn2-ex-013", Split::Train),
    ("syn2-ex-014", Split::Train),
    ("syn2-ex-015", Split::Train),
    ("syn2-ex-016", Split::Train),
    ("syn2-ex-018", Split::Test),
    ("syn2-ex-020", Split::Calibration),
    ("syn2-ex-021", Split::Train),
    ("syn2-ex-022", Split::Calibration),
];

/// Build the canonical development-subset package files used to generate real
/// calibration files through A.
pub fn calibration_package_files(fixture: &SyntheticFixture) -> BTreeMap<String, Vec<u8>> {
    let package = canonical_package_fixture(fixture, CALIBRATION_PACKAGE_ROWS, &[]);
    package.subset_files
}
