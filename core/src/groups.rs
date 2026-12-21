//! Deterministic strong-edge navigational groups and v1 alternative
//! explanations.
//!
//! The producer derives everything from one prepared trusted scope, the
//! immutable admitted snapshots, and already-evaluated lexical pair
//! observations:
//!
//! - Each admitted file is normalized to the pinned `v1` view once per
//!   analysis. Whitespace-stripped normalized text is kept for cohort
//!   repetition and registry containment checks; full normalized text is kept
//!   only for files referenced by chunk-provenance evidence. Pair and span
//!   processing never re-reads or re-normalizes snapshot files.
//! - Strong edges are evaluated or partial pairs whose exact maximum
//!   chunk-pair char 5-gram Jaccard ratio is at least `0.5`. Connected
//!   components with at least one strong edge produce navigational
//!   [`GroupSummary`] records; `evaluated_pair_ids` contains only the
//!   evaluated or partial pairs whose endpoints both lie in the component, so
//!   non-evaluated or unobserved pairs never become transitive edges.
//! - Each retained canonical evidence span pair receives every applicable v1
//!   annotation (shared source, permitted collaboration, boilerplate, and
//!   repeated across cohort) in deterministic kind/ID order. For every pair
//!   with evidence, each explanation kind/ID lists sorted evidence IDs and a
//!   confidence equal to the bilateral minimum of explained raw-byte length
//!   over total retained raw-byte length. A pair is `FullyExplained` when the
//!   union of evidenced annotations covers all retained spans on both sides
//!   (bilateral explained raw coverage `1.0`), `PartiallyExplained` when that
//!   coverage is strictly between `0.0` and `1.0`, and `Unexplained` otherwise
//!   or when no evidence exists. A `FullyExplained` pair is left without a risk
//!   estimate or copying-positive review band by downstream policy, while
//!   retaining its raw similarity and verified evidence.
//!
//! No model output or model-dependent claim enters this module; every
//! explanation is backed only by declared scope/registry metadata, admitted
//! file content, and actual evidence spans.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sha2::{Digest, Sha256 as Hasher};

use crate::coverage::PairStatus;
use crate::detection::{DetectionError, GroupSummary};
use crate::evidence::{EvidenceAnnotation, EvidenceSpanPair, RawSpan, Side, SpanProvenance};
use crate::input::CollaborationGroup;
use crate::lexical::Char5Jaccard;
use crate::prepare::PreparedRun;
use crate::risk::{AlternativeExplanation, ExplanationKind, ExplanationStatus};
use crate::views::{NormalizedView, VIEW_ID, VIEW_VERSION};
use crate::{Id, SnapshotFile};

/// Version recorded in deterministic, content-free group explanation summaries.
pub const GROUP_SUMMARY_TEMPLATE_VERSION: &str = "group-summary-v1";

/// Fixed, versioned domain-separation label for navigational group identity.
const GROUP_ID_DOMAIN: &[u8] = b"homework-detector/group-id/v1";

/// One evaluated or partial pair observation consumed by the group producer.
///
/// `evidence` is the pair's retained canonical, already verified evidence in
/// canonical order. The producer preserves each evidence ID and both raw
/// spans unchanged and replaces only `annotations` with the computed v1
/// annotations. `max_char5_jaccard` is the exact integer ratio from the
/// pair's lexical observation; `NotEvaluated` observations are ignored.
#[derive(Clone, Debug)]
pub struct PairObservation<'a> {
    pub pair_id: &'a str,
    pub left_submission_id: &'a str,
    pub right_submission_id: &'a str,
    pub status: PairStatus,
    pub max_char5_jaccard: Option<Char5Jaccard>,
    pub evidence: &'a [EvidenceSpanPair],
}

/// Annotated retained evidence and alternative explanations for one
/// evaluated or partial pair.
#[derive(Clone, Debug, PartialEq)]
pub struct PairExplanation {
    pub pair_id: Id,
    /// Retained evidence in input order with computed v1 annotations.
    pub evidence: Vec<EvidenceSpanPair>,
    /// Explanation kinds/IDs in deterministic kind order and sorted IDs.
    pub explanations: Vec<AlternativeExplanation>,
    pub explanation_status: ExplanationStatus,
}

