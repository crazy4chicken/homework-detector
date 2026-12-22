//! Homework dataset-preparation interfaces.
//!
//! Lightweight typed records, enums, and ports only: authorized ingestion,
//! label ontology, leakage-safe group splits, and the six-field split exchange.
//! Implementations and model training live outside this interface crate.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

mod bundle;
mod canonical;
mod fixture;
mod ingestor;
mod json;
mod near_duplicate;
mod package;
mod projection;
mod reader;
mod report;
mod resolver;
mod run;
pub(crate) mod sha256;
mod splitter;
mod validation;

pub use bundle::{
    ContentManifest, ContentManifestEntry, EvaluationBundle, ExampleStratum, HeldOutUnitKind,
    PACKAGE_PROJECTION_VERSION, PackageProofBinding, PackageProjection, SplitProof,
};
pub use canonical::EvaluationArtifactDigests;
pub use fixture::{DevelopmentFixture, FixtureManifest, GenerationProvenance};
pub use ingestor::DefaultDatasetIngestor;
pub use near_duplicate::{
    NearDuplicateEdge, NearDuplicateResult, detect_near_duplicates, normalized_stripped_sequence,
};
pub use package::{
    ConflictResolutionRecord, MAX_DECODED_BYTES_PER_FILE, MAX_SUBMISSIONS, MAX_TOTAL_DECODED_BYTES,
    PACKAGE_SCHEMA_VERSION, PackageAnnotationRecord, PackageCompanionRecord, PackageDigestManifest,
    PackageFileReference, PackageManifest, PackageSubmission, PackageSummary,
    annotations_to_json_string, build_full_package_files, companion_metadata_to_json_string,
    read_package_files, validate_annotations_and_companion,
    validate_annotations_and_companion_with_resolutions, validate_conflict_resolutions,
    validate_content_manifest, validate_package_records, verify_package_digests,
    write_package_files,
};
pub use projection::{
    PackageProjectionMode, ProjectedPackage, project_decoded_package,
    project_development_package_files, project_package_files,
};
pub use reader::{
    DecodedAnnotations, DecodedPackage, build_development_subset_files, decode_annotations_json,
    decode_companion_metadata_json, decode_content_manifest_json, decode_exchange_json,
    decode_full_package_files, decode_package_files, decode_package_manifest,
    decode_split_proof_json,
};
pub use report::{
    EvaluationReport, EvaluationReportStatus, ReportValue, validate_report_bundle_and_run,
};
pub use resolver::{
    AccessDecision, AuthorizedContentResolver, ByteRange, ContentAccessLogEntry, ContentRequest,
    InMemoryAuthorizedContentResolver, PackageAuthorizedContentResolver, ResolvedContent,
    StoredContentFile, StoredExampleContent, is_safe_package_path,
};
mod unicode_tables;
pub use run::{EvaluationRunPlan, EvaluationRunRecord, EvaluationRunStatus};
pub use splitter::{
    CalibrationPart, DeterministicGroupedSplitter, ForcedConstraints, GroupedSplitPlan,
};

pub const NEAR_DUPLICATE_VERSION: &str = "homework-datasets/near-duplicate/v1";
pub const GROUPED_SPLIT_POLICY_VERSION: &str = "grouped-split/1";

/// Package scope kind recorded in the split proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageKind {
    Full,
    DevelopmentSubset,
}

/// Explicit held-out split input: unit kind plus forced-to-test example ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldOutInput {
    pub unit_kind: HeldOutUnitKind,
    pub example_ids: BTreeSet<String>,
}

impl PackageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::DevelopmentSubset => "development_subset",
        }
    }
}

/// Assignment/cohort data scope for ingesting labeled examples (REQ-006, REQ-046).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetScope {
    pub scope_id: String,
    pub assignment_id: String,
    pub cohort_ids: Vec<String>,
    pub cross_cohort_authorized: bool,
}

/// Exact label ontology (REQ-027).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Label {
    CopyingPositive,
    SharedSourceNegative,
    PermittedCollaborationNegative,
    UnrelatedNegative,
    Uncertain,
}

impl Label {
    pub const ALL: [Self; 5] = [
        Self::CopyingPositive,
        Self::SharedSourceNegative,
        Self::PermittedCollaborationNegative,
        Self::UnrelatedNegative,
        Self::Uncertain,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CopyingPositive => "copying_positive",
            Self::SharedSourceNegative => "shared_source_negative",
            Self::PermittedCollaborationNegative => "permitted_collaboration_negative",
            Self::UnrelatedNegative => "unrelated_negative",
            Self::Uncertain => "uncertain",
        }
    }
}

/// Hard-negative classes that must be labeled separately (REQ-028).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HardNegativeClass {
    StarterFileOrTemplate,
    CommonLibraryOrBoilerplate,
    CitedOrLicensedMaterial,
    PermittedGroupWork,
    PriorYearAuthorizedReuse,
    GeneratedCode,
}

