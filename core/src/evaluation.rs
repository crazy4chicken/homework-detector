//! Validated projection of a real evaluation bundle onto a frozen pipeline run.
//!
//! This module is part of the optional `evaluation` feature (which also enables
//! the embedded CPython adapter). It validates the caller-owned evaluation
//! bundle, authorized content resolver, prepared run, pipeline output, scoped
//! dataset join, split proof, companion metadata, and exchange-oriented
//! gold/predicted evidence before exposing a typed borrowed projection for the
//! in-process evaluator bridge. It never retains or prints raw content.

use std::collections::{BTreeMap, BTreeSet};

use homework_datasets::{
    AuthorizedContentResolver, CalibrationPart, ContentManifestEntry, ContentRequest, DatasetError,
    DatasetScope, EvaluationBundle, ExampleMetadata, ExampleStratum, Label as DatasetLabel,
    PackageKind, Side as ExchangeSide, Split, SplitExample, SplitProof,
};
pub use homework_datasets::{PACKAGE_PROJECTION_VERSION, PackageProjection, PackageProofBinding};
use sha2::{Digest, Sha256 as Hasher};

use crate::ComparisonMode;
use crate::ExhaustiveRecallReference;
use crate::coverage::{Approximation, CandidateRecall, CoverageReason, PairStatus, ReasonCount};
use crate::detection::{DetectionError, PairRecord};
use crate::evidence::Side as CanonicalSide;
use crate::input::{DetectionScope, Exclusion, RunManifest};
use crate::pipeline::{PairHandoff, PipelineOutput, RecallReferenceBinding, bind_recall_reference};
use crate::prepare::{PreparedRun, SnapshotSubmission};
use crate::replay::{
    AnalysisContextProvenance, DatasetExchangeRow, DatasetPairJoin, DatasetSplit,
    EffectiveAnalysisContext, LoadedArtifact, ReplayProvenance,
};
use crate::review::Label as CoreLabel;
use crate::risk::ExplanationStatus;

pub mod bridge;

pub use bridge::{
    EvaluationComputeCost, EvaluationCopyingPositiveRecall, EvaluationCoverageReport,
    EvaluationDatasetSummary, EvaluationEvidence, EvaluationGroups, EvaluationPrecisionTarget,
    EvaluationRecall, EvaluationReport, EvaluationSplitProvenance, EvaluationSyntheticAccounting,
    EvaluationValue, MetricEstimate, run_evaluation,
};

/// Exchange-labeled side used by the six-field dataset exchange and bundle gold
/// spans.
pub type EvaluationExchangeSide = ExchangeSide;
/// Canonical side used by core pair records and evidence.
pub type EvaluationCanonicalSide = CanonicalSide;

/// One selected six-field exchange row, projected without adding fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationExample<'a> {
    pub example_id: &'a str,
    pub left_id: &'a str,
    pub right_id: &'a str,
    pub label: DatasetLabel,
    pub split: Split,
    pub source_group_id: &'a str,
}

/// Orientation of a bundle exchange row relative to canonical pair sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvaluationOrientation {
    Forward,
    Swapped,
}

impl EvaluationOrientation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Swapped => "swapped",
        }
    }

    pub fn reversed(self) -> bool {
        self == Self::Swapped
    }
}

/// Scoped pair join for one exchange example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationPairJoin<'a> {
    pub example_id: &'a str,
    pub canonical_pair_id: &'a str,
    pub assignment_id: &'a str,
    pub exchange_left_id: &'a str,
    pub exchange_right_id: &'a str,
    pub canonical_left_submission_id: &'a str,
    pub canonical_right_submission_id: &'a str,
    pub orientation: EvaluationOrientation,
}

impl EvaluationPairJoin<'_> {
    pub fn reversed(&self) -> bool {
        self.orientation.reversed()
    }

    pub fn as_str(&self) -> &'static str {
        self.orientation.as_str()
    }

    pub fn canonical_side_for_exchange_side(&self, exchange_side: ExchangeSide) -> CanonicalSide {
        match (self.orientation, exchange_side) {
            (EvaluationOrientation::Forward, ExchangeSide::Left) => CanonicalSide::Left,
            (EvaluationOrientation::Forward, ExchangeSide::Right) => CanonicalSide::Right,
            (EvaluationOrientation::Swapped, ExchangeSide::Left) => CanonicalSide::Right,
            (EvaluationOrientation::Swapped, ExchangeSide::Right) => CanonicalSide::Left,
        }
    }

    pub fn exchange_side_for_canonical_side(&self, canonical_side: CanonicalSide) -> ExchangeSide {
        match (self.orientation, canonical_side) {
            (EvaluationOrientation::Forward, CanonicalSide::Left) => ExchangeSide::Left,
            (EvaluationOrientation::Forward, CanonicalSide::Right) => ExchangeSide::Right,
            (EvaluationOrientation::Swapped, CanonicalSide::Left) => ExchangeSide::Right,
            (EvaluationOrientation::Swapped, CanonicalSide::Right) => ExchangeSide::Left,
        }
    }
}

/// Validated, exchange-oriented evidence span projected for evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationSpan<'a> {
    pub example_id: &'a str,
    /// Side label in the bundle exchange orientation.
    pub side: ExchangeSide,
    /// Corresponding canonical core pair side.
    pub canonical_side: CanonicalSide,
    /// Owning submission of the exchange side.
    pub submission_id: &'a str,
    pub file_id: &'a str,
    pub content_sha256: &'a str,
    pub start_byte: u64,
    pub end_byte: u64,
    /// Verified full raw byte length of the immutable file.
    pub file_byte_length: u64,
}

/// Verified content file identity for one selected example side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationFileIdentity<'a> {
    pub example_id: &'a str,
    pub exchange_side: ExchangeSide,
    pub canonical_side: CanonicalSide,
    pub submission_id: &'a str,
    pub file_id: &'a str,
    pub content_sha256: &'a str,
    pub byte_length: u64,
}

/// Per-example outcome derived from the scoped canonical pair and handoff.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationExampleOutcome<'a> {
    pub example_id: &'a str,
    pub pair_id: &'a str,
    pub status: PairStatus,
    pub reason_codes: &'a [CoverageReason],
    pub rank: Option<u64>,
    /// Real raw score from `PairHandoff::raw_score`; never a fill value.
    pub raw_score: Option<f64>,
    pub fully_explained: bool,
    pub evidence_count: usize,
}

/// Coverage projection retaining core counts, recall, and approximation
/// provenance without lossy string remapping.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationCoverage<'a> {
    pub scope: &'a DetectionScope,
    pub mode: ComparisonMode,
    pub eligible_pairs: u64,
    pub candidate_pairs: u64,
    pub evaluated_pairs: u64,
    pub partial_pairs: u64,
    pub not_evaluated_pairs: u64,
    pub not_evaluated_by_reason: &'a [ReasonCount],
    pub complete: bool,
    pub inclusion_rules: &'a str,
    pub enumeration_rule: Option<&'a str>,
    pub recall: &'a CandidateRecall,
    pub approximation: Option<&'a Approximation>,
}