/// Navigational groups and per-pair explanations derived from one prepared run.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupAnalysis {
    /// Components with at least one strong edge, ordered by group ID ascending.
    pub groups: Vec<GroupSummary>,
    /// Evaluated or partial explanations ordered by pair ID ascending.
    pub pair_explanations: Vec<PairExplanation>,
}

impl GroupAnalysis {
    /// Look up the explanation record for a pair ID, if the pair was evaluated
    /// or partial and included in the observations.
    pub fn pair_explanation(&self, pair_id: &str) -> Option<&PairExplanation> {
        self.pair_explanations
            .binary_search_by(|entry| entry.pair_id.as_str().cmp(pair_id))
            .ok()
            .map(|index| &self.pair_explanations[index])
    }
}

/// Produce navigational groups and v1 evidence explanations for a prepared run.
///
/// Collaboration membership comes only from the validated groups retained by
/// the prepared run, and shared-source eligibility only from its validated
/// in-scope registry snapshots. Every admitted snapshot file is read and
/// normalized at most once regardless of the number of pairs or evidence
/// spans.
pub fn analyze_groups(
    run: &PreparedRun,
    observations: &[PairObservation<'_>],
) -> Result<GroupAnalysis, DetectionError> {
    let needed_chunk_files = collect_needed_chunk_files(observations);
    let scope = ScopeIndex::build(run, &needed_chunk_files);

    let mut raw_facts: HashMap<String, SequenceFacts> = HashMap::new();
    let mut chunk_facts: HashMap<String, SequenceFacts> = HashMap::new();
    let mut evaluated_pairs: Vec<EvaluatedPair> = Vec::new();

    for observation in observations {
        if !is_evaluated_or_partial(observation.status) {
            continue;
        }
        let left_index = scope.submission_index(observation.left_submission_id)?;
        let right_index = scope.submission_index(observation.right_submission_id)?;
        let explanation = build_pair_explanation(
            &scope,
            observation,
            left_index,
            right_index,
            &mut raw_facts,
            &mut chunk_facts,
        )?;
        let strong = observation
            .max_char5_jaccard
            .is_some_and(Char5Jaccard::at_least_half);
        evaluated_pairs.push(EvaluatedPair {
            left_index,
            right_index,
            strong,
            explanation,
        });
    }

    let groups = build_groups(&scope, &evaluated_pairs);
    let mut pair_explanations: Vec<PairExplanation> = evaluated_pairs
        .into_iter()
        .map(|pair| pair.explanation)
        .collect();
    pair_explanations.sort_by(|left, right| left.pair_id.cmp(&right.pair_id));

    Ok(GroupAnalysis {
        groups,
        pair_explanations,
    })
}

fn is_evaluated_or_partial(status: PairStatus) -> bool {
    matches!(status, PairStatus::Evaluated | PairStatus::Partial)
}

/// Collect the `(submission, file, content hash)` keys referenced by
/// chunk-provenance evidence so their full normalized text is retained.
fn collect_needed_chunk_files(
    observations: &[PairObservation<'_>],
) -> BTreeSet<(String, String, String)> {
    let mut borrowed: BTreeSet<(&str, &str, &str)> = BTreeSet::new();
    for observation in observations {
        if !is_evaluated_or_partial(observation.status) {
            continue;
        }
        for evidence in observation.evidence {
            if matches!(evidence.left.provenance, SpanProvenance::Chunk(_)) {
                borrowed.insert((
                    observation.left_submission_id,
                    evidence.left.file_id.as_str(),
                    evidence.left.content_sha256.as_str(),
                ));
            }
            if matches!(evidence.right.provenance, SpanProvenance::Chunk(_)) {
                borrowed.insert((
                    observation.right_submission_id,
                    evidence.right.file_id.as_str(),
                    evidence.right.content_sha256.as_str(),
                ));
            }
        }
    }
    borrowed
        .into_iter()
        .map(|(submission, file, hash)| (submission.to_owned(), file.to_owned(), hash.to_owned()))
        .collect()
}

struct EvaluatedPair {
    left_index: usize,
    right_index: usize,
    strong: bool,
    explanation: PairExplanation,
}

struct ScopeIndex<'a> {
    run: &'a PreparedRun,
    submissions: Vec<SubmissionText<'a>>,
    submission_by_id: BTreeMap<&'a str, usize>,
    /// In-scope registry entries ordered by `registry_id` ascending.
    sources: Vec<SourceText<'a>>,
    collaborations: CollaborationIndex,
}

struct SubmissionText<'a> {
    submission_id: &'a str,
    cohort_id: &'a str,
    files: Vec<FileText<'a>>,
}

