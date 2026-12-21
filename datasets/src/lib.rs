//! Homework dataset-preparation interfaces.
//!
//! Lightweight typed records, enums, and ports only: authorized ingestion,
//! label ontology, leakage-safe group splits, and the six-field split exchange.
//! Implementations and model training live outside this interface crate.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

mod bundle;
mod canonical;
mod cleanup;
mod fixture;
mod ingestor;
mod package;
mod report;
mod resolver;
mod run;
pub(crate) mod sha256;
mod splitter;
mod validation;

pub use bundle::{
    ContentManifest, ContentManifestEntry, EvaluationBundle, ExampleStratum, HeldOutUnitKind,
    LockedCustodyRecord, SplitProof,
};
pub use canonical::EvaluationArtifactDigests;
pub use cleanup::{CleanupObject, CleanupRecord};
pub use fixture::{DevelopmentFixture, GenerationProvenance};
pub use ingestor::AuthorizedDatasetIngestor;
pub use package::{
    ConflictResolutionRecord, MAX_DECODED_BYTES_PER_FILE, MAX_SUBMISSIONS, MAX_TOTAL_DECODED_BYTES,
    PACKAGE_SCHEMA_VERSION, PackageAnnotationRecord, PackageCompanionRecord, PackageDigestManifest,
    PackageFileReference, PackageManifest, PackageSubmission, PackageSummary,
    validate_annotations_and_companion, validate_conflict_resolutions,
};
pub use report::{EvaluationReport, EvaluationReportStatus, ReportValue};
pub use resolver::{
    AccessDecision, AuthorizedContentResolver, ByteRange, ContentAccessLogEntry, ContentRequest,
    InMemoryAuthorizedContentResolver, ResolvedContent, StoredContentFile, StoredExampleContent,
    is_safe_package_path,
};
pub use run::{EvaluationRunPlan, EvaluationRunRecord, EvaluationRunStatus};
pub use splitter::{
    CalibrationPart, DeterministicGroupedSplitter, ForcedConstraints, GroupedSplitPlan,
};

/// Authorization scope for ingesting labeled examples (REQ-006, REQ-046).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestionAuthorization {
    pub authorization_id: String,
    pub policy_version: String,
    pub assignment_id: String,
    pub cohort_ids: Vec<String>,
    pub cross_cohort_authorized: bool,
    pub authorized_by: String,
    pub authorized_on: String,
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

/// Validated dataset accepted within the authorization scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestedDataset {
    pub authorization: IngestionAuthorization,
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

/// Authorized ingestion port.
pub trait AuthorizedIngestor {
    fn ingest(
        &self,
        authorization: &IngestionAuthorization,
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