/// Borrowed validated projection of one evaluation bundle split against a
/// verified prepared run and pipeline output.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationInput<'a> {
    pub bundle_id: &'a str,
    pub bundle_version: &'a str,
    pub bundle_sha256: String,
    pub split: Split,
    pub dataset_scope: &'a DatasetScope,
    pub run_scope: &'a DetectionScope,
    pub input_snapshot_sha256: &'a str,
    pub manifest: &'a RunManifest,
    pub analysis_context: &'a AnalysisContextProvenance,
    pub replay_provenance: &'a ReplayProvenance,
    pub loaded_artifacts: &'a [LoadedArtifact],
    pub pipeline_version: &'a str,
    pub handoff_version: &'a str,
    pub split_proof: &'a SplitProof,
    /// Verified linked projection provenance from a package adapter; `None` for
    /// legacy natively sealed bundles.
    pub package_projection: Option<&'a PackageProjection>,
    pub examples: Vec<EvaluationExample<'a>>,
    pub metadata: BTreeMap<&'a str, &'a ExampleMetadata>,
    pub strata: BTreeMap<&'a str, &'a ExampleStratum>,
    pub calibration_partition: BTreeMap<&'a str, CalibrationPart>,
    pub joins: BTreeMap<&'a str, EvaluationPairJoin<'a>>,
    pub gold_spans: BTreeMap<&'a str, Vec<EvaluationSpan<'a>>>,
    pub predicted_spans: BTreeMap<&'a str, Vec<EvaluationSpan<'a>>>,
    pub resolved_files: BTreeMap<&'a str, Vec<EvaluationFileIdentity<'a>>>,
    pub outcomes: BTreeMap<&'a str, EvaluationExampleOutcome<'a>>,
    pub raw_scores: BTreeMap<&'a str, f64>,
    pub not_evaluated_ids: BTreeSet<&'a str>,
    pub candidate_evaluated_ids: BTreeSet<&'a str>,
    pub exhaustive_reference_ids: Option<BTreeSet<&'a str>>,
    /// Full count of reference pair identifiers in the prepared population.
    pub exhaustive_reference_pair_count: Option<usize>,
    /// Count of full reference pair identifiers represented by a canonical pair
    /// in the selected split's exchange projection.
    pub exhaustive_reference_mapped_pair_count: Option<usize>,
    /// Count of full reference pair identifiers not represented by the selected
    /// split exchange projection; `mapped + unmapped == pair_count`.
    pub exhaustive_reference_unmapped_pair_count: Option<usize>,
    /// Full reference pair count whose canonical pair status is post-budget
    /// `evaluated` or `partial`.
    pub candidate_evaluated_reference_pair_count: Option<usize>,
    /// Count of reference pairs with a determinate copying-positive exchange
    /// label. This is a complete positive denominator only when
    /// `exhaustive_reference_labels_determinate` is `Some(true)`.
    pub exhaustive_reference_positive_count: Option<usize>,
    /// Determinate copying-positive reference pair count whose canonical pair
    /// status is post-budget `evaluated` or `partial`. A complete numerator
    /// only when `exhaustive_reference_labels_determinate` is `Some(true)`.
    pub candidate_evaluated_reference_positive_count: Option<usize>,
    /// Whether the reference pair set equals every eligible pair of the
    /// prepared run. `None` when no reference is present; `Some(false)` for an
    /// eligible subset; `Some(true)` only for complete eligible membership.
    pub exhaustive_reference_complete: Option<bool>,
    /// Whether every reference pair identifier maps to at least one exchange
    /// example in the selected split. `None` when no reference is present.
    pub exhaustive_reference_mapped_complete: Option<bool>,
    /// Whether every reference pair has a single determinate (non-`uncertain`)
    /// exchange label with no label conflict. `Some(false)` when any reference
    /// pair is unmapped, `uncertain`, or maps to conflicting labels; `None`
    /// when no reference is present.
    pub exhaustive_reference_labels_determinate: Option<bool>,
    /// Count of mapped reference pairs whose exchange labels are `uncertain`
    /// or conflicting. `None` when no reference is present.
    pub exhaustive_reference_indeterminate_label_pair_count: Option<usize>,
    /// Exact caller-supplied reference membership bound by the pipeline;
    /// `None` means no explicit reference was supplied (candidate unknown or
    /// exhaustive implicit complete enumeration).
    pub recall_reference_binding: Option<&'a RecallReferenceBinding>,
    pub fully_explained_ids: BTreeSet<&'a str>,
    pub coverage: EvaluationCoverage<'a>,
    pub exclusions: &'a [Exclusion],
}

type FileCheckKey<'a> = (&'a str, ExchangeSide, &'a str, &'a str);

/// Key for one resolved, manifest-verified span file reference.
pub(crate) type VerifiedContentKey = (String, ExchangeSide, String, String);

/// Preflight for the development evaluation adapter. Call this before
/// `run_pipeline` and before any content resolution; the projection also calls
/// it before reading evidence or outcomes. It never resolves content.
///
/// This adapter is limited to verified `development_subset` packages with
/// `train` and `calibration` split inputs. It rejects a `full` package
/// (`evaluation_full_package_rejected`), a `test` split and any `test` exchange
/// row (`evaluation_test_split_rejected`), invalid bundle sealing, proof, or linked
/// projection provenance (`evaluation_bundle_invalid`), scope mismatches
/// (`evaluation_scope_mismatch`), an empty selected split
/// (`evaluation_split_empty`), prepared population submissions that are
/// unassigned in the bundle (`evaluation_unassigned_submission`) or assigned to
/// another split (`evaluation_off_split_submission`), invalid scoped joins
/// (`evaluation_join_invalid`), missing example metadata
/// (`evaluation_metadata_invalid`), content manifest or gold span file
/// bindings (`evaluation_content_manifest_mismatch`,
/// `evaluation_span_file_mismatch`), snapshot digest drift
/// (`evaluation_snapshot_mismatch`), and invalid supplied recall references
/// (`evaluation_reference_mismatch`).
pub fn verify_evaluation_preflight(
    prepared: &PreparedRun,
    bundle: &EvaluationBundle,
    split: Split,
    recall_reference: Option<&ExhaustiveRecallReference>,
) -> Result<(), DetectionError> {
    let input_snapshot_sha256 = verify_prepared_snapshot(prepared)?;
    preflight_evaluation(
        prepared,
        bundle,
        split,
        recall_reference,
        input_snapshot_sha256,
    )
}

fn preflight_evaluation(
    prepared: &PreparedRun,
    bundle: &EvaluationBundle,
    split: Split,
    recall_reference: Option<&ExhaustiveRecallReference>,
    input_snapshot_sha256: &str,
) -> Result<(), DetectionError> {
    verify_bundle_provenance(bundle)?;
    if bundle.split_proof.package_kind != PackageKind::DevelopmentSubset {
        return Err(evaluation_error(
            "evaluation_full_package_rejected",
            "development evaluation adapter accepts only development_subset packages and rejects full packages",
        ));
    }
    if bundle.split_proof.held_out_example_ids.is_some() {
        return Err(evaluation_error(
            "evaluation_bundle_invalid",
            "development_subset evaluation bundle must not carry held-out trigger example identifiers",
        ));
    }
    if split == Split::Test
        || bundle
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
    {
        return Err(evaluation_error(
            "evaluation_test_split_rejected",
            "development evaluation adapter accepts only train and calibration splits and rejects test data",
        ));
    }
    verify_bundle_run_scope(prepared, bundle)?;

    let selected_rows: Vec<&SplitExample> = bundle
        .exchange
        .examples
        .iter()
        .filter(|row| row.split == split)
        .collect();
    if selected_rows.is_empty() {
        return Err(evaluation_error(
            "evaluation_split_empty",
            "evaluation split has no exchange examples in the bundle",
        ));
    }

    verify_submission_assignment(prepared, bundle, split)?;
    let join = build_selected_join(prepared, bundle, &selected_rows, input_snapshot_sha256)?;
    verify_selected_bindings(prepared, bundle, &selected_rows, &join)?;
    validate_caller_reference(prepared, recall_reference, input_snapshot_sha256)?;
    Ok(())
}

fn verify_prepared_snapshot(run: &PreparedRun) -> Result<&str, DetectionError> {
    let verified_snapshot = run.verify_input_snapshot_sha256().map_err(|_| {
        evaluation_error(
            "evaluation_snapshot_mismatch",
            "prepared run snapshot digest does not verify",
        )
    })?;
    let input_snapshot_sha256 = run.versions().input_snapshot_sha256.as_str();
    if verified_snapshot.as_str() != input_snapshot_sha256 {
        return Err(evaluation_error(
            "evaluation_snapshot_mismatch",
            "verified snapshot digest does not match the prepared run version manifest",
        ));
    }
    Ok(input_snapshot_sha256)
}