struct FileText<'a> {
    file_id: &'a str,
    content_sha256: &'a str,
    decoded_byte_length: u64,
    /// Normalized v1 text with all Unicode whitespace removed.
    nonspace: String,
    /// Full normalized v1 text, retained only for files referenced by
    /// chunk-provenance evidence.
    normalized: Option<String>,
}

impl<'a> FileText<'a> {
    fn new(file: &'a SnapshotFile, include_normalized: bool) -> Self {
        let view = NormalizedView::new(file.text());
        let nonspace: String = view
            .text()
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        let normalized = include_normalized.then(|| view.text().to_owned());
        Self {
            file_id: file.file_id(),
            content_sha256: file.content_sha256(),
            decoded_byte_length: file.decoded_byte_length() as u64,
            nonspace,
            normalized,
        }
    }
}

struct SourceText<'a> {
    registry_id: &'a str,
    provenance: &'a str,
    cohort_id: &'a str,
    files_nonspace: Vec<String>,
}

struct CollaborationGroupText {
    id: Id,
    members: BTreeSet<Id>,
}

struct CollaborationIndex {
    groups: Vec<CollaborationGroupText>,
    member_groups: BTreeMap<Id, Vec<usize>>,
}

impl CollaborationIndex {
    fn new(collaborations: &[CollaborationGroup]) -> Self {
        let mut groups = Vec::with_capacity(collaborations.len());
        let mut member_groups: BTreeMap<Id, Vec<usize>> = BTreeMap::new();
        for (index, group) in collaborations.iter().enumerate() {
            let members: BTreeSet<Id> = group.submission_ids.iter().cloned().collect();
            for submission_id in &group.submission_ids {
                member_groups
                    .entry(submission_id.clone())
                    .or_default()
                    .push(index);
            }
            groups.push(CollaborationGroupText {
                id: group.collaboration_id.clone(),
                members,
            });
        }
        Self {
            groups,
            member_groups,
        }
    }

    /// Collaboration IDs whose declared group contains both submissions.
    fn common_group_ids(&self, left: &str, right: &str) -> Vec<Id> {
        let Some(left_groups) = self.member_groups.get(left) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for &index in left_groups {
            let group = &self.groups[index];
            if group.members.contains(right) {
                ids.push(group.id.clone());
            }
        }
        ids.sort();
        ids.dedup();
        ids
    }
}

