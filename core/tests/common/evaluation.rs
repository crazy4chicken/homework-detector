//! Reusable evaluation-boundary fixtures built from the committed public
//! synthetic development fixture (`datasets/fixtures/m1-synthetic-v2`) and the
//! real prepared Core pipeline.
//!
//! These fixtures are structural development material only. They never embed a
//! mock scorer, substitute evaluator, or fabricated score: the Core pipeline is
//! run lexical-only (`PipelineOptions::lexical_only`), so every `PairHandoff`
//! keeps `raw_score == None` unless a real compatible scorer is supplied later.
//! Raw fixture bytes are held only in-memory for authorized resolution and are
//! never placed in the six-field exchange or companion metadata.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyModule};

use homework_core::coverage::{ExhaustiveRecallReference, eligible_pair_ids};
use homework_core::evaluation::{EvaluationInput, EvaluationSpan, run_evaluation};
use homework_core::pipeline::{PipelineOptions, PipelineOutput, run_pipeline};
use homework_core::{
    CandidatePolicy, CandidateSignal, ComparisonMode, DetectionError, MediaType, PreparedRun,
    RawFile, RunManifest, Submission,
};
use homework_datasets::{
    Adjudication, CalibrationPart, ContentManifest, ContentManifestEntry, DatasetScope,
    DatasetSplitExchange, EvaluationBundle, ExampleMetadata, ExampleStratum, ForcedConstraints,
    HardNegativeClass, InMemoryAuthorizedContentResolver, Label, LeakageUnit, LeakageUnitKind,
    NEAR_DUPLICATE_VERSION, PackageKind, Side, Split, SplitExample, SplitProof, StoredContentFile,
    StoredExampleContent, SupportingSpan,
};

use super::{
    RUN_ASSIGNMENT, RUN_COHORT, encode, input_with, manifest_for, memberships, param, seal,
    sha256_hex,
};

pub const FIXTURE_RELATIVE_DIR: &str = "../datasets/fixtures/m1-synthetic-v2";
pub const FIXTURE_ID: &str = "m1-synthetic-development-v2";
pub const BUNDLE_ID: &str = "m1-synthetic-evaluation-bundle";
pub const BUNDLE_SCOPE_ID: &str = "m1-synthetic-evaluation-scope-v1";
pub const SPLIT_POLICY_VERSION: &str = "grouped-split/1";
pub const SPLIT_SEED: &str = "m1-synthetic-development-seed-v1";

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
        adjudicator: json_string(value, "adjudicator")?,
        adjudicated_on: json_string(value, "adjudicated_on")?,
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
    pub component_id: String,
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

            assert_eq!(json_string(&manifest, "fixture_id")?, FIXTURE_ID);
            let ontology_version = json_string(&manifest, "ontology_version")?;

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
                    component_id: component_id_for(&[example_id.as_str()]),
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

// ---------------------------------------------------------------------------
// Real datasets EvaluationBundle construction
// ---------------------------------------------------------------------------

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