impl HardNegativeClass {
    pub const ALL: [Self; 6] = [
        Self::StarterFileOrTemplate,
        Self::CommonLibraryOrBoilerplate,
        Self::CitedOrLicensedMaterial,
        Self::PermittedGroupWork,
        Self::PriorYearAuthorizedReuse,
        Self::GeneratedCode,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StarterFileOrTemplate => "StarterFileOrTemplate",
            Self::CommonLibraryOrBoilerplate => "CommonLibraryOrBoilerplate",
            Self::CitedOrLicensedMaterial => "CitedOrLicensedMaterial",
            Self::PermittedGroupWork => "PermittedGroupWork",
            Self::PriorYearAuthorizedReuse => "PriorYearAuthorizedReuse",
            Self::GeneratedCode => "GeneratedCode",
        }
    }
}

/// Independent leakage unit that must not cross dataset splits (REQ-030).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LeakageUnitKind {
    Author,
    CopyingCluster,
    NearDuplicateCluster,
    SharedSourceTemplate,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LeakageUnit {
    pub kind: LeakageUnitKind,
    pub id: String,
}

/// Side of an unordered pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Left,
    Right,
}

/// Raw-byte span cited by a human label adjudication (REQ-027, REQ-038).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupportingSpan {
    pub side: Side,
    pub file_id: String,
    pub content_sha256: String,
    pub start_byte: u64,
    pub end_byte: u64,
}

/// Human adjudication provenance for a label (REQ-027).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adjudication {
    pub adjudication_id: String,
    pub adjudicator: String,
    pub adjudicated_on: String,
    pub definition_version: String,
    pub rationale: String,
    pub supporting_spans: Vec<SupportingSpan>,
    pub group_id: Option<String>,
}

/// Labeled pair example offered to authorized ingestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabeledExample {
    pub example_id: String,
    pub left_id: String,
    pub right_id: String,
    pub left_cohort_id: String,
    pub right_cohort_id: String,
    pub label: Label,
    pub hard_negative: Option<HardNegativeClass>,
    pub adjudication: Adjudication,
    pub source_group_id: String,
    pub leakage_units: Vec<LeakageUnit>,
    pub synthetic: bool,
}

/// Batch submitted to an authorized ingestor (REQ-006, REQ-027, REQ-029).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestionBatch {
    pub ontology_version: String,
    pub examples: Vec<LabeledExample>,
}

/// Validated dataset accepted within the declared data scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestedDataset {
    pub scope: DatasetScope,
    pub ontology_version: String,
    pub examples: Vec<LabeledExample>,
}

/// Dataset split names (REQ-030, REQ-031).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Split {
    Train,
    Calibration,
    Test,
}

impl Split {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Train => "train",
            Self::Calibration => "calibration",
            Self::Test => "test",
        }
    }
}

/// Versioned split configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitPolicy {
    pub policy_version: String,
    pub seed: String,
}

/// Six-field exchange example (`DatasetSplitExample`), no extra fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitExample {
    pub example_id: String,
    pub left_id: String,
    pub right_id: String,
    pub label: Label,
    pub split: Split,
    pub source_group_id: String,
}

/// `DatasetSplitExchange` payload: contract `examples` array only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetSplitExchange {
    pub examples: Vec<SplitExample>,
}

/// Companion per-example metadata kept outside the six-field exchange record.
/// Map values are keyed by `example_id` (REQ-027, REQ-028, REQ-031).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExampleMetadata {
    pub hard_negative_class: Option<HardNegativeClass>,
    pub synthetic: bool,
    pub adjudication_id: String,
    pub component_id: String,
}

/// Typed split result carrying the exchange, applied policy provenance, and
/// companion metadata keyed by `example_id` (REQ-030, REQ-031).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatasetSplitResult {
    pub exchange: DatasetSplitExchange,
    pub policy_version: String,
    pub seed: String,
    pub metadata: BTreeMap<String, ExampleMetadata>,
}

impl DatasetSplitResult {
    pub fn metadata_for(&self, example_id: &str) -> Option<&ExampleMetadata> {
        self.metadata.get(example_id)
    }
}

/// Typed interface error carrying reason codes only, never raw content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DatasetError {
    Unauthorized,
    InvalidInput(&'static str),
    SplitLeakage,
}

/// Dataset ingestion port.
pub trait DatasetIngestor {
    fn ingest(
        &self,
        scope: &DatasetScope,
        batch: IngestionBatch,
    ) -> Result<IngestedDataset, DatasetError>;
}

/// Leakage-safe group split port producing contract exchange records plus
/// policy provenance and companion metadata.
pub trait LeakageSafeSplitter {
    fn assign_splits(
        &self,
        dataset: &IngestedDataset,
        policy: &SplitPolicy,
    ) -> Result<DatasetSplitResult, DatasetError>;
}