impl<'a> ScopeIndex<'a> {
    fn build(
        run: &'a PreparedRun,
        needed_chunk_files: &BTreeSet<(String, String, String)>,
    ) -> Self {
        let submissions = run.submissions();
        let mut submission_texts = Vec::with_capacity(submissions.len());
        let mut submission_by_id = BTreeMap::new();

        for (index, submission) in submissions.iter().enumerate() {
            submission_by_id.insert(submission.submission_id(), index);
            let files = submission
                .files()
                .iter()
                .map(|file| {
                    let include_normalized = needed_chunk_files.contains(&(
                        submission.submission_id().to_owned(),
                        file.file_id().to_owned(),
                        file.content_sha256().to_owned(),
                    ));
                    FileText::new(file, include_normalized)
                })
                .collect();
            submission_texts.push(SubmissionText {
                submission_id: submission.submission_id(),
                cohort_id: submission.cohort_id(),
                files,
            });
        }

        let scope = run.scope();
        let mut sources: Vec<SourceText<'a>> = run
            .sources()
            .iter()
            .filter(|source| {
                source.assignment_id() == scope.assignment_id
                    && scope
                        .included_cohort_ids
                        .iter()
                        .any(|cohort_id| cohort_id == source.cohort_id())
            })
            .map(|source| SourceText {
                registry_id: source.registry_id(),
                provenance: source.provenance(),
                cohort_id: source.cohort_id(),
                files_nonspace: source.files().iter().map(file_nonspace).collect(),
            })
            .collect();
        sources.sort_by(|left, right| left.registry_id.cmp(right.registry_id));

        Self {
            run,
            submissions: submission_texts,
            submission_by_id,
            sources,
            collaborations: CollaborationIndex::new(run.collaboration_groups()),
        }
    }

    fn submission_index(&self, submission_id: &str) -> Result<usize, DetectionError> {
        self.submission_by_id
            .get(submission_id)
            .copied()
            .ok_or_else(observation_out_of_scope)
    }

    fn repeated_across_cohort(&self, sequence: &str) -> bool {
        if sequence.chars().count() < 5 {
            return false;
        }
        let mut matched_count = 0usize;
        let mut possible_groups: Option<Vec<usize>> = None;
        for submission in &self.submissions {
            let appears = submission
                .files
                .iter()
                .any(|file| file.nonspace.contains(sequence));
            if !appears {
                continue;
            }
            matched_count += 1;
            let memberships = self
                .collaborations
                .member_groups
                .get(submission.submission_id);
            match &mut possible_groups {
                None => {
                    possible_groups = Some(
                        memberships
                            .map(|groups| groups.to_vec())
                            .unwrap_or_default(),
                    );
                }
                Some(groups) => {
                    groups.retain(|&group_index| {
                        self.collaborations.groups[group_index]
                            .members
                            .contains(submission.submission_id)
                    });
                }
            }
            if matched_count >= 3
                && possible_groups
                    .as_ref()
                    .is_some_and(|groups| groups.is_empty())
            {
                return true;
            }
        }
        matched_count >= 3
            && possible_groups
                .as_ref()
                .is_some_and(|groups| groups.is_empty())
    }

    fn sequence_facts(&self, sequence: &str) -> SequenceFacts {
        if sequence.is_empty() {
            return SequenceFacts {
                repeated: false,
                source_indices: Vec::new(),
            };
        }
        let mut source_indices = Vec::new();
        for (index, source) in self.sources.iter().enumerate() {
            if source
                .files_nonspace
                .iter()
                .any(|text| text.contains(sequence))
            {
                source_indices.push(index);
            }
        }
        SequenceFacts {
            repeated: self.repeated_across_cohort(sequence),
            source_indices,
        }
    }
}

#[derive(Clone)]
struct SequenceFacts {
    repeated: bool,
    /// Indices into `ScopeIndex::sources` whose admitted files contain the
    /// sequence, in ascending `registry_id` order.
    source_indices: Vec<usize>,
}