fn verify_bundle_provenance(bundle: &EvaluationBundle) -> Result<(), DetectionError> {
    bundle
        .verify_linked_projection()
        .map_err(evaluation_bundle_error)?;
    Ok(())
}

fn verify_bundle_run_scope(
    run: &PreparedRun,
    bundle: &EvaluationBundle,
) -> Result<(), DetectionError> {
    if bundle.scope.assignment_id.as_str() != run.scope().assignment_id.as_str() {
        return Err(evaluation_error(
            "evaluation_scope_mismatch",
            "bundle assignment does not match the prepared run scope",
        ));
    }
    let mut bundle_cohorts: Vec<&str> =
        bundle.scope.cohort_ids.iter().map(String::as_str).collect();
    bundle_cohorts.sort_unstable();
    bundle_cohorts.dedup();
    let mut run_cohorts: Vec<&str> = run
        .scope()
        .included_cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    run_cohorts.sort_unstable();
    run_cohorts.dedup();
    if bundle_cohorts != run_cohorts {
        return Err(evaluation_error(
            "evaluation_scope_mismatch",
            "bundle cohort set does not match the prepared run scope",
        ));
    }
    Ok(())
}

fn verify_submission_assignment(
    prepared: &PreparedRun,
    bundle: &EvaluationBundle,
    split: Split,
) -> Result<(), DetectionError> {
    let mut submission_split: BTreeMap<&str, Split> = BTreeMap::new();
    for row in &bundle.exchange.examples {
        for submission_id in [row.left_id.as_str(), row.right_id.as_str()] {
            match submission_split.get(submission_id) {
                Some(existing) if *existing != row.split => {
                    return Err(evaluation_error(
                        "evaluation_bundle_invalid",
                        "evaluation bundle exchange assigns a submission to multiple splits",
                    ));
                }
                _ => {
                    submission_split.insert(submission_id, row.split);
                }
            }
        }
    }
    let bundle_cohorts: BTreeSet<&str> =
        bundle.scope.cohort_ids.iter().map(String::as_str).collect();
    for submission in prepared.submissions() {
        let Some(assigned) = submission_split.get(submission.submission_id()) else {
            return Err(evaluation_error(
                "evaluation_unassigned_submission",
                "prepared run contains a submission unassigned in the evaluation bundle exchange",
            ));
        };
        if *assigned != split {
            return Err(evaluation_error(
                "evaluation_off_split_submission",
                "prepared run population contains a submission assigned to a different evaluation split",
            ));
        }
        if !bundle_cohorts.contains(submission.cohort_id()) {
            return Err(evaluation_error(
                "evaluation_scope_mismatch",
                "prepared run contains a submission whose cohort is outside the evaluation bundle scope",
            ));
        }
    }
    Ok(())
}

fn build_selected_join<'a>(
    prepared: &PreparedRun,
    bundle: &EvaluationBundle,
    selected_rows: &[&'a SplitExample],
    input_snapshot_sha256: &str,
) -> Result<DatasetPairJoin, DetectionError> {
    let exchange_rows: Vec<DatasetExchangeRow> = selected_rows
        .iter()
        .map(|row| DatasetExchangeRow {
            example_id: row.example_id.clone(),
            left_id: row.left_id.clone(),
            right_id: row.right_id.clone(),
            label: core_label(row.label),
            split: core_split(row.split),
            source_group_id: row.source_group_id.clone(),
        })
        .collect();
    let join = DatasetPairJoin::from_prepared(prepared, &exchange_rows).map_err(|_| {
        evaluation_error(
            "evaluation_join_invalid",
            "dataset exchange rows do not form a valid scoped join to the prepared run",
        )
    })?;
    join.verify_prepared_scope(prepared).map_err(|_| {
        evaluation_error(
            "evaluation_join_invalid",
            "dataset join scope does not verify against the prepared run",
        )
    })?;
    join.verify_scope(
        input_snapshot_sha256,
        bundle.scope.assignment_id.as_str(),
        &bundle.scope.cohort_ids,
    )
    .map_err(|_| {
        evaluation_error(
            "evaluation_scope_mismatch",
            "dataset join scope does not match the bundle scope",
        )
    })?;
    Ok(join)
}

fn selected_manifest_by_example_side<'a>(
    bundle: &'a EvaluationBundle,
    selected_rows: &[&'a SplitExample],
) -> Result<
    BTreeMap<(&'a str, ExchangeSide), BTreeMap<&'a str, &'a ContentManifestEntry>>,
    DetectionError,
> {
    let selected_ids: BTreeSet<&str> = selected_rows
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    let mut manifest_by_example_side = BTreeMap::new();
    for entry in &bundle.content_manifest.entries {
        let example_id = entry.example_id.as_str();
        if !selected_ids.contains(example_id) {
            continue;
        }
        let side_entries = manifest_by_example_side
            .entry((example_id, entry.side))
            .or_insert_with(BTreeMap::new);
        if side_entries.insert(entry.file_id.as_str(), entry).is_some() {
            return Err(evaluation_error(
                "evaluation_content_manifest_mismatch",
                "duplicate bundle content manifest reference",
            ));
        }
    }
    Ok(manifest_by_example_side)
}

fn verify_selected_bindings<'a>(
    prepared: &PreparedRun,
    bundle: &'a EvaluationBundle,
    selected_rows: &[&'a SplitExample],
    join: &DatasetPairJoin,
) -> Result<(), DetectionError> {
    let manifest_by_example_side = selected_manifest_by_example_side(bundle, selected_rows)?;
    let submission_by_id: BTreeMap<&str, &SnapshotSubmission> = prepared
        .submissions()
        .iter()
        .map(|submission| (submission.submission_id(), submission))
        .collect();
    for row in selected_rows {
        let example_id = row.example_id.as_str();
        let metadata = bundle.metadata.get(example_id).ok_or_else(|| {
            evaluation_error(
                "evaluation_metadata_invalid",
                "selected exchange example is missing companion metadata",
            )
        })?;
        bundle.strata.get(example_id).ok_or_else(|| {
            evaluation_error(
                "evaluation_metadata_invalid",
                "selected exchange example is missing strata tags",
            )
        })?;
        let adjudication = bundle
            .adjudications
            .get(metadata.adjudication_id.as_str())
            .ok_or_else(|| {
                evaluation_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing its adjudication",
                )
            })?;
        join.entry(example_id).map_err(|_| {
            evaluation_error(
                "evaluation_join_invalid",
                "selected exchange example is missing from the scoped join",
            )
        })?;
        for side in [ExchangeSide::Left, ExchangeSide::Right] {
            let submission_id = match side {
                ExchangeSide::Left => row.left_id.as_str(),
                ExchangeSide::Right => row.right_id.as_str(),
            };
            let entries = manifest_by_example_side
                .get(&(example_id, side))
                .ok_or_else(|| {
                    evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "bundle content manifest is missing an exchange example side",
                    )
                })?;
            let submission = submission_by_id
                .get(submission_id)
                .copied()
                .ok_or_else(|| {
                    evaluation_error(
                        "evaluation_scope_mismatch",
                        "exchange submission is outside the prepared run scope",
                    )
                })?;
            let mut snapshot_file_ids: BTreeSet<&str> = BTreeSet::new();
            for file in submission.files() {
                snapshot_file_ids.insert(file.file_id());
                let entry = entries.get(file.file_id()).copied().ok_or_else(|| {
                    evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "bundle content manifest is missing a prepared snapshot file",
                    )
                })?;
                if entry.content_sha256.as_str() != file.content_sha256()
                    || entry.byte_length != file.decoded_byte_length() as u64
                {
                    return Err(evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "bundle content manifest file identity does not match the prepared snapshot",
                    ));
                }
                if entry.cohort_id.as_str() != submission.cohort_id() {
                    return Err(evaluation_error(
                        "evaluation_scope_mismatch",
                        "bundle content manifest cohort does not match trusted submission membership",
                    ));
                }
            }
            for (file_id, _) in entries {
                if !snapshot_file_ids.contains(*file_id) {
                    return Err(evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "bundle content manifest references a file absent from the prepared snapshot",
                    ));
                }
            }
        }
        for span in &adjudication.supporting_spans {
            let exchange_submission_id = match span.side {
                ExchangeSide::Left => row.left_id.as_str(),
                ExchangeSide::Right => row.right_id.as_str(),
            };
            let resolved = join
                .resolve_exchange_span(
                    example_id,
                    core_side_label(span.side),
                    span.file_id.as_str(),
                    span.content_sha256.as_str(),
                )
                .map_err(|_| {
                    evaluation_error(
                        "evaluation_span_file_mismatch",
                        "gold evidence span does not resolve to the joined snapshot file and hash",
                    )
                })?;
            if resolved.submission_id.as_str() != exchange_submission_id {
                return Err(evaluation_error(
                    "evaluation_span_file_mismatch",
                    "gold evidence span submission does not match its exchange side",
                ));
            }
            let manifest_entry = manifest_by_example_side
                .get(&(example_id, span.side))
                .and_then(|entries| entries.get(span.file_id.as_str()))
                .copied()
                .ok_or_else(|| {
                    evaluation_error(
                        "evaluation_span_file_mismatch",
                        "gold evidence span file is not part of the example side content manifest",
                    )
                })?;
            if manifest_entry.content_sha256.as_str() != span.content_sha256.as_str() {
                return Err(evaluation_error(
                    "evaluation_span_file_mismatch",
                    "gold evidence span content hash does not match the content manifest",
                ));
            }
            if manifest_entry.byte_length != resolved.file_byte_length {
                return Err(evaluation_error(
                    "evaluation_content_manifest_mismatch",
                    "gold evidence span file length does not match the content manifest",
                ));
            }
        }
    }
    Ok(())
}