/// Build a real, sealed bundle with explicit per-example split assignment.
///
/// Off-train rows in this development fixture are marked non-synthetic in
/// companion metadata so the sealed bundle validates; this exists only to
/// construct split-isolation rejection cases over committed fixture bytes.
/// Omitted splits are populated with unused committed fixture examples so the
/// sealed full package carries non-empty train, calibration, and test splits.
pub fn build_bundle_with_splits(
    fixture: &SyntheticFixture,
    rows: &[(&str, Split)],
    reversed: &[&str],
) -> EvaluationBundle {
    assert!(
        !rows.is_empty(),
        "bundle fixture requires at least one example"
    );
    let mut split_by_id: BTreeMap<String, Split> = rows
        .iter()
        .map(|(id, split)| ((*id).to_owned(), *split))
        .collect();
    assert_eq!(
        split_by_id.len(),
        rows.len(),
        "split selection must be unique"
    );
    for example_id in split_by_id.keys() {
        assert!(
            fixture.examples.contains_key(example_id.as_str()),
            "unknown synthetic fixture example `{example_id}`"
        );
    }
    for missing_split in [Split::Train, Split::Calibration, Split::Test] {
        if split_by_id.values().any(|split| *split == missing_split) {
            continue;
        }
        let filler = fixture
            .examples
            .keys()
            .find(|example_id| !split_by_id.contains_key(example_id.as_str()))
            .unwrap_or_else(|| {
                panic!("fixture has no unused example to populate the {missing_split:?} split")
            });
        split_by_id.insert(filler.clone(), missing_split);
    }
    let example_ids: Vec<&str> = split_by_id.keys().map(String::as_str).collect();
    let selected = fixture.selected(&example_ids);
    let reversed_set: BTreeSet<&str> = reversed.iter().copied().collect();
    let mut exchange_rows = Vec::with_capacity(selected.len());
    let mut metadata = BTreeMap::new();
    let mut adjudications = BTreeMap::new();
    let mut strata = BTreeMap::new();
    let mut entries = Vec::new();
    let mut component_ids_by_split: BTreeMap<Split, BTreeSet<String>> = BTreeMap::from([
        (Split::Train, BTreeSet::new()),
        (Split::Calibration, BTreeSet::new()),
        (Split::Test, BTreeSet::new()),
    ]);
    let mut unsupported_tags = BTreeSet::new();
    let mut hard_negative_counts: BTreeMap<HardNegativeClass, BTreeMap<Split, u64>> =
        HardNegativeClass::ALL
            .into_iter()
            .map(|class| {
                (
                    class,
                    BTreeMap::from([(Split::Train, 0), (Split::Calibration, 0), (Split::Test, 0)]),
                )
            })
            .collect();
    let mut selection_hasher = String::from("bundle-selection-v1\n");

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
        selection_hasher.push_str(&format!(
            "{}:{}:{}:{}:{:?}\n",
            example.example_id, left_id, right_id, reversed_row, row_split
        ));
        exchange_rows.push(SplitExample {
            example_id: example.example_id.clone(),
            left_id,
            right_id,
            label: example.label,
            split: row_split,
            source_group_id: example.source_group_id.clone(),
        });
        metadata.insert(
            example.example_id.clone(),
            ExampleMetadata {
                hard_negative_class: example.hard_negative_class,
                synthetic: example.synthetic && row_split == Split::Train,
                adjudication_id: example.adjudication_id.clone(),
                component_id: example.component_id.clone(),
            },
        );
        if let Some(class) = example.hard_negative_class {
            *hard_negative_counts
                .get_mut(&class)
                .expect("all classes initialized")
                .get_mut(&row_split)
                .expect("all splits initialized") += 1;
        }

        let mut adjudication = example.adjudication.clone();
        if reversed_row {
            for span in &mut adjudication.supporting_spans {
                span.side = swapped_side(span.side);
            }
        }
        adjudication.supporting_spans.sort_by(|left, right| {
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
        adjudications.insert(adjudication.adjudication_id.clone(), adjudication);
        strata.insert(example.example_id.clone(), example.stratum.clone());
        for tag in example.stratum.unsupported_tags() {
            unsupported_tags.insert(tag.to_owned());
        }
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
        component_ids_by_split
            .get_mut(&row_split)
            .expect("all splits initialized")
            .insert(example.component_id.clone());
    }
    entries.sort_by(|left, right| {
        (left.example_id.as_str(), left.side, left.file_id.as_str()).cmp(&(
            right.example_id.as_str(),
            right.side,
            right.file_id.as_str(),
        ))
    });

    let selection_hash = sha256_hex(selection_hasher.as_bytes());
    let bundle_version = format!("1.0.0+{}", &selection_hash[..16]);
    let mut counts_by_split = BTreeMap::from([
        (Split::Train, 0u64),
        (Split::Calibration, 0u64),
        (Split::Test, 0u64),
    ]);
    for row in &exchange_rows {
        *counts_by_split
            .get_mut(&row.split)
            .expect("all splits initialized") += 1;
    }
    let group_counts: BTreeMap<Split, u64> = component_ids_by_split
        .iter()
        .map(|(split, ids)| (*split, ids.len() as u64))
        .collect();
    let example_counts = counts_by_split.clone();
    let deviations = BTreeMap::from([
        (Split::Train, 0i64),
        (Split::Calibration, 0i64),
        (Split::Test, 0i64),
    ]);
    let unit_assignments: BTreeMap<Split, Vec<LeakageUnit>> = component_ids_by_split
        .iter()
        .map(|(split, ids)| {
            (
                *split,
                ids.iter()
                    .map(|id| LeakageUnit {
                        kind: LeakageUnitKind::NearDuplicateCluster,
                        id: id.clone(),
                    })
                    .collect(),
            )
        })
        .collect();

    let calibration_components: Vec<String> = component_ids_by_split
        .get(&Split::Calibration)
        .expect("all splits initialized")
        .iter()
        .cloned()
        .collect();
    let fit_component_count = (calibration_components.len() + 1) / 2;
    let calibration_fit_component_ids = calibration_components[..fit_component_count].to_vec();
    let calibration_check_component_ids = calibration_components[fit_component_count..].to_vec();
    let calibration_fit_group_count = calibration_fit_component_ids.len() as u64;
    let calibration_check_group_count = calibration_check_component_ids.len() as u64;
    let fit_components: BTreeSet<&str> = calibration_fit_component_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut calibration_partition = BTreeMap::new();
    let mut calibration_fit_example_count = 0u64;
    let mut calibration_check_example_count = 0u64;
    for row in &exchange_rows {
        if row.split != Split::Calibration {
            continue;
        }
        let component_id = metadata
            .get(&row.example_id)
            .expect("calibration row carries companion metadata")
            .component_id
            .as_str();
        if fit_components.contains(component_id) {
            calibration_partition.insert(row.example_id.clone(), CalibrationPart::Fit);
            calibration_fit_example_count += 1;
        } else {
            calibration_partition.insert(row.example_id.clone(), CalibrationPart::Check);
            calibration_check_example_count += 1;
        }
    }

    let split_proof = SplitProof {
        policy_version: SPLIT_POLICY_VERSION.to_owned(),
        seed: SPLIT_SEED.to_owned(),
        ontology_version: fixture.ontology_version.clone(),
        near_duplicate_version: NEAR_DUPLICATE_VERSION.to_owned(),
        counts_by_split,
        unit_assignments,
        target_group_counts: group_counts.clone(),
        actual_group_counts: group_counts,
        target_example_counts: example_counts.clone(),
        group_count_deviations: deviations,
        forced_constraints: ForcedConstraints::default(),
        hard_negative_class_counts: hard_negative_counts,
        calibration_fit_component_ids,
        calibration_check_component_ids,
        calibration_fit_group_count,
        calibration_check_group_count,
        calibration_fit_example_count,
        calibration_check_example_count,
        blocked_or_unsupported_strata: unsupported_tags.into_iter().collect(),
        zero_crossing_verified: true,
        near_duplicate_edges_crossing_splits: 0,
        synthetic_train_only_verified: true,
        held_out_unit_kind: None,
        exchange_sha256: "0".repeat(64),
        metadata_sha256: "0".repeat(64),
        adjudication_sha256: "0".repeat(64),
        content_manifest_sha256: "0".repeat(64),
        immutable_version: format!("{BUNDLE_ID}/{bundle_version}"),
        package_kind: PackageKind::Full,
        source_package_sha256: None,
        source_split_proof_sha256: None,
    };

    let bundle = EvaluationBundle {
        bundle_id: BUNDLE_ID.to_owned(),
        bundle_version: bundle_version.clone(),
        scope: DatasetScope {
            scope_id: BUNDLE_SCOPE_ID.to_owned(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            cohort_ids: vec![RUN_COHORT.to_owned()],
            cross_cohort_authorized: false,
        },
        ontology_version: fixture.ontology_version.clone(),
        policy_version: SPLIT_POLICY_VERSION.to_owned(),
        seed: SPLIT_SEED.to_owned(),
        exchange: DatasetSplitExchange {
            examples: exchange_rows,
        },
        metadata,
        adjudications,
        strata,
        calibration_partition,
        split_proof,
        content_manifest: ContentManifest { entries },
        package_projection: None,
    };
    let sealed = bundle
        .seal()
        .expect("synthetic evaluation bundle fixture must seal and validate");
    assert_eq!(sealed.bundle_version, bundle_version);
    sealed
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

/// Complete real fixture binding one bundle, one prepared run, and one lexical
/// pipeline output. Tests may clone the bundle/output to exercise rejection of
/// inconsistent snapshots, scopes, hashes, and offsets.
pub struct EvaluationFixture {
    pub fixture: SyntheticFixture,
    pub example_ids: Vec<String>,
    pub reversed: BTreeSet<String>,
    pub bundle: EvaluationBundle,
    pub resolver: InMemoryAuthorizedContentResolver,
    pub prepared: PreparedRun,
    pub manifest: RunManifest,
    pub output: PipelineOutput,
    pub recall_reference: Option<ExhaustiveRecallReference>,
}

/// Build a complete fixture from selected public synthetic examples.
pub fn evaluation_fixture(
    example_ids: &[&str],
    reversed: &[&str],
    options: &FixtureRunOptions,
    with_exhaustive_reference: bool,
) -> EvaluationFixture {
    let fixture = SyntheticFixture::load();
    let bundle = build_bundle(&fixture, example_ids, reversed);
    let resolver = build_resolver(&fixture, &bundle);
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
        bundle,
        resolver,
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
}

/// Redacted view of one real `ModelEvaluator.evaluate` report for integration
/// assertions; it never retains raw submission content.
#[derive(Clone, Debug, PartialEq)]
pub struct RealEvaluationView {
    pub evidence: ExpectedEvidenceMetrics,
    pub evidence_status: String,
    pub coverage: RealCoverageView,
    pub average_precision: RealMetricView,
    pub n_usable: usize,
    pub exclusions_not_evaluated: usize,
    pub evaluator_version: String,
    /// Verified input snapshot digest exposed through evaluator provenance.
    pub content_snapshot_digest: String,
    /// Complete serialized report text (or equivalent rendered aggregate) used
    /// to assert that no raw fixture content leaks into the report.
    pub rendered_report: String,
    /// Rust `Debug` rendering of the returned report wrapper at the adapter
    /// boundary, likewise checked for raw content.
    pub debug_report: String,
}

/// Invoke the real in-process evaluator through the public Bridge runner using
/// the lexical-only pipeline options and an optional explicit recall reference.
///
/// The runner preflights split isolation, runs the real pipeline, projects the
/// validated evaluation input internally, and calls the real Python
/// `ModelEvaluator.evaluate`; this helper only maps the redacted report into
/// test-facing aggregate fields.
pub fn run_real_evaluation(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    bundle: &EvaluationBundle,
    split: Split,
    resolver: &mut InMemoryAuthorizedContentResolver,
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<RealEvaluationView, DetectionError> {
    let mut options = PipelineOptions::lexical_only(manifest);
    if let Some(reference) = recall_reference {
        options = options.with_recall_reference(reference);
    }
    let report = run_evaluation(prepared, options, bundle, split, resolver)?;
    Ok(real_evaluation_view(report))
}

/// Invoke the real evaluator over the complete stored fixture (bundle,
/// prepared run, manifest, resolver, and optional fixture recall reference).
pub fn evaluate_fixture_real(
    fixture: &EvaluationFixture,
    split: Split,
) -> Result<RealEvaluationView, DetectionError> {
    let mut resolver = fixture.resolver.clone();
    run_real_evaluation(
        &fixture.prepared,
        &fixture.manifest,
        &fixture.bundle,
        split,
        &mut resolver,
        fixture.recall_reference.as_ref(),
    )
}

fn real_evaluation_view(report: homework_core::evaluation::EvaluationReport) -> RealEvaluationView {
    let debug_report = format!("{:?}", report);
    let rendered_report = format!("{:#?}", report);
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
        },
        average_precision,
        n_usable: report.dataset.n_usable as usize,
        exclusions_not_evaluated: report.exclusions.get("not_evaluated").copied().unwrap_or(0)
            as usize,
        evaluator_version: report.evaluator_version.clone(),
        content_snapshot_digest: report
            .provenance
            .get("content_snapshot_digest")
            .cloned()
            .unwrap_or_default(),
        rendered_report,
        debug_report,
    }
}