fn file_nonspace(file: &SnapshotFile) -> String {
    let view = NormalizedView::new(file.text());
    view.text()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ExplanationKey {
    SharedSource(Id),
    PermittedCollaboration(Id),
    CommonBoilerplate,
    RepeatedAcrossCohort,
}

#[derive(Default)]
struct ExplanationAccumulator {
    left_bytes: u64,
    right_bytes: u64,
    evidence_ids: BTreeSet<Id>,
}

fn build_pair_explanation(
    scope: &ScopeIndex<'_>,
    observation: &PairObservation<'_>,
    left_index: usize,
    right_index: usize,
    raw_facts: &mut HashMap<String, SequenceFacts>,
    chunk_facts: &mut HashMap<String, SequenceFacts>,
) -> Result<PairExplanation, DetectionError> {
    let left_submission = &scope.submissions[left_index];
    let right_submission = &scope.submissions[right_index];
    let shared_cohort = (left_submission.cohort_id == right_submission.cohort_id)
        .then_some(left_submission.cohort_id);
    let collaboration_ids = scope.collaborations.common_group_ids(
        left_submission.submission_id,
        right_submission.submission_id,
    );

    let mut annotated_evidence = Vec::with_capacity(observation.evidence.len());
    let mut accumulators: BTreeMap<ExplanationKey, ExplanationAccumulator> = BTreeMap::new();
    let mut total_left_bytes = 0u64;
    let mut total_right_bytes = 0u64;
    let mut explained_left_bytes = 0u64;
    let mut explained_right_bytes = 0u64;

    for evidence in observation.evidence {
        if evidence.left.side != Side::Left || evidence.right.side != Side::Right {
            return Err(evidence_unresolved());
        }
        let left_length = span_byte_length(&evidence.left)?;
        let right_length = span_byte_length(&evidence.right)?;
        total_left_bytes += left_length;
        total_right_bytes += right_length;

        let left_file = resolve_file(scope, left_index, &evidence.left)?;
        let _right_file = resolve_file(scope, right_index, &evidence.right)?;
        let facts =
            sequence_facts_for_span(scope, left_file, &evidence.left, raw_facts, chunk_facts)?;

        let mut annotations = Vec::new();
        let mut boilerplate = false;
        if let Some(cohort_id) = shared_cohort {
            for &source_index in &facts.source_indices {
                let source = &scope.sources[source_index];
                if source.cohort_id != cohort_id {
                    continue;
                }
                annotations.push(EvidenceAnnotation::SharedSource {
                    registry_id: source.registry_id.to_owned(),
                });
                if matches!(source.provenance, "common_library" | "template") {
                    boilerplate = true;
                }
            }
        }
        if boilerplate {
            annotations.push(EvidenceAnnotation::Boilerplate);
        }
        for collaboration_id in &collaboration_ids {
            annotations.push(EvidenceAnnotation::PermittedCollaboration {
                collaboration_id: collaboration_id.clone(),
            });
        }
        if facts.repeated {
            annotations.push(EvidenceAnnotation::RepeatedAcrossCohort);
        }
        normalize_annotations(&mut annotations);

        if !annotations.is_empty() {
            explained_left_bytes += left_length;
            explained_right_bytes += right_length;
            for annotation in &annotations {
                let key = explanation_key(annotation);
                let accumulator = accumulators.entry(key).or_default();
                accumulator.left_bytes += left_length;
                accumulator.right_bytes += right_length;
                accumulator
                    .evidence_ids
                    .insert(evidence.evidence_id.clone());
            }
        }

        annotated_evidence.push(EvidenceSpanPair {
            evidence_id: evidence.evidence_id.clone(),
            left: evidence.left.clone(),
            right: evidence.right.clone(),
            annotations,
        });
    }

    let explanations = accumulators
        .into_iter()
        .map(|(key, accumulator)| {
            finalize_explanation(key, accumulator, total_left_bytes, total_right_bytes)
        })
        .collect();
    let explanation_status = classify_explanation_status(
        observation.evidence.is_empty(),
        explained_left_bytes,
        explained_right_bytes,
        total_left_bytes,
        total_right_bytes,
    );

    Ok(PairExplanation {
        pair_id: observation.pair_id.to_owned(),
        evidence: annotated_evidence,
        explanations,
        explanation_status,
    })
}

fn resolve_file<'scope, 'run>(
    scope: &'scope ScopeIndex<'run>,
    submission_index: usize,
    span: &RawSpan,
) -> Result<&'scope FileText<'run>, DetectionError> {
    scope.submissions[submission_index]
        .files
        .iter()
        .find(|file| file.file_id == span.file_id && file.content_sha256 == span.content_sha256)
        .ok_or_else(evidence_unresolved)
}

fn sequence_facts_for_span(
    scope: &ScopeIndex<'_>,
    file: &FileText<'_>,
    span: &RawSpan,
    raw_facts: &mut HashMap<String, SequenceFacts>,
    chunk_facts: &mut HashMap<String, SequenceFacts>,
) -> Result<SequenceFacts, DetectionError> {
    if span.view.view_id != VIEW_ID || span.view.view_version != VIEW_VERSION {
        return Err(evidence_view_unsupported());
    }
    match &span.provenance {
        SpanProvenance::RawFile(_) => {
            if span.start_byte != 0 || span.end_byte != file.decoded_byte_length {
                return Err(evidence_unresolved());
            }
            if let Some(facts) = raw_facts.get(file.content_sha256) {
                return Ok(facts.clone());
            }
            let facts = scope.sequence_facts(&file.nonspace);
            raw_facts.insert(file.content_sha256.to_owned(), facts.clone());
            Ok(facts)
        }
        SpanProvenance::Chunk(provenance) => {
            let normalized = file.normalized.as_deref().ok_or_else(evidence_unresolved)?;
            let slice = normalized
                .get(provenance.view_range.clone())
                .ok_or_else(evidence_unresolved)?;
            let sequence: String = slice.chars().filter(|ch| !ch.is_whitespace()).collect();
            if let Some(facts) = chunk_facts.get(sequence.as_str()) {
                return Ok(facts.clone());
            }
            let facts = scope.sequence_facts(&sequence);
            chunk_facts.insert(sequence, facts.clone());
            Ok(facts)
        }
    }
}

fn span_byte_length(span: &RawSpan) -> Result<u64, DetectionError> {
    let length = span
        .end_byte
        .checked_sub(span.start_byte)
        .ok_or_else(evidence_unresolved)?;
    if length == 0 {
        return Err(evidence_unresolved());
    }
    Ok(length)
}

fn normalize_annotations(annotations: &mut Vec<EvidenceAnnotation>) {
    annotations.sort_by(|left, right| annotation_order(left).cmp(&annotation_order(right)));
    annotations.dedup();
}

/// Canonical v1 annotation kind order: shared source, permitted
/// collaboration, boilerplate, repeated across cohort; IDs sort within kind.
fn annotation_order(annotation: &EvidenceAnnotation) -> (u8, &str) {
    match annotation {
        EvidenceAnnotation::SharedSource { registry_id } => (0, registry_id.as_str()),
        EvidenceAnnotation::PermittedCollaboration { collaboration_id } => {
            (1, collaboration_id.as_str())
        }
        EvidenceAnnotation::Boilerplate => (2, ""),
        EvidenceAnnotation::RepeatedAcrossCohort => (3, ""),
    }
}

fn explanation_key(annotation: &EvidenceAnnotation) -> ExplanationKey {
    match annotation {
        EvidenceAnnotation::SharedSource { registry_id } => {
            ExplanationKey::SharedSource(registry_id.clone())
        }
        EvidenceAnnotation::PermittedCollaboration { collaboration_id } => {
            ExplanationKey::PermittedCollaboration(collaboration_id.clone())
        }
        EvidenceAnnotation::Boilerplate => ExplanationKey::CommonBoilerplate,
        EvidenceAnnotation::RepeatedAcrossCohort => ExplanationKey::RepeatedAcrossCohort,
    }
}

fn finalize_explanation(
    key: ExplanationKey,
    accumulator: ExplanationAccumulator,
    total_left_bytes: u64,
    total_right_bytes: u64,
) -> AlternativeExplanation {
    let confidence = bilateral_confidence(
        accumulator.left_bytes,
        accumulator.right_bytes,
        total_left_bytes,
        total_right_bytes,
    );
    let evidence_ids: Vec<Id> = accumulator.evidence_ids.into_iter().collect();
    match key {
        ExplanationKey::SharedSource(registry_id) => AlternativeExplanation {
            kind: ExplanationKind::SharedSource,
            confidence,
            registry_id: Some(registry_id.clone()),
            collaboration_id: None,
            evidence_ids,
            summary: format!(
                "retained evidence matches declared shared-source registry entry {registry_id}"
            ),
        },
        ExplanationKey::PermittedCollaboration(collaboration_id) => AlternativeExplanation {
            kind: ExplanationKind::PermittedCollaboration,
            confidence,
            registry_id: None,
            collaboration_id: Some(collaboration_id.clone()),
            evidence_ids,
            summary: format!(
                "both submissions belong to permitted collaboration group {collaboration_id}"
            ),
        },
        ExplanationKey::CommonBoilerplate => AlternativeExplanation {
            kind: ExplanationKind::CommonBoilerplate,
            confidence,
            registry_id: None,
            collaboration_id: None,
            evidence_ids,
            summary: "retained evidence matches declared common-library or template material"
                .to_owned(),
        },
        ExplanationKey::RepeatedAcrossCohort => AlternativeExplanation {
            kind: ExplanationKind::RepeatedAcrossCohort,
            confidence,
            registry_id: None,
            collaboration_id: None,
            evidence_ids,
            summary:
                "retained evidence repeats across at least three submissions outside one collaboration group"
                    .to_owned(),
        },
    }
}

fn bilateral_confidence(
    annotated_left: u64,
    annotated_right: u64,
    total_left: u64,
    total_right: u64,
) -> f64 {
    if total_left == 0 || total_right == 0 {
        return 0.0;
    }
    let left = annotated_left as f64 / total_left as f64;
    let right = annotated_right as f64 / total_right as f64;
    left.min(right)
}

fn classify_explanation_status(
    evidence_empty: bool,
    explained_left: u64,
    explained_right: u64,
    total_left: u64,
    total_right: u64,
) -> ExplanationStatus {
    if evidence_empty || total_left == 0 || total_right == 0 {
        return ExplanationStatus::Unexplained;
    }
    if explained_left == 0 || explained_right == 0 {
        return ExplanationStatus::Unexplained;
    }
    if explained_left == total_left && explained_right == total_right {
        ExplanationStatus::FullyExplained
    } else {
        ExplanationStatus::PartiallyExplained
    }
}

fn build_groups(scope: &ScopeIndex<'_>, evaluated: &[EvaluatedPair]) -> Vec<GroupSummary> {
    let node_count = scope.submissions.len();
    let mut graph = DisjointSet::new(node_count);
    let mut strong_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    for pair in evaluated {
        if !pair.strong || pair.left_index == pair.right_index {
            continue;
        }
        let edge = if pair.left_index < pair.right_index {
            (pair.left_index, pair.right_index)
        } else {
            (pair.right_index, pair.left_index)
        };
        strong_edges.insert(edge);
        graph.union(edge.0, edge.1);
    }
    if strong_edges.is_empty() {
        return Vec::new();
    }

    let roots: Vec<usize> = (0..node_count).map(|index| graph.find(index)).collect();
    let mut strong_count_by_root: BTreeMap<usize, u64> = BTreeMap::new();
    for &(left, _) in &strong_edges {
        *strong_count_by_root.entry(roots[left]).or_insert(0) += 1;
    }
    let mut members_by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, &root) in roots.iter().enumerate() {
        members_by_root.entry(root).or_default().push(index);
    }

    let mut evaluated_ids_by_root: BTreeMap<usize, BTreeSet<Id>> = BTreeMap::new();
    let mut registry_ids_by_root: BTreeMap<usize, BTreeSet<Id>> = BTreeMap::new();
    for pair in evaluated {
        let root = roots[pair.left_index];
        if root != roots[pair.right_index] || !strong_count_by_root.contains_key(&root) {
            continue;
        }
        evaluated_ids_by_root
            .entry(root)
            .or_default()
            .insert(pair.explanation.pair_id.clone());
        for explanation in &pair.explanation.explanations {
            if explanation.kind == ExplanationKind::SharedSource {
                if let Some(registry_id) = &explanation.registry_id {
                    registry_ids_by_root
                        .entry(root)
                        .or_default()
                        .insert(registry_id.clone());
                }
            }
        }
    }

    let run = scope.run;
    let mut groups = Vec::with_capacity(strong_count_by_root.len());
    for (&root, &strong_count) in &strong_count_by_root {
        let mut member_indices = members_by_root.remove(&root).unwrap_or_default();
        member_indices.sort_by(|&left, &right| {
            scope.submissions[left]
                .submission_id
                .cmp(scope.submissions[right].submission_id)
        });
        let member_ids: Vec<Id> = member_indices
            .iter()
            .map(|&index| scope.submissions[index].submission_id.to_owned())
            .collect();
        let group_id = group_id_for_members(&member_ids);
        let submission_count = member_ids.len() as u64;
        let possible_edges = submission_count * submission_count.saturating_sub(1) / 2;
        let common_source_warning = submission_count >= 3 && strong_count * 5 >= possible_edges * 4;
        let evaluated_pair_ids: Vec<Id> = evaluated_ids_by_root
            .remove(&root)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let explanation_summary = if common_source_warning {
            let registry_ids: Vec<&str> = registry_ids_by_root
                .get(&root)
                .map(|ids| ids.iter().map(|id| id.as_str()).collect())
                .unwrap_or_default();
            Some(group_summary_text(
                submission_count,
                strong_count,
                evaluated_pair_ids.len() as u64,
                &registry_ids,
            ))
        } else {
            None
        };
        groups.push(GroupSummary {
            group_id,
            scope: run.scope().clone(),
            mode: *run.mode(),
            submission_ids: member_ids,
            evaluated_pair_ids,
            common_source_warning,
            explanation_summary,
            threshold_policy_version: run.versions().threshold_policy_version.clone(),
        });
    }
    groups.sort_by(|left, right| left.group_id.cmp(&right.group_id));
    groups
}