fn validate_caller_reference(
    prepared: &PreparedRun,
    recall_reference: Option<&ExhaustiveRecallReference>,
    input_snapshot_sha256: &str,
) -> Result<Option<RecallReferenceBinding>, DetectionError> {
    let Some(reference) = recall_reference else {
        return Ok(None);
    };
    if reference.reference.trim().is_empty()
        || reference.input_snapshot_sha256.as_str() != input_snapshot_sha256
        || &reference.scope != prepared.scope()
    {
        return Err(evaluation_error(
            "evaluation_reference_mismatch",
            "recall reference does not match the verified snapshot, run scope, or non-empty label",
        ));
    }
    bind_recall_reference(prepared, Some(reference)).map_err(|_| {
        evaluation_error(
            "evaluation_reference_mismatch",
            "recall reference pair identifiers must be unique eligible pairs",
        )
    })
}

impl<'a> EvaluationInput<'a> {
    /// Validate and project one declared split of `bundle` against the verified
    /// prepared run and pipeline output.
    ///
    /// `resolver` is caller-owned authorized content source; this constructor
    /// resolves each referenced immutable file once to verify raw hashes, byte
    /// lengths, and original UTF-8 scalar boundaries without retaining content.
    /// `recall_reference` is the optional reference supplied to the pipeline;
    /// pass the same reference to expose its mapped exchange example IDs.
    pub fn new(
        run: &'a PreparedRun,
        output: &'a PipelineOutput,
        bundle: &'a EvaluationBundle,
        split: Split,
        resolver: &mut dyn AuthorizedContentResolver,
        recall_reference: Option<&ExhaustiveRecallReference>,
    ) -> Result<Self, DetectionError> {
        Self::project(run, output, bundle, split, resolver, recall_reference, None)
    }

    /// Project one split while retaining the verified resolved bytes of each
    /// validated evidence file for the in-process evaluator runner. The runner
    /// drops the captured bytes after the direct Python call; they never enter
    /// the projection or report.
    pub(crate) fn new_capturing(
        run: &'a PreparedRun,
        output: &'a PipelineOutput,
        bundle: &'a EvaluationBundle,
        split: Split,
        resolver: &mut dyn AuthorizedContentResolver,
        recall_reference: Option<&ExhaustiveRecallReference>,
        capture: &mut BTreeMap<VerifiedContentKey, Vec<u8>>,
    ) -> Result<Self, DetectionError> {
        Self::project(
            run,
            output,
            bundle,
            split,
            resolver,
            recall_reference,
            Some(capture),
        )
    }