fn group_id_for_members(members: &[Id]) -> Id {
    let mut state = Hasher::new();
    update_framed(&mut state, GROUP_ID_DOMAIN);
    state.update((members.len() as u64).to_be_bytes());
    for member in members {
        update_framed(&mut state, member.as_bytes());
    }
    render_lowercase_hex(state.finalize().as_slice())
}

fn group_summary_text(
    submission_count: u64,
    strong_edge_count: u64,
    evaluated_pair_count: u64,
    registry_ids: &[&str],
) -> String {
    format!(
        "{GROUP_SUMMARY_TEMPLATE_VERSION} submissions={submission_count} strong_edges={strong_edge_count} evaluated_pairs={evaluated_pair_count} shared_source_registry_ids=[{}]",
        registry_ids.join(",")
    )
}

struct DisjointSet {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl DisjointSet {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            size: vec![1; count],
        }
    }

    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            self.parent[node] = self.parent[self.parent[node]];
            node = self.parent[node];
        }
        node
    }

    fn union(&mut self, left: usize, right: usize) {
        let left_root = self.find(left);
        let right_root = self.find(right);
        if left_root == right_root {
            return;
        }
        if self.size[left_root] < self.size[right_root] {
            self.parent[left_root] = right_root;
            self.size[right_root] += self.size[left_root];
        } else {
            self.parent[right_root] = left_root;
            self.size[left_root] += self.size[right_root];
        }
    }
}

fn update_framed(state: &mut Hasher, bytes: &[u8]) {
    let length = u64::try_from(bytes.len()).expect("framed field length fits u64");
    state.update(length.to_be_bytes());
    state.update(bytes);
}

fn render_lowercase_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rendered = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}

fn observation_out_of_scope() -> DetectionError {
    DetectionError {
        code: "group_observation_out_of_scope".to_owned(),
        message: "pair observation references a submission outside the prepared scope".to_owned(),
    }
}

fn evidence_unresolved() -> DetectionError {
    DetectionError {
        code: "group_evidence_unresolved".to_owned(),
        message: "evidence span does not resolve to an admitted snapshot file".to_owned(),
    }
}

fn evidence_view_unsupported() -> DetectionError {
    DetectionError {
        code: "group_evidence_view_unsupported".to_owned(),
        message: "evidence view is not supported by the pinned v1 grouping rules".to_owned(),
    }
}