    fn project(
        run: &'a PreparedRun,
        output: &'a PipelineOutput,
        bundle: &'a EvaluationBundle,
        split: Split,
        resolver: &mut dyn AuthorizedContentResolver,
        recall_reference: Option<&ExhaustiveRecallReference>,
        mut capture: Option<&mut BTreeMap<VerifiedContentKey, Vec<u8>>>,
    ) -> Result<Self, DetectionError> {
        let input_snapshot_sha256 = verify_prepared_snapshot(run)?;
        preflight_evaluation(run, bundle, split, recall_reference, input_snapshot_sha256)?;

        let manifest: &'a RunManifest = &output.handoff.manifest;
        if &manifest.versions != run.versions() {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "pipeline manifest versions do not match the prepared run",
            ));
        }
        if &output.artifact.manifest != &output.handoff.manifest
            || &output.artifact.coverage != &output.handoff.coverage
            || &output.artifact.pairs != &output.handoff.pairs
            || &output.artifact.groups != &output.handoff.groups
            || &output.artifact.exclusions != &output.handoff.exclusions
            || &output.artifact.audit_log != &output.handoff.audit_log
            || &output.handoff.loaded_artifacts != &output.loaded_artifacts
            || output.handoff.pipeline_version.as_str()
                != manifest.versions.pipeline_version.as_str()
            || output.handoff.handoff_version.as_str() != manifest.versions.handoff_version.as_str()
            || &output.handoff.scope != run.scope()
            || output.handoff.mode != *run.mode()
            || manifest.mode != *run.mode()
            || manifest.assignment_id.as_str() != run.scope().assignment_id.as_str()
            || manifest.cohort_id.as_str() != run.scope().cohort_id.as_str()
            || output.handoff.input_snapshot_sha256.as_str() != input_snapshot_sha256
            || output.provenance.input_snapshot_sha256.as_str() != input_snapshot_sha256
            || manifest.versions.input_snapshot_sha256.as_str() != input_snapshot_sha256
        {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "pipeline output artifact, handoff, or provenance fields are inconsistent",
            ));
        }

        let effective_context =
            EffectiveAnalysisContext::from_prepared(run, manifest).map_err(|_| {
                evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pipeline manifest does not match the prepared run analysis context",
                )
            })?;
        output
            .provenance
            .analysis_context
            .verify(&effective_context)
            .map_err(|_| {
                evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pipeline analysis context provenance does not verify",
                )
            })?;
        if output.handoff.analysis_context != output.provenance.analysis_context {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "handoff analysis context differs from pipeline provenance",
            ));
        }

        let replay_provenance: &'a ReplayProvenance = output
            .provenance
            .replay_provenance
            .as_ref()
            .ok_or_else(|| {
                evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pipeline output does not carry verified replay provenance",
                )
            })?;
        if output.handoff.replay_provenance.as_ref() != Some(replay_provenance)
            || replay_provenance.context != output.provenance.analysis_context
        {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "handoff replay provenance differs from pipeline provenance",
            ));
        }
        replay_provenance
            .verify_for_prepared(run, manifest, &output.loaded_artifacts)
            .map_err(|_| {
                evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "replay provenance does not verify against the prepared run and load artifacts",
                )
            })?;

        if &output.handoff.coverage.scope != run.scope() {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "coverage ledger scope differs from the prepared run scope",
            ));
        }
        if output.handoff.coverage.mode != *run.mode() {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "coverage ledger mode differs from the prepared run mode",
            ));
        }

        let mut pairs_by_id: BTreeMap<&'a str, &'a PairRecord> = BTreeMap::new();
        for pair in &output.handoff.pairs {
            if &pair.scope != run.scope() || pair.mode != *run.mode() {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pair record scope or mode differs from the prepared run",
                ));
            }
            if pair.pair_id.is_empty() || pairs_by_id.insert(pair.pair_id.as_str(), pair).is_some()
            {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pair record identifiers must be non-empty and unique",
                ));
            }
        }
        let mut handoffs_by_id: BTreeMap<&'a str, &'a PairHandoff> = BTreeMap::new();
        if output.handoff.pair_handoffs.len() != output.handoff.pairs.len() {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "pair handoff count does not match pair record count",
            ));
        }
        for handoff in &output.handoff.pair_handoffs {
            if handoff.pair_id.is_empty()
                || handoffs_by_id
                    .insert(handoff.pair_id.as_str(), handoff)
                    .is_some()
            {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pair handoff identifiers must be non-empty and unique",
                ));
            }
        }
        if pairs_by_id.len() != handoffs_by_id.len()
            || !pairs_by_id.keys().eq(handoffs_by_id.keys())
        {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "pair handoff identifiers do not match pair records",
            ));
        }

        let mut evaluated_pairs = 0u64;
        let mut partial_pairs = 0u64;
        let mut not_evaluated_pairs = 0u64;
        let mut reason_counts = [0u64; 6];
        for pair in &output.handoff.pairs {
            match pair.status {
                PairStatus::Evaluated => {
                    evaluated_pairs += 1;
                }
                PairStatus::Partial => {
                    evaluated_pairs += 1;
                    partial_pairs += 1;
                }
                PairStatus::NotEvaluated => {
                    if pair.reason_codes.len() != 1 {
                        return Err(evaluation_error(
                            "evaluation_handoff_inconsistent",
                            "not_evaluated pair must carry one governing coverage reason",
                        ));
                    }
                    if !pair.evidence.is_empty() {
                        return Err(evaluation_error(
                            "evaluation_handoff_inconsistent",
                            "not_evaluated pair must not carry evidence",
                        ));
                    }
                    not_evaluated_pairs += 1;
                    reason_counts[pair.reason_codes[0].rank()] += 1;
                }
            }
        }
        if output.handoff.pairs.len() as u64 != output.handoff.coverage.eligible_pairs
            || evaluated_pairs != output.handoff.coverage.evaluated_pairs
            || partial_pairs != output.handoff.coverage.partial_pairs
            || not_evaluated_pairs != output.handoff.coverage.not_evaluated_pairs
        {
            return Err(evaluation_error(
                "evaluation_handoff_inconsistent",
                "pair statuses do not reconcile with coverage ledger counts",
            ));
        }
        for reason in CoverageReason::ALL {
            if output.handoff.coverage.reason_count(reason) != reason_counts[reason.rank()] {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pair not-evaluated reasons do not reconcile with coverage ledger counts",
                ));
            }
        }
        for handoff in &output.handoff.pair_handoffs {
            if let Some(score) = handoff.raw_score {
                if !score.is_finite() {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "pair handoff raw score must be finite when present",
                    ));
                }
                let pair = pairs_by_id
                    .get(handoff.pair_id.as_str())
                    .copied()
                    .ok_or_else(|| {
                        evaluation_error(
                            "evaluation_handoff_inconsistent",
                            "pair handoff references a missing pair record",
                        )
                    })?;
                if pair.status == PairStatus::NotEvaluated {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "not_evaluated pair must not carry a raw score",
                    ));
                }
            }
        }
        match *run.mode() {
            ComparisonMode::Exhaustive => {
                let Some(reference_ids) = output.handoff.exhaustive_reference_pair_ids.as_ref()
                else {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "exhaustive output is missing its exhaustive reference pair identifiers",
                    ));
                };
                let mut unique = BTreeSet::new();
                for pair_id in reference_ids {
                    if !unique.insert(pair_id.as_str())
                        || !pairs_by_id.contains_key(pair_id.as_str())
                    {
                        return Err(evaluation_error(
                            "evaluation_handoff_inconsistent",
                            "exhaustive reference pair identifiers must be unique eligible pairs",
                        ));
                    }
                }
                if unique.len() != pairs_by_id.len() {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "exhaustive reference pair identifiers must cover all eligible pairs",
                    ));
                }
            }
            ComparisonMode::Candidate => {
                if output.handoff.exhaustive_reference_pair_ids.is_some() {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "candidate output must not carry an exhaustive reference pair list",
                    ));
                }
            }
        }

        let selected_rows: Vec<&'a SplitExample> = bundle
            .exchange
            .examples
            .iter()
            .filter(|row| row.split == split)
            .collect();
        if selected_rows.is_empty() {
            return Err(evaluation_error(
                "evaluation_split_empty",
                "evaluation split has no exchange examples in the bundle",
            ));
        }

        let join = build_selected_join(run, bundle, &selected_rows, input_snapshot_sha256)?;

        let mut submission_by_id: BTreeMap<&'a str, &'a SnapshotSubmission> = BTreeMap::new();
        for submission in run.submissions() {
            submission_by_id.insert(submission.submission_id(), submission);
        }

        let manifest_by_example_side = selected_manifest_by_example_side(bundle, &selected_rows)?;

        let mut examples = Vec::with_capacity(selected_rows.len());
        let mut metadata_map = BTreeMap::new();
        let mut strata_map = BTreeMap::new();
        let mut calibration_partition = BTreeMap::new();
        let mut joins = BTreeMap::new();
        let mut gold_spans = BTreeMap::new();
        let mut predicted_spans = BTreeMap::new();
        let mut resolved_files = BTreeMap::new();
        let mut outcomes = BTreeMap::new();
        let mut raw_scores = BTreeMap::new();
        let mut not_evaluated_ids = BTreeSet::new();
        let mut candidate_evaluated_ids = BTreeSet::new();
        let mut fully_explained_ids = BTreeSet::new();
        let mut pair_id_to_examples: BTreeMap<&'a str, Vec<&'a str>> = BTreeMap::new();
        let mut pair_labels: BTreeMap<&'a str, BTreeSet<DatasetLabel>> = BTreeMap::new();

        for row in selected_rows.iter().copied() {
            let example_id = row.example_id.as_str();
            let metadata = bundle.metadata.get(example_id).ok_or_else(|| {
                evaluation_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing companion metadata",
                )
            })?;
            let stratum = bundle.strata.get(example_id).ok_or_else(|| {
                evaluation_error(
                    "evaluation_metadata_invalid",
                    "selected exchange example is missing strata tags",
                )
            })?;
            let adjudication = bundle
                .adjudications
                .get(metadata.adjudication_id.as_str())
                .ok_or_else(|| {
                    evaluation_error(
                        "evaluation_metadata_invalid",
                        "selected exchange example is missing its adjudication",
                    )
                })?;

            let join_entry = join.entry(example_id).map_err(|_| {
                evaluation_error(
                    "evaluation_join_invalid",
                    "selected exchange example is missing from the scoped join",
                )
            })?;
            let pair_id = join_entry.pair_id.as_str();
            let pair = pairs_by_id.get(pair_id).copied().ok_or_else(|| {
                evaluation_error(
                    "evaluation_pair_missing",
                    "joined dataset pair is missing from the pipeline output",
                )
            })?;
            if pair.left_submission_id.as_str() != join_entry.canonical_left_submission_id.as_str()
                || pair.right_submission_id.as_str()
                    != join_entry.canonical_right_submission_id.as_str()
            {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pipeline pair sides do not match the scoped join",
                ));
            }
            let handoff = handoffs_by_id.get(pair_id).copied().ok_or_else(|| {
                evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "pipeline pair is missing its scoring handoff",
                )
            })?;

            let orientation = if join_entry.reversed() {
                EvaluationOrientation::Swapped
            } else {
                EvaluationOrientation::Forward
            };
            let join_projection = EvaluationPairJoin {
                example_id,
                canonical_pair_id: pair.pair_id.as_str(),
                assignment_id: bundle.scope.assignment_id.as_str(),
                exchange_left_id: row.left_id.as_str(),
                exchange_right_id: row.right_id.as_str(),
                canonical_left_submission_id: pair.left_submission_id.as_str(),
                canonical_right_submission_id: pair.right_submission_id.as_str(),
                orientation,
            };
            examples.push(EvaluationExample {
                example_id,
                left_id: row.left_id.as_str(),
                right_id: row.right_id.as_str(),
                label: row.label,
                split: row.split,
                source_group_id: row.source_group_id.as_str(),
            });
            metadata_map.insert(example_id, metadata);
            strata_map.insert(example_id, stratum);
            if let Some(part) = bundle.calibration_partition.get(example_id) {
                calibration_partition.insert(example_id, *part);
            }
            pair_id_to_examples
                .entry(pair.pair_id.as_str())
                .or_default()
                .push(example_id);
            pair_labels
                .entry(pair.pair_id.as_str())
                .or_default()
                .insert(row.label);

            let mut identities = Vec::new();
            for side in [ExchangeSide::Left, ExchangeSide::Right] {
                let submission_id = match side {
                    ExchangeSide::Left => row.left_id.as_str(),
                    ExchangeSide::Right => row.right_id.as_str(),
                };
                let canonical_side = join_projection.canonical_side_for_exchange_side(side);
                let submission = submission_by_id
                    .get(submission_id)
                    .copied()
                    .ok_or_else(|| {
                        evaluation_error(
                            "evaluation_scope_mismatch",
                            "exchange submission is outside the prepared run scope",
                        )
                    })?;
                let entries = manifest_by_example_side
                    .get(&(example_id, side))
                    .ok_or_else(|| {
                        evaluation_error(
                            "evaluation_content_manifest_mismatch",
                            "bundle content manifest is missing an exchange example side",
                        )
                    })?;
                let mut snapshot_file_ids: BTreeSet<&str> = BTreeSet::new();
                for file in submission.files() {
                    snapshot_file_ids.insert(file.file_id());
                    let entry = entries.get(file.file_id()).copied().ok_or_else(|| {
                        evaluation_error(
                            "evaluation_content_manifest_mismatch",
                            "bundle content manifest is missing a prepared snapshot file",
                        )
                    })?;
                    if entry.content_sha256.as_str() != file.content_sha256()
                        || entry.byte_length != file.decoded_byte_length() as u64
                    {
                        return Err(evaluation_error(
                            "evaluation_content_manifest_mismatch",
                            "bundle content manifest file identity does not match the prepared snapshot",
                        ));
                    }
                    if entry.cohort_id.as_str() != submission.cohort_id() {
                        return Err(evaluation_error(
                            "evaluation_scope_mismatch",
                            "bundle content manifest cohort does not match trusted submission membership",
                        ));
                    }
                    identities.push(EvaluationFileIdentity {
                        example_id,
                        exchange_side: side,
                        canonical_side,
                        submission_id,
                        file_id: file.file_id(),
                        content_sha256: file.content_sha256(),
                        byte_length: entry.byte_length,
                    });
                }
                for (file_id, _) in entries {
                    if !snapshot_file_ids.contains(*file_id) {
                        return Err(evaluation_error(
                            "evaluation_content_manifest_mismatch",
                            "bundle content manifest references a file absent from the prepared snapshot",
                        ));
                    }
                }
            }
            identities.sort_by(|left, right| {
                (left.exchange_side, left.file_id).cmp(&(right.exchange_side, right.file_id))
            });
            resolved_files.insert(example_id, identities);
            joins.insert(example_id, join_projection);

            let mut gold_vec = Vec::with_capacity(adjudication.supporting_spans.len());
            for span in &adjudication.supporting_spans {
                let exchange_side = span.side;
                let exchange_submission_id = match exchange_side {
                    ExchangeSide::Left => row.left_id.as_str(),
                    ExchangeSide::Right => row.right_id.as_str(),
                };
                let resolved = join
                    .resolve_exchange_span(
                        example_id,
                        core_side_label(exchange_side),
                        span.file_id.as_str(),
                        span.content_sha256.as_str(),
                    )
                    .map_err(|_| {
                        evaluation_error(
                            "evaluation_span_file_mismatch",
                            "gold evidence span does not resolve to the joined snapshot file and hash",
                        )
                    })?;
                if resolved.submission_id.as_str() != exchange_submission_id {
                    return Err(evaluation_error(
                        "evaluation_span_file_mismatch",
                        "gold evidence span submission does not match its exchange side",
                    ));
                }
                let manifest_entry = manifest_by_example_side
                    .get(&(example_id, exchange_side))
                    .and_then(|entries| entries.get(span.file_id.as_str()))
                    .copied()
                    .ok_or_else(|| {
                        evaluation_error(
                            "evaluation_span_file_mismatch",
                            "gold evidence span file is not part of the example side content manifest",
                        )
                    })?;
                if manifest_entry.content_sha256.as_str() != span.content_sha256.as_str() {
                    return Err(evaluation_error(
                        "evaluation_span_file_mismatch",
                        "gold evidence span content hash does not match the content manifest",
                    ));
                }
                if manifest_entry.byte_length != resolved.file_byte_length {
                    return Err(evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "gold evidence span file length does not match the content manifest",
                    ));
                }
                gold_vec.push(EvaluationSpan {
                    example_id,
                    side: exchange_side,
                    canonical_side: resolved.canonical_side,
                    submission_id: exchange_submission_id,
                    file_id: span.file_id.as_str(),
                    content_sha256: span.content_sha256.as_str(),
                    start_byte: span.start_byte,
                    end_byte: span.end_byte,
                    file_byte_length: resolved.file_byte_length,
                });
            }
            gold_spans.insert(example_id, gold_vec);

            let mut predicted_vec = Vec::new();
            if pair.status == PairStatus::NotEvaluated && !pair.evidence.is_empty() {
                return Err(evaluation_error(
                    "evaluation_handoff_inconsistent",
                    "not_evaluated pair must not carry predicted evidence",
                ));
            }
            for evidence in &pair.evidence {
                let verified = join
                    .verify_canonical_evidence(example_id, evidence)
                    .map_err(|_| {
                        evaluation_error(
                            "evaluation_span_file_mismatch",
                            "predicted evidence does not resolve through the scoped join",
                        )
                    })?;
                let mut pair_spans = Vec::with_capacity(2);
                for (canonical_span, resolved_span) in [
                    (&evidence.left, &verified.left),
                    (&evidence.right, &verified.right),
                ] {
                    let exchange_side = exchange_side_label(resolved_span.exchange_side);
                    let canonical_side = canonical_span.side;
                    if resolved_span.canonical_side != canonical_side {
                        return Err(evaluation_error(
                            "evaluation_span_file_mismatch",
                            "predicted evidence canonical side does not match the resolved span",
                        ));
                    }
                    let submission_id = match canonical_side {
                        CanonicalSide::Left => pair.left_submission_id.as_str(),
                        CanonicalSide::Right => pair.right_submission_id.as_str(),
                    };
                    if resolved_span.submission_id.as_str() != submission_id {
                        return Err(evaluation_error(
                            "evaluation_span_file_mismatch",
                            "predicted evidence submission does not match its canonical side",
                        ));
                    }
                    let manifest_entry = manifest_by_example_side
                        .get(&(example_id, exchange_side))
                        .and_then(|entries| entries.get(canonical_span.file_id.as_str()))
                        .copied()
                        .ok_or_else(|| {
                            evaluation_error(
                                "evaluation_span_file_mismatch",
                                "predicted evidence file is not part of the example side content manifest",
                            )
                        })?;
                    if manifest_entry.content_sha256.as_str()
                        != canonical_span.content_sha256.as_str()
                    {
                        return Err(evaluation_error(
                            "evaluation_span_file_mismatch",
                            "predicted evidence content hash does not match the content manifest",
                        ));
                    }
                    if manifest_entry.byte_length != resolved_span.file_byte_length {
                        return Err(evaluation_error(
                            "evaluation_content_manifest_mismatch",
                            "predicted evidence file length does not match the content manifest",
                        ));
                    }
                    pair_spans.push(EvaluationSpan {
                        example_id,
                        side: exchange_side,
                        canonical_side,
                        submission_id,
                        file_id: canonical_span.file_id.as_str(),
                        content_sha256: canonical_span.content_sha256.as_str(),
                        start_byte: canonical_span.start_byte,
                        end_byte: canonical_span.end_byte,
                        file_byte_length: resolved_span.file_byte_length,
                    });
                }
                pair_spans.sort_by_key(|span| match span.side {
                    ExchangeSide::Left => 0u8,
                    ExchangeSide::Right => 1u8,
                });
                predicted_vec.extend(pair_spans);
            }
            predicted_spans.insert(example_id, predicted_vec);

            let raw_score = match pair.status {
                PairStatus::NotEvaluated => None,
                PairStatus::Evaluated | PairStatus::Partial => handoff.raw_score,
            };
            if let Some(score) = raw_score {
                if !score.is_finite() {
                    return Err(evaluation_error(
                        "evaluation_handoff_inconsistent",
                        "pair handoff raw score must be finite when present",
                    ));
                }
                raw_scores.insert(example_id, score);
            } else {
                not_evaluated_ids.insert(example_id);
            }
            if pair.status != PairStatus::NotEvaluated {
                candidate_evaluated_ids.insert(example_id);
            }
            let fully_explained = pair.explanation_status == ExplanationStatus::FullyExplained;
            if fully_explained {
                fully_explained_ids.insert(example_id);
            }
            outcomes.insert(
                example_id,
                EvaluationExampleOutcome {
                    example_id,
                    pair_id: pair.pair_id.as_str(),
                    status: pair.status,
                    reason_codes: pair.reason_codes.as_slice(),
                    rank: pair.rank,
                    raw_score,
                    fully_explained,
                    evidence_count: pair.evidence.len(),
                },
            );
        }

        let caller_reference_binding =
            validate_caller_reference(run, recall_reference, input_snapshot_sha256)?;
        let bound_reference: Option<&'a RecallReferenceBinding> =
            output.handoff.recall_reference_binding.as_ref();
        if caller_reference_binding.as_ref() != bound_reference {
            return Err(evaluation_error(
                "evaluation_reference_mismatch",
                "caller recall reference does not match the exact reference bound by the pipeline",
            ));
        }
        if let Some(binding) = bound_reference {
            if !binding.verify_sha256()
                || binding.input_snapshot_sha256.as_str() != input_snapshot_sha256
                || &binding.scope != run.scope()
                || binding.reference.trim().is_empty()
            {
                return Err(evaluation_error(
                    "evaluation_reference_mismatch",
                    "bound recall reference does not match its digest, the verified snapshot, run scope, or label",
                ));
            }
            if binding
                .pair_ids
                .windows(2)
                .any(|window| window[0] >= window[1])
                || binding.pair_ids.iter().any(|pair_id| pair_id.is_empty())
            {
                return Err(evaluation_error(
                    "evaluation_reference_mismatch",
                    "bound recall reference pair identifiers must be canonical, non-empty, and unique",
                ));
            }
            let mut remaining: BTreeSet<&str> =
                binding.pair_ids.iter().map(String::as_str).collect();
            for eligible in crate::coverage::eligible_pair_ids(run) {
                remaining.remove(eligible.as_str());
            }
            if !remaining.is_empty() {
                return Err(evaluation_error(
                    "evaluation_reference_mismatch",
                    "bound recall reference contains pair identifiers outside the prepared run",
                ));
            }
        }
        let reference_pair_ids: Option<&'a [String]> = if let Some(binding) = bound_reference {
            Some(binding.pair_ids.as_slice())
        } else {
            output
                .handoff
                .exhaustive_reference_pair_ids
                .as_ref()
                .map(|ids| ids.as_slice())
        };
        let reference_binding: Option<&'a RecallReferenceBinding> = bound_reference;

        let all_eligible_pair_ids: BTreeSet<String> =
            crate::coverage::eligible_pair_ids(run).collect();

        let (
            exhaustive_reference_ids,
            exhaustive_reference_pair_count,
            exhaustive_reference_mapped_pair_count,
            exhaustive_reference_unmapped_pair_count,
            candidate_evaluated_reference_pair_count,
            exhaustive_reference_positive_count,
            candidate_evaluated_reference_positive_count,
            exhaustive_reference_complete,
            exhaustive_reference_mapped_complete,
            exhaustive_reference_labels_determinate,
            exhaustive_reference_indeterminate_label_pair_count,
        ) = match reference_pair_ids {
            None => (
                None, None, None, None, None, None, None, None, None, None, None,
            ),
            Some(pair_ids) => {
                let reference_set: BTreeSet<&str> = pair_ids.iter().map(String::as_str).collect();
                let complete = reference_set.len() == pair_ids.len()
                    && reference_set.len() == all_eligible_pair_ids.len()
                    && reference_set
                        .iter()
                        .all(|pair_id| all_eligible_pair_ids.contains(*pair_id));
                let mut mapped_examples = BTreeSet::new();
                let mut mapped_pairs = 0usize;
                let mut unmapped_pairs = 0usize;
                let mut candidate_evaluated_pairs = 0usize;
                let mut positive_pairs = 0usize;
                let mut candidate_evaluated_positive_pairs = 0usize;
                let mut indeterminate_label_pairs = 0usize;
                for pair_id in pair_ids {
                    let pair = pairs_by_id.get(pair_id.as_str()).copied().ok_or_else(|| {
                        evaluation_error(
                            "evaluation_handoff_inconsistent",
                            "reference pair identifier is missing from the pipeline output pairs",
                        )
                    })?;
                    let candidate_evaluated = pair.status != PairStatus::NotEvaluated;
                    match pair_id_to_examples.get(pair_id.as_str()) {
                        Some(examples) => {
                            mapped_pairs += 1;
                            mapped_examples.extend(examples.iter().copied());
                            let single_label =
                                pair_labels.get(pair_id.as_str()).and_then(|labels| {
                                    if labels.len() == 1 {
                                        labels.iter().next().copied()
                                    } else {
                                        None
                                    }
                                });
                            let determinate = matches!(
                                single_label,
                                Some(label) if label != DatasetLabel::Uncertain
                            );
                            if !determinate {
                                indeterminate_label_pairs += 1;
                            } else if single_label == Some(DatasetLabel::CopyingPositive) {
                                positive_pairs += 1;
                                if candidate_evaluated {
                                    candidate_evaluated_positive_pairs += 1;
                                }
                            }
                        }
                        None => {
                            unmapped_pairs += 1;
                        }
                    }
                    if candidate_evaluated {
                        candidate_evaluated_pairs += 1;
                    }
                }
                (
                    Some(mapped_examples),
                    Some(pair_ids.len()),
                    Some(mapped_pairs),
                    Some(unmapped_pairs),
                    Some(candidate_evaluated_pairs),
                    Some(positive_pairs),
                    Some(candidate_evaluated_positive_pairs),
                    Some(complete),
                    Some(unmapped_pairs == 0),
                    Some(unmapped_pairs == 0 && indeterminate_label_pairs == 0),
                    Some(indeterminate_label_pairs),
                )
            }
        };

        let mut file_checks: BTreeMap<FileCheckKey<'a>, (u64, Vec<(u64, u64)>)> = BTreeMap::new();
        for spans in gold_spans.values().chain(predicted_spans.values()) {
            for span in spans {
                let check = file_checks
                    .entry((
                        span.example_id,
                        span.side,
                        span.file_id,
                        span.content_sha256,
                    ))
                    .or_insert_with(|| (span.file_byte_length, Vec::new()));
                if check.0 != span.file_byte_length {
                    return Err(evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "evidence spans disagree on the resolved file length",
                    ));
                }
                check.1.push((span.start_byte, span.end_byte));
            }
        }
        for (key, (expected_byte_length, spans)) in &file_checks {
            let (example_id, exchange_side, file_id, content_sha256) = *key;
            let request = ContentRequest {
                example_id: example_id.to_owned(),
                side: exchange_side,
                file_id: file_id.to_owned(),
                expected_content_sha256: content_sha256.to_owned(),
                requested_range: None,
            };
            let resolved = resolver.resolve(&bundle.scope, &request).map_err(|_| {
                evaluation_error(
                    "evaluation_resolver_rejected",
                    "authorized content resolution failed for an evidence file",
                )
            })?;
            let manifest_entry = manifest_by_example_side
                .get(&(example_id, exchange_side))
                .and_then(|entries| entries.get(file_id))
                .copied()
                .ok_or_else(|| {
                    evaluation_error(
                        "evaluation_content_manifest_mismatch",
                        "evidence file is missing from the selected content manifest",
                    )
                })?;
            let cohort_covered = bundle
                .scope
                .cohort_ids
                .iter()
                .any(|cohort| cohort.as_str() == manifest_entry.cohort_id.as_str());
            if resolved.assignment_id.as_str() != bundle.scope.assignment_id.as_str()
                || !cohort_covered
                || resolved.example_id.as_str() != example_id
                || resolved.side != exchange_side
                || resolved.file_id.as_str() != file_id
                || resolved.content_sha256.as_str() != content_sha256
                || resolved.start_byte != 0
                || resolved.end_byte != resolved.bytes.len() as u64
            {
                return Err(evaluation_error(
                    "evaluation_resolver_rejected",
                    "authorized content resolver returned inconsistent provenance",
                ));
            }
            if resolved.bytes.len() as u64 != *expected_byte_length {
                return Err(evaluation_error(
                    "evaluation_content_manifest_mismatch",
                    "resolved content length does not match the content manifest",
                ));
            }
            if sha256_hex(&resolved.bytes).as_str() != content_sha256 {
                return Err(evaluation_error(
                    "evaluation_source_hash_mismatch",
                    "resolved content hash does not match the expected content hash",
                ));
            }
            let text = std::str::from_utf8(&resolved.bytes).map_err(|_| {
                evaluation_error(
                    "evaluation_source_not_utf8",
                    "resolved content is not valid original UTF-8",
                )
            })?;
            let total_bytes = resolved.bytes.len() as u64;
            for &(start_byte, end_byte) in spans {
                if start_byte >= end_byte || end_byte > total_bytes {
                    return Err(evaluation_error(
                        "evaluation_span_bounds",
                        "evidence span offsets are outside the resolved file",
                    ));
                }
                let start = usize::try_from(start_byte).map_err(|_| {
                    evaluation_error(
                        "evaluation_span_bounds",
                        "evidence span start offset is invalid",
                    )
                })?;
                let end = usize::try_from(end_byte).map_err(|_| {
                    evaluation_error(
                        "evaluation_span_bounds",
                        "evidence span end offset is invalid",
                    )
                })?;
                if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                    return Err(evaluation_error(
                        "evaluation_span_utf8_boundary",
                        "evidence span offsets are not valid UTF-8 scalar boundaries",
                    ));
                }
            }
            if let Some(store) = capture.as_mut() {
                let store: &mut BTreeMap<VerifiedContentKey, Vec<u8>> = &mut **store;
                store.insert(
                    (
                        example_id.to_owned(),
                        exchange_side,
                        file_id.to_owned(),
                        content_sha256.to_owned(),
                    ),
                    resolved.bytes,
                );
            }
        }

        let coverage = EvaluationCoverage {
            scope: &output.handoff.coverage.scope,
            mode: output.handoff.coverage.mode,
            eligible_pairs: output.handoff.coverage.eligible_pairs,
            candidate_pairs: output.handoff.coverage.candidate_pairs,
            evaluated_pairs: output.handoff.coverage.evaluated_pairs,
            partial_pairs: output.handoff.coverage.partial_pairs,
            not_evaluated_pairs: output.handoff.coverage.not_evaluated_pairs,
            not_evaluated_by_reason: output.handoff.coverage.not_evaluated_by_reason.as_slice(),
            complete: output.handoff.coverage.complete,
            inclusion_rules: output.handoff.coverage.inclusion_rules.as_str(),
            enumeration_rule: output.handoff.coverage.enumeration_rule.as_deref(),
            recall: &output.handoff.coverage.recall,
            approximation: output.handoff.coverage.approximation.as_ref(),
        };

        Ok(Self {
            bundle_id: bundle.bundle_id.as_str(),
            bundle_version: bundle.bundle_version.as_str(),
            bundle_sha256: bundle.compute_bundle_sha256(),
            split,
            dataset_scope: &bundle.scope,
            run_scope: run.scope(),
            input_snapshot_sha256,
            manifest,
            analysis_context: &output.provenance.analysis_context,
            replay_provenance,
            loaded_artifacts: output.loaded_artifacts.as_slice(),
            pipeline_version: manifest.versions.pipeline_version.as_str(),
            handoff_version: manifest.versions.handoff_version.as_str(),
            split_proof: &bundle.split_proof,
            package_projection: bundle.package_projection.as_ref(),
            examples,
            metadata: metadata_map,
            strata: strata_map,
            calibration_partition,
            joins,
            gold_spans,
            predicted_spans,
            resolved_files,
            outcomes,
            raw_scores,
            not_evaluated_ids,
            candidate_evaluated_ids,
            exhaustive_reference_ids,
            exhaustive_reference_pair_count,
            exhaustive_reference_mapped_pair_count,
            exhaustive_reference_unmapped_pair_count,
            candidate_evaluated_reference_pair_count,
            exhaustive_reference_positive_count,
            candidate_evaluated_reference_positive_count,
            exhaustive_reference_complete,
            exhaustive_reference_mapped_complete,
            exhaustive_reference_labels_determinate,
            exhaustive_reference_indeterminate_label_pair_count,
            recall_reference_binding: reference_binding,
            fully_explained_ids,
            coverage,
            exclusions: output.handoff.exclusions.as_slice(),
        })
    }
}

fn evaluation_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn evaluation_bundle_error(error: DatasetError) -> DetectionError {
    let reason = match error {
        DatasetError::Unauthorized => "unauthorized",
        DatasetError::SplitLeakage => "split_leakage",
        DatasetError::InvalidInput(reason) => reason,
    };
    DetectionError {
        code: "evaluation_bundle_invalid".to_owned(),
        message: format!("evaluation bundle validation failed: {reason}"),
    }
}

fn core_side_label(side: ExchangeSide) -> CanonicalSide {
    match side {
        ExchangeSide::Left => CanonicalSide::Left,
        ExchangeSide::Right => CanonicalSide::Right,
    }
}

fn exchange_side_label(side: CanonicalSide) -> ExchangeSide {
    match side {
        CanonicalSide::Left => ExchangeSide::Left,
        CanonicalSide::Right => ExchangeSide::Right,
    }
}

fn core_label(label: DatasetLabel) -> CoreLabel {
    match label {
        DatasetLabel::CopyingPositive => CoreLabel::CopyingPositive,
        DatasetLabel::SharedSourceNegative => CoreLabel::SharedSourceNegative,
        DatasetLabel::PermittedCollaborationNegative => CoreLabel::PermittedCollaborationNegative,
        DatasetLabel::UnrelatedNegative => CoreLabel::UnrelatedNegative,
        DatasetLabel::Uncertain => CoreLabel::Uncertain,
    }
}

fn core_split(split: Split) -> DatasetSplit {
    match split {
        Split::Train => DatasetSplit::Train,
        Split::Calibration => DatasetSplit::Calibration,
        Split::Test => DatasetSplit::Test,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Hasher::digest(bytes);
    let mut rendered = String::with_capacity(64);
    for &byte in digest.as_slice() {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}
