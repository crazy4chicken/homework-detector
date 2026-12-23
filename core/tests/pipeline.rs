//! Pipeline integration tests for the in-memory typed core handoff fixed by
//! the M0-L1 lead decision record (`core/decisions/M0-L1-lead-decisions.md`):
//! pure Rust domain outputs, no model substitute, and no persistence. The
//! versioned history fixtures below exercise `REQ-052` by keeping earlier
//! outputs intact while new threshold or calibration versions create
//! separately traceable runs.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{
    DEFAULT_FILE_ID, RUN_ASSIGNMENT, RUN_COHORT, input_with, manifest_for, memberships, param,
    seal, sha256_hex, submission, text_file,
};
use homework_core::coverage::{CoverageReason, PairCoverageObservation, PairStatus, ReasonCount};
#[cfg(feature = "python")]
use homework_core::embedding::{
    ArtifactSpec, EmbeddedModel, EncoderSpec, cosine_similarity, encode_prepared_submission,
};
use homework_core::evidence::{RawSpan, Side, validate_evidence_batch};
#[cfg(feature = "python")]
use homework_core::lexical::PreparedSubmission;
#[cfg(feature = "python")]
use homework_core::model::ModelBoundary;
#[cfg(feature = "python")]
use homework_core::pipeline::run_pipeline_with_embedded_encoder;
use homework_core::pipeline::{
    PairHandoff, PipelineOptions, PipelineOutput, compare_pipeline_outputs, run_pipeline,
};
use homework_core::policy::{
    ApplicabilityRange, ArtifactProvenance, CALIBRATION_ARTIFACT_SCHEMA, CalibrationArtifact,
    CalibrationInput, CalibrationSupportRecord, MissingSignal, PlattParameters,
    ScorerFeatureCompatibility, ThresholdBand, ThresholdPolicyArtifact, ThresholdPolicyInput,
};
use homework_core::replay::{
    LoadedArtifact, LoadedArtifactRole, ReplayComparison, ReplayMismatchClass,
};
use homework_core::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, CollaborationGroup, ComparisonMode,
    MediaType, PairRecord, PreparedRun, RawFile, RunArtifact, RunManifest, SharedSource,
    SnapshotSubmission, Submission, VersionRef, VersionedComponent,
};

fn source(registry_id: &str, provenance: &str, files: &[(&str, &str)]) -> SharedSource {
    SharedSource {
        registry_id: registry_id.to_owned(),
        provenance: provenance.to_owned(),
        cohort_id: RUN_COHORT.to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        files: files
            .iter()
            .map(|(file_id, body)| text_file(file_id, body.as_bytes()))
            .collect(),
    }
}

fn collaboration(id: &str, members: &[&str]) -> CollaborationGroup {
    CollaborationGroup {
        collaboration_id: id.to_owned(),
        submission_ids: members.iter().map(|member| (*member).to_owned()).collect(),
    }
}

fn mismatched_file(file_id: &str, content: &[u8]) -> RawFile {
    let mut file = text_file(file_id, content);
    file.content_sha256 = "0".repeat(64);
    file
}

fn invalid_base64_file(file_id: &str) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: "bad.txt".to_owned(),
        media_type: MediaType::Text,
        content_base64: "!!!".to_owned(),
        content_sha256: "0".repeat(64),
    }
}

fn candidate_policy(
    signals: &[CandidateSignal],
    budget_pair_ceiling: Option<u64>,
    approximate: bool,
) -> CandidatePolicy {
    CandidatePolicy {
        signals: signals.to_vec(),
        budget_pair_ceiling,
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: approximate.then(|| CandidateIndexSpec {
            version: "approx-index-1".to_owned(),
            parameters: vec![param("nprobe", "8")],
        }),
    }
}

fn prepare_run(manifest: RunManifest, submissions: Vec<Submission>) -> (PreparedRun, RunManifest) {
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|item| (item.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(submissions, cohorts, manifest));
    let manifest = run.manifest.clone();
    let prepared = run.prepare().expect("pipeline test run should prepare");
    (prepared, manifest)
}

fn prepare_submissions(
    submissions: Vec<Submission>,
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    configure(&mut manifest);
    prepare_run(manifest, submissions)
}

fn prepare_files(
    files: &[(&str, &str)],
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    let submissions = files
        .iter()
        .map(|(id, body)| submission(id, vec![text_file(DEFAULT_FILE_ID, body.as_bytes())]))
        .collect();
    prepare_submissions(submissions, configure)
}

fn submission_by_id<'a>(run: &'a PreparedRun, id: &str) -> &'a SnapshotSubmission {
    run.submissions()
        .iter()
        .find(|item| item.submission_id() == id)
        .unwrap_or_else(|| panic!("submission {id} exists in prepared run"))
}

fn pair_between<'a>(artifact: &'a RunArtifact, left_id: &str, right_id: &str) -> &'a PairRecord {
    let (left, right) = if left_id <= right_id {
        (left_id, right_id)
    } else {
        (right_id, left_id)
    };
    artifact
        .pairs
        .iter()
        .find(|pair| pair.left_submission_id == left && pair.right_submission_id == right)
        .unwrap_or_else(|| panic!("pair {left}-{right} exists in artifact"))
}

fn verify_raw_span(submission: &SnapshotSubmission, span: &RawSpan) {
    let file = submission
        .files()
        .iter()
        .find(|file| file.file_id() == span.file_id && file.content_sha256() == span.content_sha256)
        .expect("span resolves by file id and verified content hash");
    let bytes = file.text().as_bytes();
    let start = span.start_byte as usize;
    let end = span.end_byte as usize;
    assert!(start < end, "span must be non-empty");
    assert!(end <= bytes.len(), "span end must be within raw bytes");
    assert_eq!(
        span.excerpt_byte_length as usize,
        end - start,
        "excerpt byte length must match raw span length"
    );
    assert_eq!(
        span.excerpt_sha256,
        sha256_hex(&bytes[start..end]),
        "excerpt hash must match raw bytes"
    );
}

fn assert_evidence_verified(run: &PreparedRun, record: &PairRecord) {
    if record.status == PairStatus::NotEvaluated {
        assert!(
            record.evidence.is_empty(),
            "not_evaluated pairs must not emit evidence"
        );
        return;
    }
    let left = submission_by_id(run, &record.left_submission_id);
    let right = submission_by_id(run, &record.right_submission_id);
    let batch = validate_evidence_batch(&record.pair_id, left, right, record.evidence.clone());
    assert!(
        batch.rejected.is_empty(),
        "emitted evidence must pass source-bound validation: {:?}",
        batch.rejected
    );
    assert_eq!(batch.accepted, record.evidence);
    assert!(batch.validations.iter().all(|validation| validation.valid));
    for evidence in &record.evidence {
        assert_eq!(evidence.left.side, Side::Left);
        assert_eq!(evidence.right.side, Side::Right);
        assert_eq!(evidence.left.view.view_id, "nfkc-casefold-whitespace");
        assert_eq!(evidence.left.view.view_version, "v1");
        assert_eq!(evidence.right.view.view_id, "nfkc-casefold-whitespace");
        assert_eq!(evidence.right.view.view_version, "v1");
        verify_raw_span(left, &evidence.left);
        verify_raw_span(right, &evidence.right);
    }
}

fn assert_ledger_consistent(run: &PreparedRun, artifact: &RunArtifact) {
    let observations: Vec<PairCoverageObservation> = artifact
        .pairs
        .iter()
        .map(|pair| {
            PairCoverageObservation::new(
                pair.pair_id.clone(),
                pair.status,
                pair.reason_codes.clone(),
            )
        })
        .collect();
    let coverage = &artifact.coverage;
    coverage
        .reconcile(run, run.candidate_policy(), &observations, None)
        .expect("coverage ledger must reconcile against run and pair records");

    assert_eq!(coverage.scope, *run.scope());
    assert_eq!(coverage.mode, *run.mode());
    assert_eq!(coverage.eligible_pairs as usize, artifact.pairs.len());
    assert_eq!(
        coverage.evaluated_pairs,
        artifact
            .pairs
            .iter()
            .filter(|pair| { matches!(pair.status, PairStatus::Evaluated | PairStatus::Partial) })
            .count() as u64
    );
    assert_eq!(
        coverage.partial_pairs,
        artifact
            .pairs
            .iter()
            .filter(|pair| pair.status == PairStatus::Partial)
            .count() as u64
    );
    assert_eq!(
        coverage.not_evaluated_pairs,
        artifact
            .pairs
            .iter()
            .filter(|pair| pair.status == PairStatus::NotEvaluated)
            .count() as u64
    );
    assert_eq!(
        coverage.eligible_pairs,
        coverage.evaluated_pairs + coverage.not_evaluated_pairs
    );
    let reason_sum: u64 = coverage
        .not_evaluated_by_reason
        .iter()
        .map(|entry| entry.count)
        .sum();
    assert_eq!(reason_sum, coverage.not_evaluated_pairs);
}

fn assert_artifact_structure(run: &PreparedRun, artifact: &RunArtifact) {
    assert_eq!(
        artifact.manifest.versions.input_snapshot_sha256,
        run.versions().input_snapshot_sha256
    );
    assert_eq!(artifact.exclusions.as_slice(), run.exclusions());
    for window in artifact.pairs.windows(2) {
        assert!(
            window[0].pair_id < window[1].pair_id,
            "pair records must be ordered by ascending canonical pair id"
        );
    }

    let mut evaluated_ranks = Vec::new();
    for record in &artifact.pairs {
        assert_eq!(record.scope, *run.scope());
        assert_eq!(record.mode, *run.mode());
        assert!(record.left_submission_id < record.right_submission_id);
        assert_evidence_verified(run, record);
        match record.status {
            PairStatus::Evaluated => {
                assert_eq!(record.tie_breaker, record.pair_id);
                assert!(record.reason_codes.is_empty());
                assert!(record.raw_similarity.is_some());
                let rank = record.rank.expect("evaluated pair has a rank");
                evaluated_ranks.push(rank);
            }
            PairStatus::Partial => {
                assert_eq!(record.tie_breaker, record.pair_id);
                assert!(!record.reason_codes.is_empty());
                assert!(record.raw_similarity.is_some());
                let rank = record.rank.expect("partial pair has a rank");
                evaluated_ranks.push(rank);
            }
            PairStatus::NotEvaluated => {
                assert_eq!(record.reason_codes.len(), 1);
                assert!(record.rank.is_none());
                assert!(record.raw_similarity.is_none());
                assert!(record.risk.is_none());
                assert!(record.evidence.is_empty());
                assert!(record.explanations.is_empty());
            }
        }
    }
    evaluated_ranks.sort_unstable();
    let expected: Vec<u64> = (1..=evaluated_ranks.len() as u64).collect();
    assert_eq!(
        evaluated_ranks, expected,
        "evaluated and partial pairs receive unique ranks 1..N"
    );

    let pair_ids: BTreeSet<&str> = artifact
        .pairs
        .iter()
        .map(|record| record.pair_id.as_str())
        .collect();
    for window in artifact.groups.windows(2) {
        assert!(window[0].group_id < window[1].group_id);
    }
    for group in &artifact.groups {
        assert_eq!(group.scope, *run.scope());
        assert_eq!(group.mode, *run.mode());
        assert_eq!(
            group.threshold_policy_version,
            run.versions().threshold_policy_version
        );
        for pair_id in &group.evaluated_pair_ids {
            assert!(pair_ids.contains(pair_id.as_str()));
            let record = artifact
                .pairs
                .iter()
                .find(|record| &record.pair_id == pair_id)
                .expect("group edge exists as pair record");
            assert!(
                matches!(record.status, PairStatus::Evaluated | PairStatus::Partial),
                "group edges must be evaluated or partial pairs"
            );
        }
    }
    assert_eq!(
        artifact.audit_log.first().map(|entry| entry.action),
        Some(homework_core::AuditAction::RunCreated)
    );
    assert_eq!(
        artifact.audit_log.last().map(|entry| entry.action),
        Some(homework_core::AuditAction::DetectionCompleted)
    );
    assert!(artifact.audit_log.iter().all(|entry| {
        entry.actor_id == "core-pipeline" && entry.recorded_at == "1970-01-01T00:00:00Z"
    }));
    assert_ledger_consistent(run, artifact);
}

const SHARED_PASSAGE: &str =
    "copernicus galileo kepler newton faraday maxwell curie bohr dirac planck";

fn filler(alphabet: &str, length: usize) -> String {
    alphabet.chars().cycle().take(length).collect()
}

fn a_body() -> String {
    format!(
        "{}{}{}",
        filler("0123456789", 140),
        SHARED_PASSAGE,
        filler("0123456789", 140)
    )
}

fn b_body() -> String {
    format!(
        "{}{}{}",
        filler("!@#$%^&*()-_=+[]{};:,.<>?", 140),
        SHARED_PASSAGE,
        filler("!@#$%^&*()-_=+[]{};:,.<>?", 140)
    )
}

fn c_body() -> String {
    format!("{}{}{}", filler("|", 140), SHARED_PASSAGE, filler("|", 140))
}

fn unrelated_body() -> String {
    filler("~", 160)
}

fn run_lexical(prepared: &PreparedRun, manifest: &RunManifest) -> PipelineOutput {
    run_pipeline(prepared, PipelineOptions::lexical_only(manifest))
        .expect("lexical-only pipeline should succeed")
}

fn submission_with_author(id: &str, body: &str, author_key: Option<&str>) -> Submission {
    let mut item = submission(id, vec![text_file(DEFAULT_FILE_ID, body.as_bytes())]);
    item.author_key = author_key.map(str::to_owned);
    item
}

fn pair_handoff<'a>(output: &'a PipelineOutput, pair_id: &str) -> &'a PairHandoff {
    output
        .handoff
        .pair_handoffs
        .iter()
        .find(|handoff| handoff.pair_id == pair_id)
        .unwrap_or_else(|| panic!("handoff for pair {pair_id} exists"))
}

fn assert_no_score_claim(output: &PipelineOutput) {
    assert_eq!(output.handoff.pairs, output.artifact.pairs);
    assert_eq!(
        output.handoff.pair_handoffs.len(),
        output.artifact.pairs.len()
    );
    for (record, handoff) in output
        .artifact
        .pairs
        .iter()
        .zip(&output.handoff.pair_handoffs)
    {
        assert_eq!(record.pair_id, handoff.pair_id);
        assert!(
            handoff.raw_score.is_none(),
            "pair {} must not claim a raw score",
            record.pair_id
        );
        assert!(
            record.risk.is_none(),
            "pair {} must not claim a risk estimate",
            record.pair_id
        );
        if record.status == PairStatus::NotEvaluated {
            assert!(
                handoff
                    .feature_observations
                    .bilateral_min_coverage
                    .is_none()
            );
            assert!(handoff.feature_observations.max_char5_jaccard.is_none());
            assert!(handoff.feature_observations.max_cosine.is_none());
            assert!(handoff.feature_observations.robust_cohort_anomaly.is_none());
            assert!(handoff.feature_evaluation.features.is_none());
        }
    }
}

fn assert_lexical_no_score_claim(output: &PipelineOutput) {
    assert_no_score_claim(output);
    for (record, handoff) in output
        .artifact
        .pairs
        .iter()
        .zip(&output.handoff.pair_handoffs)
    {
        if matches!(record.status, PairStatus::Evaluated | PairStatus::Partial) {
            assert!(
                handoff
                    .feature_observations
                    .bilateral_min_coverage
                    .is_some()
            );
            assert!(handoff.feature_observations.max_char5_jaccard.is_some());
            assert!(handoff.feature_observations.max_cosine.is_none());
            assert!(handoff.feature_evaluation.features.is_none());
            assert!(
                handoff
                    .feature_evaluation
                    .missing_required
                    .contains(&MissingSignal::MaxCosine)
            );
        }
    }
}

#[test]
fn lexical_exhaustive_run_reports_partial_excluded_and_verified_evidence() {
    let a = a_body();
    let b = b_body();
    let submissions = vec![
        submission(
            "a",
            vec![
                text_file(DEFAULT_FILE_ID, a.as_bytes()),
                mismatched_file("bad", b"corrupt digest"),
            ],
        ),
        submission("b", vec![text_file(DEFAULT_FILE_ID, b.as_bytes())]),
        submission("c", vec![text_file(DEFAULT_FILE_ID, b.as_bytes())]),
        submission(
            "d",
            vec![mismatched_file("bad", b"broken submission content")],
        ),
        submission("e", Vec::new()),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        assert_eq!(manifest.mode, ComparisonMode::Exhaustive);
        assert!(manifest.candidate_policy.is_none());
    });
    let output = run_lexical(&prepared, &manifest);
    let artifact = &output.artifact;
    assert_artifact_structure(&prepared, artifact);
    assert_lexical_no_score_claim(&output);
    assert_eq!(
        output.provenance.input_snapshot_sha256,
        prepared.versions().input_snapshot_sha256
    );
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("lexical runs carry verified replay provenance");
    assert!(replay.artifacts.is_empty());
    assert!(output.replay_run_input(&prepared).is_some());
    assert_eq!(
        output
            .handoff
            .exhaustive_reference_pair_ids
            .as_ref()
            .map(Vec::len),
        Some(10)
    );

    let ab = pair_between(artifact, "a", "b");
    assert_eq!(ab.status, PairStatus::Partial);
    assert_eq!(ab.reason_codes, vec![CoverageReason::InvalidContent]);
    assert!(ab.rank.is_some());
    let similarity = ab
        .raw_similarity
        .as_ref()
        .expect("partial pair has similarity");
    assert!(similarity.localized_match_strength > 0.0);
    assert!(!similarity.exact_match);
    assert!(!ab.evidence.is_empty());
    let top = &ab.evidence[0];
    let left_file = submission_by_id(&prepared, "a")
        .files()
        .iter()
        .find(|file| file.file_id() == top.left.file_id)
        .expect("left file exists");
    let right_file = submission_by_id(&prepared, "b")
        .files()
        .iter()
        .find(|file| file.file_id() == top.right.file_id)
        .expect("right file exists");
    assert_eq!(
        &left_file.text().as_bytes()[top.left.start_byte as usize..top.left.end_byte as usize],
        SHARED_PASSAGE.as_bytes()
    );
    assert_eq!(
        &right_file.text().as_bytes()[top.right.start_byte as usize..top.right.end_byte as usize],
        SHARED_PASSAGE.as_bytes()
    );
    assert!(matches!(
        top.left.provenance,
        homework_core::evidence::SpanProvenance::Chunk(_)
    ));
    assert!(matches!(
        top.right.provenance,
        homework_core::evidence::SpanProvenance::Chunk(_)
    ));

    let ac = pair_between(artifact, "a", "c");
    assert_eq!(ac.status, PairStatus::Partial);
    assert_eq!(ac.reason_codes, vec![CoverageReason::InvalidContent]);

    let bc = pair_between(artifact, "b", "c");
    assert_eq!(bc.status, PairStatus::Evaluated);
    assert!(bc.reason_codes.is_empty());
    let bc_similarity = bc
        .raw_similarity
        .as_ref()
        .expect("evaluated pair has similarity");
    assert!(bc_similarity.exact_match);
    assert_eq!(bc_similarity.left_matched_coverage, Some(1.0));
    assert_eq!(bc_similarity.right_matched_coverage, Some(1.0));
    assert!(!bc.evidence.is_empty());
    assert!(bc.evidence.iter().all(|entry| matches!(
        entry.left.provenance,
        homework_core::evidence::SpanProvenance::RawFile(_)
    )));
    assert!(bc.evidence.iter().all(|entry| matches!(
        entry.right.provenance,
        homework_core::evidence::SpanProvenance::RawFile(_)
    )));
    assert_eq!(bc.evidence[0].left.start_byte, 0);
    assert_eq!(bc.evidence[0].left.end_byte as usize, b.len());
    assert_eq!(bc.evidence[0].right.start_byte, 0);
    assert_eq!(bc.evidence[0].right.end_byte as usize, b.len());

    let ad = pair_between(artifact, "a", "d");
    assert_eq!(ad.status, PairStatus::NotEvaluated);
    assert_eq!(ad.reason_codes, vec![CoverageReason::InvalidContent]);
    let de = pair_between(artifact, "d", "e");
    assert_eq!(de.status, PairStatus::NotEvaluated);
    assert_eq!(de.reason_codes, vec![CoverageReason::InvalidContent]);
    let ae = pair_between(artifact, "a", "e");
    assert_eq!(ae.status, PairStatus::NotEvaluated);
    assert_eq!(ae.reason_codes, vec![CoverageReason::InvalidContent]);
    let be = pair_between(artifact, "b", "e");
    assert_eq!(be.status, PairStatus::NotEvaluated);
    assert_eq!(be.reason_codes, vec![CoverageReason::Other]);

    let coverage = &artifact.coverage;
    assert_eq!(coverage.eligible_pairs, 10);
    assert_eq!(coverage.candidate_pairs, 10);
    assert_eq!(coverage.evaluated_pairs, 3);
    assert_eq!(coverage.partial_pairs, 2);
    assert_eq!(coverage.not_evaluated_pairs, 7);
    assert_eq!(
        coverage.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::InvalidContent,
                count: 5,
            },
            ReasonCount {
                reason: CoverageReason::Other,
                count: 2,
            },
        ]
    );
    assert!(!coverage.complete);
    assert!(coverage.approximation.is_none());
    assert_eq!(
        coverage.recall,
        homework_core::coverage::CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        }
    );

    for record in &artifact.pairs {
        if matches!(record.status, PairStatus::Evaluated | PairStatus::Partial) {
            let relative = record
                .cohort_relative
                .as_ref()
                .expect("evaluated pair carries cohort-relative baseline metadata");
            assert!(relative.percentile.is_none());
            assert!(relative.anomaly_score.is_none());
            assert_eq!(
                relative.baseline.kind,
                homework_core::risk::BaselineKind::PooledPrior
            );
            assert!(relative.baseline.small_cohort_caveat);
        }
    }
}

#[test]
fn candidate_partial_copy_is_evaluated_and_unrelated_or_invalid_pairs_are_not() {
    let a = a_body();
    let b = b_body();
    let c = c_body();
    let d = unrelated_body();
    let submissions = vec![
        submission(
            "a",
            vec![
                text_file(DEFAULT_FILE_ID, a.as_bytes()),
                mismatched_file("bad", b"excluded file for candidate run"),
            ],
        ),
        submission("b", vec![text_file(DEFAULT_FILE_ID, b.as_bytes())]),
        submission("c", vec![text_file(DEFAULT_FILE_ID, c.as_bytes())]),
        submission("d", vec![text_file(DEFAULT_FILE_ID, d.as_bytes())]),
        submission("e", vec![invalid_base64_file("bad")]),
        submission("f", Vec::new()),
    ];
    let policy = candidate_policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.mode = ComparisonMode::Candidate;
        manifest.candidate_policy = Some(policy.clone());
        manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
        manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    });
    let output = run_lexical(&prepared, &manifest);
    let artifact = &output.artifact;
    assert_artifact_structure(&prepared, artifact);
    assert_lexical_no_score_claim(&output);
    assert!(output.handoff.exhaustive_reference_pair_ids.is_none());

    let ab = pair_between(artifact, "a", "b");
    assert_eq!(ab.status, PairStatus::Partial);
    assert_eq!(ab.reason_codes, vec![CoverageReason::InvalidContent]);
    assert!(ab.rank.is_some());
    assert!(!ab.evidence.is_empty());
    let ac = pair_between(artifact, "a", "c");
    assert_eq!(ac.status, PairStatus::Partial);
    assert_eq!(ac.reason_codes, vec![CoverageReason::InvalidContent]);
    let bc = pair_between(artifact, "b", "c");
    assert_eq!(bc.status, PairStatus::Evaluated);
    assert!(bc.rank.is_some());
    assert!(!bc.evidence.is_empty());

    for record in [ab, ac, bc] {
        let similarity = record.raw_similarity.as_ref().expect("similarity present");
        assert!(similarity.localized_match_strength > 0.0);
        let top = &record.evidence[0];
        let left_sub = submission_by_id(&prepared, &record.left_submission_id);
        let right_sub = submission_by_id(&prepared, &record.right_submission_id);
        let left_file = left_sub
            .files()
            .iter()
            .find(|file| {
                file.file_id() == top.left.file_id
                    && file.content_sha256() == top.left.content_sha256
            })
            .expect("left file resolves");
        let right_file = right_sub
            .files()
            .iter()
            .find(|file| {
                file.file_id() == top.right.file_id
                    && file.content_sha256() == top.right.content_sha256
            })
            .expect("right file resolves");
        assert_eq!(
            &left_file.text().as_bytes()[top.left.start_byte as usize..top.left.end_byte as usize],
            SHARED_PASSAGE.as_bytes()
        );
        assert_eq!(
            &right_file.text().as_bytes()
                [top.right.start_byte as usize..top.right.end_byte as usize],
            SHARED_PASSAGE.as_bytes()
        );
    }

    let ad = pair_between(artifact, "a", "d");
    assert_eq!(ad.status, PairStatus::NotEvaluated);
    assert_eq!(ad.reason_codes, vec![CoverageReason::Blocking]);
    let bd = pair_between(artifact, "b", "d");
    assert_eq!(bd.reason_codes, vec![CoverageReason::Blocking]);
    let cd = pair_between(artifact, "c", "d");
    assert_eq!(cd.reason_codes, vec![CoverageReason::Blocking]);
    let ef = pair_between(artifact, "e", "f");
    assert_eq!(ef.status, PairStatus::NotEvaluated);
    assert_eq!(ef.reason_codes, vec![CoverageReason::InvalidContent]);
    let af = pair_between(artifact, "a", "f");
    assert_eq!(af.status, PairStatus::NotEvaluated);
    assert_eq!(af.reason_codes, vec![CoverageReason::InvalidContent]);
    let bf = pair_between(artifact, "b", "f");
    assert_eq!(bf.status, PairStatus::NotEvaluated);
    assert_eq!(bf.reason_codes, vec![CoverageReason::Other]);

    let coverage = &artifact.coverage;
    assert_eq!(coverage.mode, ComparisonMode::Candidate);
    assert_eq!(coverage.eligible_pairs, 15);
    assert_eq!(coverage.candidate_pairs, 3);
    assert_eq!(coverage.evaluated_pairs, 3);
    assert_eq!(coverage.partial_pairs, 2);
    assert_eq!(coverage.not_evaluated_pairs, 12);
    assert_eq!(
        coverage.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::Blocking,
                count: 3,
            },
            ReasonCount {
                reason: CoverageReason::InvalidContent,
                count: 6,
            },
            ReasonCount {
                reason: CoverageReason::Other,
                count: 3,
            },
        ]
    );
    assert!(!coverage.complete);
    assert!(
        coverage.approximation.is_none(),
        "exact candidate execution must not report approximation metadata"
    );
    match &coverage.recall {
        homework_core::coverage::CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            assert_eq!(method_version, "candidate-nomination-v1");
            assert!(blind_spots.iter().any(|spot| spot == "non-nominated pairs"));
            assert!(
                blind_spots
                    .iter()
                    .any(|spot| spot == "budget-dropped pairs")
            );
            assert_eq!(blind_spots.len(), 2);
        }
        other => panic!("candidate recall must be unknown: {other:?}"),
    }
}

#[test]
fn candidate_approximate_index_is_rejected_on_exact_path() {
    let submissions = vec![
        submission("a", vec![text_file(DEFAULT_FILE_ID, a_body().as_bytes())]),
        submission("b", vec![text_file(DEFAULT_FILE_ID, b_body().as_bytes())]),
    ];
    let policy = candidate_policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        true,
    );
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.mode = ComparisonMode::Candidate;
        manifest.candidate_policy = Some(policy.clone());
        manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
        manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    });
    let error = run_pipeline(&prepared, PipelineOptions::lexical_only(&manifest))
        .expect_err("declared approximate index must be rejected on the exact candidate path");
    assert_eq!(error.code, "unsupported_approximation");
    assert_eq!(
        error.message,
        "approximate candidate indexes are not supported on the exact candidate path"
    );
}

#[test]
fn candidate_budget_keeps_mandatory_exact_pair_and_drops_nominated_tie_groups() {
    let a = a_body();
    let c = c_body();
    let d = unrelated_body();
    let submissions = vec![
        submission(
            "a",
            vec![
                text_file(DEFAULT_FILE_ID, a.as_bytes()),
                mismatched_file("bad", b"bad digest"),
            ],
        ),
        submission("b", vec![text_file(DEFAULT_FILE_ID, a.as_bytes())]),
        submission("c", vec![text_file(DEFAULT_FILE_ID, c.as_bytes())]),
        submission("d", vec![text_file(DEFAULT_FILE_ID, d.as_bytes())]),
        submission("e", vec![invalid_base64_file("bad")]),
        submission("f", Vec::new()),
    ];
    let policy = candidate_policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        Some(1),
        false,
    );
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.mode = ComparisonMode::Candidate;
        manifest.candidate_policy = Some(policy.clone());
        manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
        manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    });
    let output = run_lexical(&prepared, &manifest);
    let artifact = &output.artifact;
    assert_artifact_structure(&prepared, artifact);
    assert_lexical_no_score_claim(&output);

    let ab = pair_between(artifact, "a", "b");
    assert_eq!(ab.status, PairStatus::Partial);
    assert_eq!(ab.reason_codes, vec![CoverageReason::InvalidContent]);
    let similarity = ab.raw_similarity.as_ref().expect("similarity present");
    assert!(similarity.exact_match);
    assert_eq!(similarity.left_matched_coverage, Some(1.0));
    assert!(ab.evidence.iter().all(|entry| matches!(
        entry.left.provenance,
        homework_core::evidence::SpanProvenance::RawFile(_)
    )));

    let ac = pair_between(artifact, "a", "c");
    assert_eq!(ac.status, PairStatus::NotEvaluated);
    assert_eq!(ac.reason_codes, vec![CoverageReason::Budget]);
    let bc = pair_between(artifact, "b", "c");
    assert_eq!(bc.status, PairStatus::NotEvaluated);
    assert_eq!(bc.reason_codes, vec![CoverageReason::Budget]);
    let bd = pair_between(artifact, "b", "d");
    assert_eq!(bd.reason_codes, vec![CoverageReason::Blocking]);
    let bf = pair_between(artifact, "b", "f");
    assert_eq!(bf.reason_codes, vec![CoverageReason::Other]);

    let coverage = &artifact.coverage;
    assert_eq!(coverage.eligible_pairs, 15);
    assert_eq!(coverage.candidate_pairs, 3);
    assert_eq!(coverage.evaluated_pairs, 1);
    assert_eq!(coverage.partial_pairs, 1);
    assert_eq!(coverage.not_evaluated_pairs, 14);
    assert_eq!(
        coverage.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::Blocking,
                count: 3,
            },
            ReasonCount {
                reason: CoverageReason::Budget,
                count: 2,
            },
            ReasonCount {
                reason: CoverageReason::InvalidContent,
                count: 6,
            },
            ReasonCount {
                reason: CoverageReason::Other,
                count: 3,
            },
        ]
    );
    assert!(coverage.approximation.is_none());
    match &coverage.recall {
        homework_core::coverage::CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            assert_eq!(method_version, "candidate-nomination-v1");
            assert!(blind_spots.iter().any(|spot| spot == "non-nominated pairs"));
            assert!(
                blind_spots
                    .iter()
                    .any(|spot| spot == "budget-dropped pairs")
            );
            assert_eq!(blind_spots.len(), 2);
        }
        other => panic!("candidate recall must be unknown: {other:?}"),
    }
}

#[test]
fn grouping_emits_shared_source_groups_and_full_explanations() {
    let starter = SHARED_PASSAGE;
    let unrelated = unrelated_body();
    let submissions = vec![
        submission(
            "a",
            vec![
                text_file(DEFAULT_FILE_ID, starter.as_bytes()),
                mismatched_file("bad", b"bad digest"),
            ],
        ),
        submission("b", vec![text_file(DEFAULT_FILE_ID, starter.as_bytes())]),
        submission("c", vec![text_file(DEFAULT_FILE_ID, starter.as_bytes())]),
        submission("d", vec![text_file(DEFAULT_FILE_ID, unrelated.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.shared_sources = vec![source("starter", "template", &[("s1", starter)])];
    });
    let output = run_lexical(&prepared, &manifest);
    let artifact = &output.artifact;
    assert_artifact_structure(&prepared, artifact);
    assert_lexical_no_score_claim(&output);

    assert_eq!(artifact.groups.len(), 1);
    let group = &artifact.groups[0];
    assert_eq!(group.submission_ids, vec!["a", "b", "c"]);
    assert!(group.common_source_warning);
    let mut expected_edges = vec![
        pair_between(artifact, "a", "b").pair_id.clone(),
        pair_between(artifact, "a", "c").pair_id.clone(),
        pair_between(artifact, "b", "c").pair_id.clone(),
    ];
    expected_edges.sort();
    assert_eq!(group.evaluated_pair_ids, expected_edges);
    assert_eq!(
        group.explanation_summary.as_deref(),
        Some(
            "group-summary-v1 submissions=3 strong_edges=3 evaluated_pairs=3 \
             shared_source_registry_ids=[starter]"
        )
    );

    let ab = pair_between(artifact, "a", "b");
    assert_eq!(ab.status, PairStatus::Partial);
    assert_eq!(
        ab.explanation_status,
        homework_core::risk::ExplanationStatus::FullyExplained
    );
    let shared_explanation = ab
        .explanations
        .iter()
        .find(|entry| entry.kind == homework_core::risk::ExplanationKind::SharedSource)
        .expect("shared source explanation present");
    assert_eq!(shared_explanation.registry_id.as_deref(), Some("starter"));
    assert!(shared_explanation.summary.contains("starter"));
    let boilerplate = ab
        .explanations
        .iter()
        .find(|entry| entry.kind == homework_core::risk::ExplanationKind::CommonBoilerplate)
        .expect("template boilerplate explanation present");
    assert!(boilerplate.registry_id.is_none());
    assert!(boilerplate.collaboration_id.is_none());
    let evidence_ids: Vec<&str> = ab
        .evidence
        .iter()
        .map(|entry| entry.evidence_id.as_str())
        .collect();
    for explanation in &ab.explanations {
        assert_eq!(explanation.confidence, 1.0);
        let explained_ids: Vec<&str> = explanation
            .evidence_ids
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(explained_ids, evidence_ids);
    }
    for evidence in &ab.evidence {
        assert!(evidence.annotations.iter().any(|annotation| matches!(
            annotation,
            homework_core::evidence::EvidenceAnnotation::SharedSource { registry_id }
                if registry_id.as_str() == "starter"
        )));
        assert!(evidence.annotations.iter().any(|annotation| matches!(
            annotation,
            homework_core::evidence::EvidenceAnnotation::Boilerplate
        )));
    }

    let bc = pair_between(artifact, "b", "c");
    assert_eq!(bc.status, PairStatus::Evaluated);
    assert_eq!(
        bc.explanation_status,
        homework_core::risk::ExplanationStatus::FullyExplained
    );
    let handoff = pair_handoff(&output, &ab.pair_id);
    assert!(
        handoff
            .feature_observations
            .bilateral_min_coverage
            .is_some()
    );
    assert!(handoff.feature_observations.max_char5_jaccard.is_some());
    assert!(handoff.raw_score.is_none());
    assert!(handoff.feature_evaluation.features.is_none());

    let ad = pair_between(artifact, "a", "d");
    assert_eq!(ad.status, PairStatus::Partial);
    assert_eq!(
        ad.explanation_status,
        homework_core::risk::ExplanationStatus::Unexplained
    );
    assert!(ad.explanations.is_empty());
}

fn replay_fixture(reversed: bool) -> (PreparedRun, RunManifest) {
    replay_fixture_with(reversed, |_| {})
}

fn replay_fixture_with(
    reversed: bool,
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, RunManifest) {
    let a = a_body();
    let b = b_body();
    let c = c_body();
    let d = unrelated_body();
    let mut submissions = vec![
        submission(
            "a",
            vec![
                text_file("f1", a.as_bytes()),
                text_file("f2", b"additional alpha record"),
                mismatched_file("bad", b"bad digest"),
            ],
        ),
        submission(
            "b",
            vec![
                text_file("f1", b.as_bytes()),
                text_file("f2", b"additional beta record"),
            ],
        ),
        submission("c", vec![text_file("f1", c.as_bytes())]),
        submission("d", vec![text_file("f1", d.as_bytes())]),
    ];
    let mut manifest = manifest_for(&[RUN_COHORT]);
    manifest.shared_sources = vec![
        source("starter", "template", &[("s1", SHARED_PASSAGE)]),
        source(
            "library",
            "common_library",
            &[("s1", "library only reference material 12345")],
        ),
    ];
    manifest.collaboration_groups = vec![
        collaboration("lab", &["a", "c"]),
        collaboration("study", &["b", "d"]),
    ];
    configure(&mut manifest);
    if reversed {
        submissions.reverse();
        for item in &mut submissions {
            item.files.reverse();
        }
        manifest.shared_sources.reverse();
        manifest.collaboration_groups.reverse();
        for group in &mut manifest.collaboration_groups {
            group.submission_ids.reverse();
        }
    }
    prepare_run(manifest, submissions)
}

fn replay_artifacts(manifest: &RunManifest) -> Vec<LoadedArtifact> {
    vec![
        LoadedArtifact {
            role: LoadedArtifactRole::Scorer,
            artifact_id: "scorer-fixture".to_owned(),
            artifact_sha256: sha256_hex(b"scorer-fixture"),
            version: "scorer-1".to_owned(),
            preprocessing: None,
            pooling: None,
            device: None,
        },
        LoadedArtifact {
            role: LoadedArtifactRole::Encoder,
            artifact_id: manifest.versions.encoder_artifact_id.clone(),
            artifact_sha256: manifest.versions.encoder_artifact_sha256.clone(),
            version: "encoder-1".to_owned(),
            preprocessing: None,
            pooling: None,
            device: None,
        },
    ]
}

fn artifact_provenance(artifact_id: &str, version: &str, seed: &[u8]) -> ArtifactProvenance {
    ArtifactProvenance {
        artifact_id: artifact_id.to_owned(),
        version: version.to_owned(),
        artifact_sha256: sha256_hex(seed),
    }
}

fn calibration_artifact(version: &str) -> CalibrationArtifact {
    let mut strata_params = BTreeMap::new();
    strata_params.insert(
        "language=en".to_owned(),
        PlattParameters {
            slope: 2.0,
            intercept: -0.5,
        },
    );
    strata_params.insert(
        "modality=text".to_owned(),
        PlattParameters {
            slope: 1.0,
            intercept: 0.0,
        },
    );
    let mut applicability = BTreeMap::new();
    applicability.insert(
        "global".to_owned(),
        ApplicabilityRange {
            lower: -1.0,
            upper: 3.0,
        },
    );
    applicability.insert(
        "language=en".to_owned(),
        ApplicabilityRange {
            lower: 0.1,
            upper: 1.5,
        },
    );
    applicability.insert(
        "modality=text".to_owned(),
        ApplicabilityRange {
            lower: 0.0,
            upper: 2.0,
        },
    );
    CalibrationArtifact {
        schema: CALIBRATION_ARTIFACT_SCHEMA.to_owned(),
        artifact_id: format!("homework-model-platt-calibrator@{version}"),
        version: version.to_owned(),
        target: "copying_positive".to_owned(),
        reference_population: "synthetic pipeline history fixture".to_owned(),
        base_rate: 0.4,
        global_params: Some(PlattParameters {
            slope: 1.5,
            intercept: -0.2,
        }),
        strata_params,
        support_records: ["global", "language=en", "modality=text"]
            .into_iter()
            .map(|key| CalibrationSupportRecord {
                key: key.to_owned(),
                fit_positives: 25,
                fit_negatives: 25,
                fit_groups: 6,
                check_positives: 22,
                check_negatives: 22,
                check_groups: 5,
                supported: true,
                reason: None,
            })
            .collect(),
        stratum_names: vec!["language".to_owned(), "modality".to_owned()],
        applicability,
        min_positives: 20,
        min_negatives: 20,
        min_groups: 5,
        uncertainty_z: 1.96,
    }
}

fn calibration_provenance(artifact: &CalibrationArtifact) -> ArtifactProvenance {
    let seed = format!(
        "calibration-artifact:{}:{}",
        artifact.artifact_id, artifact.version
    );
    artifact_provenance(&artifact.artifact_id, &artifact.version, seed.as_bytes())
}

fn threshold_policy(version: &str) -> ThresholdPolicyArtifact {
    ThresholdPolicyArtifact {
        artifact_id: format!("threshold-policy@{version}"),
        version: version.to_owned(),
        bands: vec![
            ThresholdBand {
                label: "high".to_owned(),
                calibrated_risk_min: Some(0.8),
                uncalibrated_ordinal_min: Some(2.0),
            },
            ThresholdBand {
                label: "medium".to_owned(),
                calibrated_risk_min: Some(0.5),
                uncalibrated_ordinal_min: Some(1.0),
            },
            ThresholdBand {
                label: "low".to_owned(),
                calibrated_risk_min: Some(0.0),
                uncalibrated_ordinal_min: None,
            },
        ],
    }
}

fn threshold_provenance(policy: &ThresholdPolicyArtifact) -> ArtifactProvenance {
    let seed = format!(
        "threshold-policy:{}:{}",
        policy.artifact_id, policy.version
    );
    artifact_provenance(&policy.artifact_id, &policy.version, seed.as_bytes())
}

fn run_with_policy(
    prepared: &PreparedRun,
    manifest: &RunManifest,
    calibration: CalibrationInput<'_>,
    threshold_policy: ThresholdPolicyInput<'_>,
) -> PipelineOutput {
    run_pipeline(
        prepared,
        PipelineOptions::lexical_only(manifest)
            .with_calibration(calibration)
            .with_threshold_policy(threshold_policy),
    )
    .expect("lexical pipeline with versioned policy artifacts should succeed")
}

fn loaded_policy_artifact(
    role: LoadedArtifactRole,
    provenance: &ArtifactProvenance,
) -> LoadedArtifact {
    LoadedArtifact {
        role,
        artifact_id: provenance.artifact_id.clone(),
        artifact_sha256: provenance.artifact_sha256.clone(),
        version: provenance.version.clone(),
        preprocessing: None,
        pooling: None,
        device: None,
    }
}

fn assert_loaded_artifacts(output: &PipelineOutput, expected: &[LoadedArtifact]) {
    assert_eq!(output.loaded_artifacts.as_slice(), expected);
    assert_eq!(output.handoff.loaded_artifacts.as_slice(), expected);
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("pipeline output binds replay provenance");
    assert_eq!(replay.artifacts.as_slice(), expected);
}

fn assert_version_ref(
    output: &PipelineOutput,
    component: VersionedComponent,
    version: &str,
    artifact_id: Option<&str>,
    artifact_sha256: Option<&str>,
) {
    assert!(!output.artifact.pairs.is_empty());
    for record in &output.artifact.pairs {
        let references: Vec<&VersionRef> = record
            .versions
            .iter()
            .filter(|reference| reference.component == component)
            .collect();
        assert_eq!(
            references.len(),
            1,
            "pair {} must carry exactly one {component:?} version reference",
            record.pair_id
        );
        assert_eq!(references[0].version.as_str(), version);
        assert_eq!(references[0].artifact_id.as_deref(), artifact_id);
        assert_eq!(references[0].artifact_sha256.as_deref(), artifact_sha256);
    }
}

fn threshold_version_run(
    version: &str,
    policy: &ThresholdPolicyArtifact,
    provenance: &ArtifactProvenance,
) -> (PreparedRun, RunManifest, PipelineOutput) {
    let version = version.to_owned();
    let (prepared, manifest) = replay_fixture_with(false, move |manifest| {
        manifest.versions.threshold_policy_version = version;
    });
    let output = run_with_policy(
        &prepared,
        &manifest,
        CalibrationInput::Absent,
        ThresholdPolicyInput::Supplied {
            artifact: policy,
            provenance,
        },
    );
    (prepared, manifest, output)
}

fn calibration_version_run(
    version: &str,
    calibration: &CalibrationArtifact,
    calibration_prov: &ArtifactProvenance,
    threshold: &ThresholdPolicyArtifact,
    threshold_prov: &ArtifactProvenance,
) -> (PreparedRun, RunManifest, PipelineOutput) {
    let version = version.to_owned();
    let threshold_version = threshold.version.clone();
    let (prepared, manifest) = replay_fixture_with(false, move |manifest| {
        manifest.versions.calibration_version = Some(version);
        manifest.versions.threshold_policy_version = threshold_version;
    });
    let output = run_with_policy(
        &prepared,
        &manifest,
        CalibrationInput::Supplied {
            artifact: calibration,
            provenance: calibration_prov,
        },
        ThresholdPolicyInput::Supplied {
            artifact: threshold,
            provenance: threshold_prov,
        },
    );
    (prepared, manifest, output)
}

fn assert_replay_prerequisites_match(
    left_prepared: &PreparedRun,
    left_manifest: &RunManifest,
    left: &PipelineOutput,
    right_prepared: &PreparedRun,
    right_manifest: &RunManifest,
    right: &PipelineOutput,
) {
    let left_snapshot = left_prepared
        .verify_input_snapshot_sha256()
        .expect("left snapshot verifies");
    let right_snapshot = right_prepared
        .verify_input_snapshot_sha256()
        .expect("right snapshot verifies");
    assert_eq!(left_snapshot, right_snapshot);
    assert_eq!(left.provenance.input_snapshot_sha256, left_snapshot);
    assert_eq!(right.provenance.input_snapshot_sha256, right_snapshot);
    assert_eq!(&left.artifact.manifest, left_manifest);
    assert_eq!(&right.artifact.manifest, right_manifest);
    assert_eq!(left_manifest, right_manifest);
    assert_eq!(
        left.provenance.analysis_context,
        right.provenance.analysis_context
    );
    assert_eq!(
        left.provenance.analysis_context,
        left.handoff.analysis_context
    );
    assert_eq!(
        right.provenance.analysis_context,
        right.handoff.analysis_context
    );
    assert_eq!(
        left.artifact.manifest.versions,
        right.artifact.manifest.versions
    );
    assert_eq!(left.loaded_artifacts, right.loaded_artifacts);
    assert_eq!(left.handoff.loaded_artifacts, left.loaded_artifacts);
    assert_eq!(right.handoff.loaded_artifacts, right.loaded_artifacts);
    let left_replay = left
        .provenance
        .replay_provenance
        .as_ref()
        .expect("left replay provenance");
    let right_replay = right
        .provenance
        .replay_provenance
        .as_ref()
        .expect("right replay provenance");
    assert_eq!(left_replay.artifacts, left.loaded_artifacts);
    assert_eq!(right_replay.artifacts, right.loaded_artifacts);
    assert_eq!(
        left_replay.replay_provenance_sha256,
        right_replay.replay_provenance_sha256
    );
}

fn assert_replay_gate_rejects(
    left_prepared: &PreparedRun,
    left: &PipelineOutput,
    right_prepared: &PreparedRun,
    right: &PipelineOutput,
) {
    let left_snapshot = left_prepared
        .verify_input_snapshot_sha256()
        .expect("left snapshot verifies");
    let right_snapshot = right_prepared
        .verify_input_snapshot_sha256()
        .expect("right snapshot verifies");
    assert_eq!(
        left_snapshot, right_snapshot,
        "gate rejection must not be caused by a snapshot difference"
    );
    assert_ne!(
        left.provenance.analysis_context,
        right.provenance.analysis_context
    );
    assert_ne!(
        left.artifact.manifest.versions,
        right.artifact.manifest.versions
    );
    assert_ne!(left.loaded_artifacts, right.loaded_artifacts);
    let error = compare_pipeline_outputs(left_prepared, left, right_prepared, right)
        .expect_err("different versioned runs must not compare as the same replay");
    assert_eq!(error.code, "replay_provenance_mismatch");
}

#[test]
fn replay_matches_across_submission_file_and_manifest_order_permutations() {
    let (prepared_a, manifest_a) = replay_fixture(false);
    let (prepared_b, manifest_b) = replay_fixture(true);
    assert_ne!(
        manifest_a.collaboration_groups,
        manifest_b.collaboration_groups
    );
    assert_ne!(manifest_a.shared_sources, manifest_b.shared_sources);

    let output_a = run_lexical(&prepared_a, &manifest_a);
    let output_b = run_lexical(&prepared_b, &manifest_b);
    assert_artifact_structure(&prepared_a, &output_a.artifact);
    assert_artifact_structure(&prepared_b, &output_b.artifact);
    assert_lexical_no_score_claim(&output_a);
    assert_lexical_no_score_claim(&output_b);

    assert_eq!(
        output_a.provenance.input_snapshot_sha256,
        output_b.provenance.input_snapshot_sha256
    );
    assert_eq!(
        output_a.provenance.input_snapshot_sha256,
        prepared_a.versions().input_snapshot_sha256
    );
    let replay_a = output_a
        .provenance
        .replay_provenance
        .as_ref()
        .expect("lexical provenance includes replay provenance");
    let replay_b = output_b
        .provenance
        .replay_provenance
        .as_ref()
        .expect("lexical provenance includes replay provenance");
    assert!(replay_a.artifacts.is_empty());
    assert!(replay_b.artifacts.is_empty());
    assert!(replay_a.runtime.is_none());
    assert!(replay_b.runtime.is_none());
    assert!(output_a.loaded_artifacts.is_empty());
    assert!(output_a.handoff.loaded_artifacts.is_empty());
    assert_eq!(
        replay_a.replay_provenance_sha256,
        replay_b.replay_provenance_sha256
    );
    assert_eq!(output_a.handoff.replay_provenance.as_ref(), Some(replay_a));
    assert!(output_a.replay_run_input(&prepared_a).is_some());
    assert!(output_b.replay_run_input(&prepared_b).is_some());

    let comparison = compare_pipeline_outputs(&prepared_a, &output_a, &prepared_b, &output_b)
        .expect("verified replay provenance permits comparison");
    assert!(
        comparison.matched,
        "replay mismatches: {:?}",
        comparison.mismatches
    );
    assert_eq!(output_a.artifact.pairs, output_b.artifact.pairs);
    assert_eq!(output_a.artifact.groups, output_b.artifact.groups);
    assert_eq!(output_a.artifact.coverage, output_b.artifact.coverage);
    assert_eq!(output_a.artifact.exclusions, output_b.artifact.exclusions);
    assert_eq!(output_a.artifact.audit_log, output_b.artifact.audit_log);
}

#[test]
fn historical_output_preserved_across_threshold_version_change() {
    let policy_one = threshold_policy("threshold-v1");
    let provenance_one = threshold_provenance(&policy_one);
    let (prepared_one, manifest_one) = replay_fixture_with(false, |manifest| {
        manifest.versions.threshold_policy_version = "threshold-v1".to_owned();
    });
    let output_one = run_with_policy(
        &prepared_one,
        &manifest_one,
        CalibrationInput::Absent,
        ThresholdPolicyInput::Supplied {
            artifact: &policy_one,
            provenance: &provenance_one,
        },
    );
    let preserved_one = output_one.clone();
    assert_artifact_structure(&prepared_one, &output_one.artifact);
    assert_no_score_claim(&output_one);
    assert!(
        output_one
            .artifact
            .pairs
            .iter()
            .any(|record| !record.evidence.is_empty()),
        "threshold history fixture needs real lexical evidence"
    );
    assert!(
        !output_one.artifact.groups.is_empty(),
        "threshold history fixture needs group summaries"
    );
    assert_eq!(
        output_one
            .artifact
            .manifest
            .versions
            .threshold_policy_version,
        "threshold-v1"
    );
    let expected_one = vec![loaded_policy_artifact(
        LoadedArtifactRole::Threshold,
        &provenance_one,
    )];
    assert_loaded_artifacts(&output_one, &expected_one);
    assert_version_ref(
        &output_one,
        VersionedComponent::ThresholdPolicy,
        "threshold-v1",
        Some(&policy_one.artifact_id),
        Some(&provenance_one.artifact_sha256),
    );
    for group in &output_one.artifact.groups {
        assert_eq!(group.threshold_policy_version, "threshold-v1");
    }

    let policy_two = threshold_policy("threshold-v2");
    let provenance_two = threshold_provenance(&policy_two);
    let (prepared_two, manifest_two) = replay_fixture_with(false, |manifest| {
        manifest.versions.threshold_policy_version = "threshold-v2".to_owned();
    });
    let output_two = run_with_policy(
        &prepared_two,
        &manifest_two,
        CalibrationInput::Absent,
        ThresholdPolicyInput::Supplied {
            artifact: &policy_two,
            provenance: &provenance_two,
        },
    );
    assert_artifact_structure(&prepared_two, &output_two.artifact);
    assert_no_score_claim(&output_two);

    assert_eq!(
        output_one, preserved_one,
        "running a newer threshold version must not alter the retained earlier output"
    );
    let snapshot_one = prepared_one
        .verify_input_snapshot_sha256()
        .expect("threshold-v1 snapshot verifies");
    let snapshot_two = prepared_two
        .verify_input_snapshot_sha256()
        .expect("threshold-v2 snapshot verifies");
    assert_eq!(snapshot_one, snapshot_two);
    assert_eq!(output_one.provenance.input_snapshot_sha256, snapshot_one);
    assert_eq!(output_two.provenance.input_snapshot_sha256, snapshot_two);
    assert_ne!(
        output_one.provenance.analysis_context,
        output_two.provenance.analysis_context
    );
    let replay_one = output_one
        .provenance
        .replay_provenance
        .as_ref()
        .expect("threshold-v1 replay provenance");
    let replay_two = output_two
        .provenance
        .replay_provenance
        .as_ref()
        .expect("threshold-v2 replay provenance");
    assert_ne!(
        replay_one.replay_provenance_sha256,
        replay_two.replay_provenance_sha256
    );
    assert_eq!(
        output_two
            .artifact
            .manifest
            .versions
            .threshold_policy_version,
        "threshold-v2"
    );
    assert_ne!(
        output_one.artifact.manifest.versions,
        output_two.artifact.manifest.versions
    );
    let expected_two = vec![loaded_policy_artifact(
        LoadedArtifactRole::Threshold,
        &provenance_two,
    )];
    assert_loaded_artifacts(&output_two, &expected_two);
    assert_version_ref(
        &output_two,
        VersionedComponent::ThresholdPolicy,
        "threshold-v2",
        Some(&policy_two.artifact_id),
        Some(&provenance_two.artifact_sha256),
    );
    assert_version_ref(
        &output_one,
        VersionedComponent::ThresholdPolicy,
        "threshold-v1",
        Some(&policy_one.artifact_id),
        Some(&provenance_one.artifact_sha256),
    );
    for group in &output_two.artifact.groups {
        assert_eq!(group.threshold_policy_version, "threshold-v2");
    }

    assert_eq!(
        output_one.artifact.pairs.len(),
        output_two.artifact.pairs.len()
    );
    for (record_one, record_two) in output_one
        .artifact
        .pairs
        .iter()
        .zip(&output_two.artifact.pairs)
    {
        assert_eq!(record_one.pair_id, record_two.pair_id);
        assert_eq!(record_one.status, record_two.status);
        assert_eq!(
            record_one.raw_similarity, record_two.raw_similarity,
            "threshold-only version change must preserve raw similarity"
        );
        assert_eq!(
            record_one.evidence, record_two.evidence,
            "threshold-only version change must preserve evidence"
        );
        assert_eq!(record_one.explanations, record_two.explanations);
        assert_eq!(record_one.explanation_status, record_two.explanation_status);
    }
    assert_eq!(output_one.artifact.coverage, output_two.artifact.coverage);
    assert_eq!(
        output_one.artifact.exclusions,
        output_two.artifact.exclusions
    );
    assert_eq!(output_one.artifact.audit_log, output_two.artifact.audit_log);

    let error = run_pipeline(
        &prepared_two,
        PipelineOptions::lexical_only(&manifest_two).with_threshold_policy(
            ThresholdPolicyInput::Supplied {
                artifact: &policy_one,
                provenance: &provenance_one,
            },
        ),
    )
    .expect_err("declared threshold version must match the supplied artifact");
    assert_eq!(error.code, "threshold_policy_version_mismatch");
}

#[test]
fn historical_output_preserved_across_calibration_version_change() {
    let threshold = threshold_policy("threshold-1");
    let threshold_prov = threshold_provenance(&threshold);
    let calibration_one = calibration_artifact("2.0.0");
    let calibration_one_prov = calibration_provenance(&calibration_one);
    let (prepared_one, manifest_one) = replay_fixture_with(false, |manifest| {
        manifest.versions.calibration_version = Some("2.0.0".to_owned());
        manifest.versions.threshold_policy_version = "threshold-1".to_owned();
    });
    let output_one = run_with_policy(
        &prepared_one,
        &manifest_one,
        CalibrationInput::Supplied {
            artifact: &calibration_one,
            provenance: &calibration_one_prov,
        },
        ThresholdPolicyInput::Supplied {
            artifact: &threshold,
            provenance: &threshold_prov,
        },
    );
    let preserved_one = output_one.clone();
    assert_artifact_structure(&prepared_one, &output_one.artifact);
    assert_no_score_claim(&output_one);
    assert_eq!(
        output_one
            .artifact
            .manifest
            .versions
            .calibration_version
            .as_deref(),
        Some("2.0.0")
    );
    let expected_one = vec![
        loaded_policy_artifact(LoadedArtifactRole::Calibration, &calibration_one_prov),
        loaded_policy_artifact(LoadedArtifactRole::Threshold, &threshold_prov),
    ];
    assert_loaded_artifacts(&output_one, &expected_one);
    assert_version_ref(
        &output_one,
        VersionedComponent::Calibration,
        "2.0.0",
        Some(&calibration_one.artifact_id),
        Some(&calibration_one_prov.artifact_sha256),
    );
    assert_version_ref(
        &output_one,
        VersionedComponent::ThresholdPolicy,
        "threshold-1",
        Some(&threshold.artifact_id),
        Some(&threshold_prov.artifact_sha256),
    );

    let calibration_two = calibration_artifact("2.1.0");
    let calibration_two_prov = calibration_provenance(&calibration_two);
    let (prepared_two, manifest_two) = replay_fixture_with(false, |manifest| {
        manifest.versions.calibration_version = Some("2.1.0".to_owned());
        manifest.versions.threshold_policy_version = "threshold-1".to_owned();
    });
    let output_two = run_with_policy(
        &prepared_two,
        &manifest_two,
        CalibrationInput::Supplied {
            artifact: &calibration_two,
            provenance: &calibration_two_prov,
        },
        ThresholdPolicyInput::Supplied {
            artifact: &threshold,
            provenance: &threshold_prov,
        },
    );
    assert_artifact_structure(&prepared_two, &output_two.artifact);
    assert_no_score_claim(&output_two);

    assert_eq!(
        output_one, preserved_one,
        "running a newer calibration version must not alter the retained earlier output"
    );
    let snapshot_one = prepared_one
        .verify_input_snapshot_sha256()
        .expect("calibration 2.0.0 snapshot verifies");
    let snapshot_two = prepared_two
        .verify_input_snapshot_sha256()
        .expect("calibration 2.1.0 snapshot verifies");
    assert_eq!(snapshot_one, snapshot_two);
    assert_eq!(output_one.provenance.input_snapshot_sha256, snapshot_one);
    assert_eq!(output_two.provenance.input_snapshot_sha256, snapshot_two);
    assert_ne!(
        output_one.provenance.analysis_context,
        output_two.provenance.analysis_context
    );
    let replay_one = output_one
        .provenance
        .replay_provenance
        .as_ref()
        .expect("calibration 2.0.0 replay provenance");
    let replay_two = output_two
        .provenance
        .replay_provenance
        .as_ref()
        .expect("calibration 2.1.0 replay provenance");
    assert_ne!(
        replay_one.replay_provenance_sha256,
        replay_two.replay_provenance_sha256
    );
    assert_eq!(
        output_two
            .artifact
            .manifest
            .versions
            .calibration_version
            .as_deref(),
        Some("2.1.0")
    );
    assert_ne!(
        output_one.artifact.manifest.versions,
        output_two.artifact.manifest.versions
    );
    assert_ne!(calibration_one.artifact_id, calibration_two.artifact_id);
    assert_ne!(
        calibration_one_prov.artifact_sha256,
        calibration_two_prov.artifact_sha256
    );
    let expected_two = vec![
        loaded_policy_artifact(LoadedArtifactRole::Calibration, &calibration_two_prov),
        loaded_policy_artifact(LoadedArtifactRole::Threshold, &threshold_prov),
    ];
    assert_loaded_artifacts(&output_two, &expected_two);
    assert_version_ref(
        &output_two,
        VersionedComponent::Calibration,
        "2.1.0",
        Some(&calibration_two.artifact_id),
        Some(&calibration_two_prov.artifact_sha256),
    );
    assert_version_ref(
        &output_one,
        VersionedComponent::Calibration,
        "2.0.0",
        Some(&calibration_one.artifact_id),
        Some(&calibration_one_prov.artifact_sha256),
    );
    assert_version_ref(
        &output_two,
        VersionedComponent::ThresholdPolicy,
        "threshold-1",
        Some(&threshold.artifact_id),
        Some(&threshold_prov.artifact_sha256),
    );

    let error = run_pipeline(
        &prepared_two,
        PipelineOptions::lexical_only(&manifest_two)
            .with_calibration(CalibrationInput::Supplied {
                artifact: &calibration_one,
                provenance: &calibration_one_prov,
            })
            .with_threshold_policy(ThresholdPolicyInput::Supplied {
                artifact: &threshold,
                provenance: &threshold_prov,
            }),
    )
    .expect_err("declared calibration version must match the supplied artifact");
    assert_eq!(error.code, "calibration_version_mismatch");
}

#[test]
fn replay_gate_distinguishes_same_and_different_policy_versions() {
    let threshold_one = threshold_policy("threshold-v1");
    let threshold_one_prov = threshold_provenance(&threshold_one);
    let (prepared_a, manifest_a, output_a) =
        threshold_version_run("threshold-v1", &threshold_one, &threshold_one_prov);
    let threshold_two = threshold_policy("threshold-v2");
    let threshold_two_prov = threshold_provenance(&threshold_two);
    let (prepared_b, _manifest_b, output_b) =
        threshold_version_run("threshold-v2", &threshold_two, &threshold_two_prov);
    assert_replay_gate_rejects(&prepared_a, &output_a, &prepared_b, &output_b);

    let (prepared_a_repeat, manifest_a_repeat, output_a_repeat) =
        threshold_version_run("threshold-v1", &threshold_one, &threshold_one_prov);
    assert_replay_prerequisites_match(
        &prepared_a,
        &manifest_a,
        &output_a,
        &prepared_a_repeat,
        &manifest_a_repeat,
        &output_a_repeat,
    );
    let same = compare_pipeline_outputs(
        &prepared_a,
        &output_a,
        &prepared_a_repeat,
        &output_a_repeat,
    )
    .expect("same-version independent rerun after the version change replays");
    assert!(same.matched, "replay mismatches: {:?}", same.mismatches);

    let calibration_one = calibration_artifact("2.0.0");
    let calibration_one_prov = calibration_provenance(&calibration_one);
    let (prepared_c, manifest_c, output_c) = calibration_version_run(
        "2.0.0",
        &calibration_one,
        &calibration_one_prov,
        &threshold_one,
        &threshold_one_prov,
    );
    let calibration_two = calibration_artifact("2.1.0");
    let calibration_two_prov = calibration_provenance(&calibration_two);
    let (prepared_d, _manifest_d, output_d) = calibration_version_run(
        "2.1.0",
        &calibration_two,
        &calibration_two_prov,
        &threshold_one,
        &threshold_one_prov,
    );
    assert_replay_gate_rejects(&prepared_c, &output_c, &prepared_d, &output_d);

    let (prepared_c_repeat, manifest_c_repeat, output_c_repeat) = calibration_version_run(
        "2.0.0",
        &calibration_one,
        &calibration_one_prov,
        &threshold_one,
        &threshold_one_prov,
    );
    assert_replay_prerequisites_match(
        &prepared_c,
        &manifest_c,
        &output_c,
        &prepared_c_repeat,
        &manifest_c_repeat,
        &output_c_repeat,
    );
    let same_calibration = compare_pipeline_outputs(
        &prepared_c,
        &output_c,
        &prepared_c_repeat,
        &output_c_repeat,
    )
    .expect("same-version calibration rerun after the version change replays");
    assert!(
        same_calibration.matched,
        "replay mismatches: {:?}",
        same_calibration.mismatches
    );
}

#[test]
fn lexical_only_declared_encoder_and_scorer_artifacts_are_rejected() {
    let (prepared, manifest) = replay_fixture(false);
    let loaded = replay_artifacts(&manifest);
    for artifact in loaded {
        let error = run_pipeline(
            &prepared,
            PipelineOptions::lexical_only(&manifest).with_loaded_artifacts(&[artifact]),
        )
        .expect_err("lexical-only execution must reject unused loaded artifacts");
        assert_eq!(error.code, "replay_artifact_mismatch");
    }
}

#[test]
fn candidate_encoder_retrieval_without_model_is_rejected() {
    let a = a_body();
    let b = b_body();
    let submissions = vec![
        submission("a", vec![text_file(DEFAULT_FILE_ID, a.as_bytes())]),
        submission("b", vec![text_file(DEFAULT_FILE_ID, b.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.mode = ComparisonMode::Candidate;
        manifest.candidate_policy = Some(candidate_policy(
            &[
                CandidateSignal::ExactHash,
                CandidateSignal::EncoderRetrieval,
            ],
            None,
            false,
        ));
        manifest.versions.candidate_index_version = Some("encoder-retrieval-1".to_owned());
    });
    let error = run_pipeline(&prepared, PipelineOptions::lexical_only(&manifest))
        .expect_err("encoder retrieval requires a loaded encoder model");
    assert_eq!(error.code, "missing_encoder_model");
}

#[test]
fn compatible_scorer_without_model_is_rejected_upfront() {
    let (prepared, manifest) = prepare_files(&[("a", &a_body()), ("b", &b_body())], |_| {});
    let mut options = PipelineOptions::lexical_only(&manifest);
    options.scorer_compatibility = ScorerFeatureCompatibility::v1(true);
    let error = run_pipeline(&prepared, options)
        .expect_err("a compatible scorer needs a model boundary for scoring");
    assert_eq!(error.code, "model_boundary_missing");
}

#[cfg(feature = "python")]
const ENCODER_ID: &str = "homework-model-hashed-ngram-shared-encoder@1.0.0";
#[cfg(feature = "python")]
const ENCODER_SHA: &str = "02122716a4911ea0a8d3482be57588d2793c3983e12f914e9b4e7f4c1be4cbf2";
#[cfg(feature = "python")]
const SCORER_ID: &str = "homework-model-logistic-scorer@1.1.0";
#[cfg(feature = "python")]
const SCORER_SHA: &str = "a0a335042780925a4e61ff2d9866f56d78815bad7729ce21a333a354f39fda7b";
#[cfg(feature = "python")]
const S06: &str = "The quick brown fox jumps over the lazy dog near the quiet river while the sun sets behind the hills.";
#[cfg(feature = "python")]
const S07: &str = "The quick brown fox jumps over the lazy dog near the quiet river while the sun slowly sets behind the green hills.";
#[cfg(feature = "python")]
const S01: &str = "def total_score(values):\n    result = 0\n    for value in values:\n        result += value * 2\n    return result\n";

#[cfg(feature = "python")]
fn model_path(relative: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../model")
        .join(relative)
}

#[cfg(feature = "python")]
fn encoder_spec() -> ArtifactSpec {
    ArtifactSpec::new(
        model_path("artifacts/encoder.json"),
        ENCODER_ID,
        ENCODER_SHA,
    )
    .expect("real encoder artifact spec")
}

#[cfg(feature = "python")]
fn hashing_encoder_spec() -> EncoderSpec {
    EncoderSpec::Hashing(encoder_spec())
}

#[cfg(feature = "python")]
fn set_real_encoder_manifest(manifest: &mut RunManifest) {
    manifest.versions.encoder_artifact_id = ENCODER_ID.to_owned();
    manifest.versions.encoder_artifact_sha256 = ENCODER_SHA.to_owned();
}

#[cfg(feature = "python")]
fn scorer_spec() -> ArtifactSpec {
    ArtifactSpec::new(model_path("artifacts/scorer.json"), SCORER_ID, SCORER_SHA)
        .expect("real scorer artifact spec")
}

#[cfg(feature = "python")]
fn expected_max_cosine(
    model: &EmbeddedModel,
    prepared: &PreparedRun,
    left_id: &str,
    right_id: &str,
) -> f64 {
    let left = PreparedSubmission::new(submission_by_id(prepared, left_id));
    let right = PreparedSubmission::new(submission_by_id(prepared, right_id));
    let left_encoded =
        encode_prepared_submission(model, &left).expect("real encoder encodes left submission");
    let right_encoded =
        encode_prepared_submission(model, &right).expect("real encoder encodes right submission");
    let mut maximum = f64::NEG_INFINITY;
    for left_embedding in &left_encoded.embeddings {
        for right_embedding in &right_encoded.embeddings {
            let cosine = cosine_similarity(&left_embedding.vector, &right_embedding.vector)
                .expect("real encoder vectors have compatible dimensions");
            maximum = maximum.max(cosine);
        }
    }
    assert!(maximum.is_finite(), "cosine must be finite");
    maximum
}

#[cfg(feature = "python")]
#[test]
fn embedded_encoder_helper_reports_real_cosine_without_score_claims() {
    let submissions = vec![
        submission("s06", vec![text_file(DEFAULT_FILE_ID, S06.as_bytes())]),
        submission("s07", vec![text_file(DEFAULT_FILE_ID, S07.as_bytes())]),
        submission("s01", vec![text_file(DEFAULT_FILE_ID, S01.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, set_real_encoder_manifest);
    let output = run_pipeline_with_embedded_encoder(
        &prepared,
        &manifest,
        hashing_encoder_spec(),
        CalibrationInput::Absent,
        ThresholdPolicyInput::Absent,
        None,
    )
    .expect("embedded real encoder pipeline should run");
    assert_artifact_structure(&prepared, &output.artifact);
    assert_no_score_claim(&output);

    let encoder_artifacts: Vec<&LoadedArtifact> = output
        .loaded_artifacts
        .iter()
        .filter(|artifact| artifact.role == LoadedArtifactRole::Encoder)
        .collect();
    assert_eq!(encoder_artifacts.len(), 1);
    assert_eq!(encoder_artifacts[0].artifact_id, ENCODER_ID);
    assert_eq!(encoder_artifacts[0].artifact_sha256, ENCODER_SHA);
    assert!(
        output
            .loaded_artifacts
            .iter()
            .all(|artifact| artifact.role != LoadedArtifactRole::Scorer)
    );
    assert_eq!(output.handoff.loaded_artifacts, output.loaded_artifacts);
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("embedded encoder run binds replay provenance");
    assert_eq!(replay.artifacts, output.loaded_artifacts);
    assert_eq!(output.handoff.replay_provenance.as_ref(), Some(replay));
    assert!(
        replay
            .runtime
            .as_deref()
            .is_some_and(|runtime| !runtime.is_empty()),
        "embedded encoder run binds its actual runtime identity"
    );

    let model = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("real encoder loads");
    let expected = expected_max_cosine(&model, &prepared, "s06", "s07");
    assert!(
        expected > 0.5,
        "similar texts should have high cosine {expected}"
    );

    let s06_s07 = pair_between(&output.artifact, "s06", "s07");
    assert_eq!(s06_s07.status, PairStatus::Evaluated);
    let handoff = pair_handoff(&output, &s06_s07.pair_id);
    let observed = handoff
        .feature_observations
        .max_cosine
        .expect("real encoder supplies cosine observation");
    assert!(
        (observed - expected).abs() <= 1e-6,
        "pipeline cosine {observed} must match direct adapter cosine {expected}"
    );
    assert!(!handoff.feature_evaluation.scorer_compatible);
    assert!(handoff.feature_evaluation.features.is_none());
    assert!(handoff.raw_score.is_none());
    assert!(s06_s07.risk.is_none());
    assert!(
        !handoff
            .feature_evaluation
            .missing_required
            .contains(&MissingSignal::MaxCosine)
    );

    for record in &output.artifact.pairs {
        let handoff = pair_handoff(&output, &record.pair_id);
        assert!(handoff.raw_score.is_none());
        assert!(handoff.feature_evaluation.features.is_none());
        assert!(record.risk.is_none());
        if record.status == PairStatus::NotEvaluated {
            assert!(handoff.feature_observations.max_cosine.is_none());
        } else {
            let cosine = handoff
                .feature_observations
                .max_cosine
                .expect("evaluated real-encoder pair has cosine");
            assert!(cosine.is_finite() && (-1.0..=1.0).contains(&cosine));
        }
    }
}

#[cfg(feature = "python")]
#[test]
fn candidate_encoder_retrieval_uses_real_encoder_cosines() {
    let submissions = vec![
        submission("s06", vec![text_file(DEFAULT_FILE_ID, S06.as_bytes())]),
        submission("s07", vec![text_file(DEFAULT_FILE_ID, S07.as_bytes())]),
        submission("s01", vec![text_file(DEFAULT_FILE_ID, S01.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, |manifest| {
        manifest.mode = ComparisonMode::Candidate;
        manifest.candidate_policy = Some(candidate_policy(
            &[
                CandidateSignal::EncoderRetrieval,
                CandidateSignal::LexicalFingerprint,
            ],
            None,
            false,
        ));
        manifest.versions.candidate_index_version = Some("encoder-retrieval-1".to_owned());
        set_real_encoder_manifest(manifest);
    });
    let model = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("real encoder loads");
    let output = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("candidate encoder retrieval pipeline should run");
    assert_artifact_structure(&prepared, &output.artifact);
    assert_no_score_claim(&output);
    let encoder_artifacts: Vec<&LoadedArtifact> = output
        .loaded_artifacts
        .iter()
        .filter(|artifact| artifact.role == LoadedArtifactRole::Encoder)
        .collect();
    assert_eq!(encoder_artifacts.len(), 1);
    assert_eq!(encoder_artifacts[0].artifact_id, ENCODER_ID);
    assert_eq!(encoder_artifacts[0].artifact_sha256, ENCODER_SHA);
    assert_eq!(
        encoder_artifacts[0].version,
        model.encoder_identity().version
    );
    assert!(
        output
            .loaded_artifacts
            .iter()
            .all(|artifact| artifact.role == LoadedArtifactRole::Encoder),
        "empty caller artifacts derive only the executed encoder"
    );
    assert_eq!(output.handoff.loaded_artifacts, output.loaded_artifacts);
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("real encoder run binds replay provenance");
    assert_eq!(replay.artifacts, output.loaded_artifacts);
    assert!(replay.runtime.is_some());

    let s06_s07 = pair_between(&output.artifact, "s06", "s07");
    assert_eq!(s06_s07.status, PairStatus::Evaluated);
    assert!(output.artifact.coverage.candidate_pairs >= 1);
    let expected = expected_max_cosine(&model, &prepared, "s06", "s07");
    let handoff = pair_handoff(&output, &s06_s07.pair_id);
    let observed = handoff
        .feature_observations
        .max_cosine
        .expect("candidate encoder pair has observed cosine");
    assert!(
        (observed - expected).abs() <= 1e-6,
        "candidate cosine {observed} must match direct adapter cosine {expected}"
    );
    for record in &output.artifact.pairs {
        let handoff = pair_handoff(&output, &record.pair_id);
        assert!(handoff.raw_score.is_none());
        assert!(handoff.feature_evaluation.features.is_none());
        assert!(record.risk.is_none());
        if record.status != PairStatus::NotEvaluated {
            let cosine = handoff
                .feature_observations
                .max_cosine
                .expect("evaluated candidate encoder pair has cosine");
            assert!(cosine.is_finite() && (-1.0..=1.0).contains(&cosine));
        }
    }
}

#[test]
fn author_key_grouping_binds_bootstrap_components_and_analysis_context() {
    let a = a_body();
    let b = b_body();
    let grouped = vec![
        submission_with_author("a", &a, Some("author-same")),
        submission_with_author("b", &b, Some("author-same")),
    ];
    let separate = vec![
        submission_with_author("a", &a, Some("author-one")),
        submission_with_author("b", &b, Some("author-two")),
    ];
    let (prepared_grouped, manifest_grouped) = prepare_submissions(grouped, |_| {});
    let (prepared_separate, manifest_separate) = prepare_submissions(separate, |_| {});
    let grouped_output = run_lexical(&prepared_grouped, &manifest_grouped);
    let separate_output = run_lexical(&prepared_separate, &manifest_separate);
    assert_eq!(
        grouped_output.provenance.input_snapshot_sha256,
        separate_output.provenance.input_snapshot_sha256,
        "author keys must not change the content snapshot digest"
    );
    assert_ne!(
        grouped_output.provenance.analysis_context, separate_output.provenance.analysis_context,
        "effective author grouping must be bound into the analysis context"
    );
    let grouped_replay = grouped_output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("grouped replay provenance");
    let separate_replay = separate_output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("separate replay provenance");
    assert_ne!(
        grouped_replay.replay_provenance_sha256,
        separate_replay.replay_provenance_sha256
    );
    let component_for = |output: &PipelineOutput, submission_id: &str| {
        output
            .handoff
            .components
            .iter()
            .find(|component| component.submission_id == submission_id)
            .unwrap_or_else(|| panic!("component for {submission_id} exists"))
            .component_id
            .clone()
    };
    assert_eq!(
        component_for(&grouped_output, "a"),
        component_for(&grouped_output, "b"),
        "shared author key joins bootstrap components"
    );
    assert_ne!(
        component_for(&separate_output, "a"),
        component_for(&separate_output, "b"),
        "distinct author keys keep bootstrap components separate"
    );
    let grouped_pair_id = pair_between(&grouped_output.artifact, "a", "b")
        .pair_id
        .clone();
    let grouped_handoff = pair_handoff(&grouped_output, &grouped_pair_id);
    assert_eq!(
        grouped_handoff.left_component_id,
        grouped_handoff.right_component_id
    );
    let separate_pair_id = pair_between(&separate_output.artifact, "a", "b")
        .pair_id
        .clone();
    let separate_handoff = pair_handoff(&separate_output, &separate_pair_id);
    assert_ne!(
        separate_handoff.left_component_id,
        separate_handoff.right_component_id
    );
    match compare_pipeline_outputs(
        &prepared_grouped,
        &grouped_output,
        &prepared_separate,
        &separate_output,
    ) {
        Ok(comparison) => assert!(
            !comparison.matched,
            "changed author grouping must not replay-match"
        ),
        Err(error) => assert_eq!(error.code, "replay_provenance_mismatch"),
    }
}

#[cfg(feature = "python")]
#[test]
fn embedded_encoder_provenance_derives_artifacts_runtime_and_rejects_conflicts() {
    let submissions = vec![
        submission("s06", vec![text_file(DEFAULT_FILE_ID, S06.as_bytes())]),
        submission("s07", vec![text_file(DEFAULT_FILE_ID, S07.as_bytes())]),
        submission("s01", vec![text_file(DEFAULT_FILE_ID, S01.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, set_real_encoder_manifest);
    let model = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("real encoder loads");
    let encoder = LoadedArtifact {
        role: LoadedArtifactRole::Encoder,
        artifact_id: ENCODER_ID.to_owned(),
        artifact_sha256: ENCODER_SHA.to_owned(),
        version: model.encoder_identity().version.clone(),
        preprocessing: None,
        pooling: None,
        device: None,
    };
    let output = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("encoder-only real model runs without caller supplied artifacts");
    assert_eq!(output.loaded_artifacts, vec![encoder.clone()]);
    assert_eq!(output.handoff.loaded_artifacts, output.loaded_artifacts);
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("model run binds replay provenance");
    assert_eq!(replay.artifacts, vec![encoder.clone()]);
    assert!(
        replay
            .runtime
            .as_deref()
            .is_some_and(|runtime| !runtime.is_empty()),
        "real encoder run binds its actual runtime identity"
    );
    assert_eq!(output.handoff.replay_provenance.as_ref(), Some(replay));
    assert_no_score_claim(&output);

    let mut mismatched_encoder = encoder.clone();
    mismatched_encoder.version = "tampered-encoder-version".to_owned();
    let error = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest)
            .with_encoder_only(&model)
            .with_loaded_artifacts(&[mismatched_encoder]),
    )
    .expect_err("supplied encoder identity must match verified identity");
    assert_eq!(error.code, "replay_artifact_mismatch");

    let unused_scorer = LoadedArtifact {
        role: LoadedArtifactRole::Scorer,
        artifact_id: "unused-scorer".to_owned(),
        artifact_sha256: sha256_hex(b"unused-scorer"),
        version: "scorer-1".to_owned(),
        preprocessing: None,
        pooling: None,
        device: None,
    };
    let error = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest)
            .with_encoder_only(&model)
            .with_loaded_artifacts(&[unused_scorer]),
    )
    .expect_err("supplied artifact role that did not execute must be rejected");
    assert_eq!(error.code, "replay_artifact_mismatch");

    let accepted = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest)
            .with_encoder_only(&model)
            .with_loaded_artifacts(&[encoder.clone()]),
    )
    .expect("supplied identity matching verified model identity is accepted");
    assert_eq!(accepted.loaded_artifacts, vec![encoder]);

    let repeated = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("repeat run succeeds");
    let comparison = compare_pipeline_outputs(&prepared, &output, &prepared, &repeated)
        .expect("identical runtime provenance permits comparison");
    assert!(
        comparison.matched,
        "replay mismatches: {:?}",
        comparison.mismatches
    );

    let mut other_provenance = homework_core::replay::ReplayProvenance::from_prepared(
        &prepared,
        &manifest,
        &output.loaded_artifacts,
    )
    .expect("fresh provenance builds");
    other_provenance
        .bind_runtime("tampered-runtime-identity")
        .expect("alternative runtime binding is valid");
    let mut other_output = output.clone();
    other_output.provenance.replay_provenance = Some(other_provenance.clone());
    other_output.handoff.replay_provenance = Some(other_provenance);
    let error = compare_pipeline_outputs(&prepared, &output, &prepared, &other_output)
        .expect_err("different bound runtime identity must fail the provenance gate");
    assert_eq!(error.code, "replay_provenance_mismatch");
}

fn comparison_with_mutated_handoff(
    prepared: &PreparedRun,
    base: &PipelineOutput,
    mutate: impl FnOnce(&mut PipelineOutput),
) -> ReplayComparison {
    let mut mutated = base.clone();
    mutate(&mut mutated);
    compare_pipeline_outputs(prepared, base, prepared, &mutated)
        .expect("provenance-equal outputs with mutated handoff still compare")
}

#[test]
fn handoff_comparison_checks_components_and_pair_fields_by_id() {
    let (prepared, manifest) = replay_fixture(false);
    let base = run_lexical(&prepared, &manifest);
    let pair_id = base
        .artifact
        .pairs
        .first()
        .expect("pair records exist")
        .pair_id
        .clone();

    let comparison = comparison_with_mutated_handoff(&prepared, &base, |output| {
        output.handoff.components[0].component_id = "tampered-component".to_owned();
    });
    assert!(!comparison.matched);
    assert!(!comparison.handoff_components_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::HandoffComponents)
    );

    let comparison = comparison_with_mutated_handoff(&prepared, &base, |output| {
        let handoff = output
            .handoff
            .pair_handoffs
            .iter_mut()
            .find(|handoff| handoff.pair_id == pair_id)
            .expect("pair handoff exists");
        handoff.feature_observations.max_cosine = Some(0.75);
    });
    assert!(!comparison.matched);
    assert!(!comparison.pair_handoffs_match);
    assert!(comparison.mismatches.iter().any(|mismatch| {
        mismatch.class == ReplayMismatchClass::PairHandoff
            && mismatch.pair_id.as_deref() == Some(pair_id.as_str())
    }));

    let comparison = comparison_with_mutated_handoff(&prepared, &base, |output| {
        let handoff = output
            .handoff
            .pair_handoffs
            .iter_mut()
            .find(|handoff| handoff.pair_id == pair_id)
            .expect("pair handoff exists");
        handoff.raw_score = Some(0.5);
    });
    assert!(!comparison.matched);
    assert!(!comparison.pair_handoffs_match);
    assert!(comparison.mismatches.iter().any(|mismatch| {
        mismatch.class == ReplayMismatchClass::PairHandoff
            && mismatch.pair_id.as_deref() == Some(pair_id.as_str())
    }));

    let comparison = comparison_with_mutated_handoff(&prepared, &base, |output| {
        let handoff = output
            .handoff
            .pair_handoffs
            .iter_mut()
            .find(|handoff| handoff.pair_id == pair_id)
            .expect("pair handoff exists");
        handoff.left_component_id = "tampered-pair-component".to_owned();
    });
    assert!(!comparison.matched);
    assert!(!comparison.pair_handoffs_match);
    assert!(comparison.mismatches.iter().any(|mismatch| {
        mismatch.class == ReplayMismatchClass::PairHandoff
            && mismatch.pair_id.as_deref() == Some(pair_id.as_str())
    }));

    let mut reordered = base.clone();
    reordered.handoff.pair_handoffs.reverse();
    reordered.handoff.components.reverse();
    let comparison = compare_pipeline_outputs(&prepared, &base, &prepared, &reordered)
        .expect("reordered handoff still compares by identifier");
    assert!(
        comparison.matched,
        "handoff comparison must join by pair and submission IDs: {:?}",
        comparison.mismatches
    );

    let comparison = comparison_with_mutated_handoff(&prepared, &base, |output| {
        let provenance = output
            .handoff
            .replay_provenance
            .as_mut()
            .expect("handoff carries replay provenance copy");
        provenance.runtime = Some("tampered-runtime".to_owned());
    });
    assert!(!comparison.matched);
    assert!(!comparison.handoff_metadata_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::HandoffMetadata)
    );
}

#[cfg(feature = "python")]
#[test]
fn embedded_synthetic_scorer_cannot_claim_v1_compatibility_or_risk() {
    let submissions = vec![
        submission("s06", vec![text_file(DEFAULT_FILE_ID, S06.as_bytes())]),
        submission("s07", vec![text_file(DEFAULT_FILE_ID, S07.as_bytes())]),
        submission("s01", vec![text_file(DEFAULT_FILE_ID, S01.as_bytes())]),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, set_real_encoder_manifest);
    let model = EmbeddedModel::load(hashing_encoder_spec(), Some(scorer_spec()))
        .expect("real encoder and bundled synthetic scorer load");
    assert!(
        !model
            .scorer_compatibility()
            .expect("scorer identity loaded")
            .is_v1_compatible(),
        "bundled synthetic scorer must not claim v1 compatibility"
    );
    let mut features = BTreeMap::new();
    for (name, value) in [
        ("bilateral_min_coverage", 1.0),
        ("max_char5_jaccard", 0.5),
        ("max_cosine", 0.9),
        ("missingness_flag", 1.0),
        ("robust_cohort_anomaly", 1.0),
    ] {
        features.insert(name.to_owned(), value);
    }
    let boundary: &dyn ModelBoundary = &model;
    let trait_error = boundary
        .score(&features)
        .expect_err("generic model boundary score must gate synthetic scorers");
    assert!(!trait_error.code.is_empty());
    let parity = model
        .score_features(&features)
        .expect("inherent parity scoring remains available for synthetic checks");
    assert!(parity.is_finite());

    let error = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest)
            .with_model(&model, ScorerFeatureCompatibility::v1(true)),
    )
    .expect_err("external v1 claim must not override loaded scorer compatibility");
    assert_eq!(error.code, "scorer_not_compatible");

    let output = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("encoder-only run with synthetic scorer loaded stays unscored");
    assert_artifact_structure(&prepared, &output.artifact);
    assert_no_score_claim(&output);
    let roles: Vec<LoadedArtifactRole> = output
        .loaded_artifacts
        .iter()
        .map(|artifact| artifact.role)
        .collect();
    assert_eq!(
        roles,
        vec![LoadedArtifactRole::Encoder, LoadedArtifactRole::Scorer]
    );
    assert_eq!(output.loaded_artifacts[0].artifact_id, ENCODER_ID);
    assert_eq!(output.loaded_artifacts[1].artifact_id, SCORER_ID);
    assert_eq!(output.handoff.loaded_artifacts, output.loaded_artifacts);
    let replay = output
        .provenance
        .replay_provenance
        .as_ref()
        .expect("embedded model binds replay provenance");
    assert_eq!(replay.artifacts, output.loaded_artifacts);
    assert!(replay.runtime.is_some());
    for record in &output.artifact.pairs {
        let handoff = pair_handoff(&output, &record.pair_id);
        assert!(handoff.raw_score.is_none());
        assert!(handoff.feature_evaluation.features.is_none());
        assert!(!handoff.feature_evaluation.scorer_compatible);
        assert!(record.risk.is_none());
    }
}

#[cfg(feature = "python")]
#[test]
fn embedded_encoder_counts_cosine_only_matches_without_inventing_spans() {
    let submissions = vec![
        submission("a", vec![text_file(DEFAULT_FILE_ID, b"a")]),
        submission("b", vec![text_file(DEFAULT_FILE_ID, b"A")]),
        submission(
            "c",
            vec![text_file(DEFAULT_FILE_ID, b"unrelated body content")],
        ),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, set_real_encoder_manifest);
    let model = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("real encoder loads");
    let output = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("encoder-only run with case variant pair succeeds");
    assert_artifact_structure(&prepared, &output.artifact);
    assert_no_score_claim(&output);

    let ab = pair_between(&output.artifact, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    let similarity = ab
        .raw_similarity
        .as_ref()
        .expect("evaluated pair has raw similarity");
    assert!(!similarity.exact_match);
    assert_eq!(
        similarity.matched_chunk_pairs, 1,
        "cosine-matched chunk pair must be counted even without lexical grams"
    );
    assert!(
        ab.evidence.is_empty(),
        "cosine-only match must not invent lexical evidence spans"
    );
    let handoff = pair_handoff(&output, &ab.pair_id);
    let cosine = handoff
        .feature_observations
        .max_cosine
        .expect("real encoder supplies cosine observation");
    assert!(
        (cosine - 1.0).abs() <= 1e-6,
        "normalized case variants must have cosine 1: {cosine}"
    );
    assert_eq!(
        handoff.feature_observations.bilateral_min_coverage,
        Some(0.0)
    );
    assert!(
        !handoff
            .feature_evaluation
            .missing_required
            .contains(&MissingSignal::MaxCosine)
    );
    assert!(handoff.feature_evaluation.features.is_none());
    assert!(handoff.raw_score.is_none());
    assert!(ab.risk.is_none());

    let mut mutated = output.clone();
    let mutated_handoff = mutated
        .handoff
        .pair_handoffs
        .iter_mut()
        .find(|handoff| handoff.pair_id == ab.pair_id)
        .expect("pair handoff exists");
    mutated_handoff.feature_observations.max_cosine = Some(cosine - 0.25);
    let comparison = compare_pipeline_outputs(&prepared, &output, &prepared, &mutated)
        .expect("cosine handoff mutation still compares");
    assert!(!comparison.matched);
    assert!(!comparison.pair_handoffs_match);
    assert!(comparison.mismatches.iter().any(|mismatch| {
        mismatch.class == ReplayMismatchClass::PairHandoff
            && mismatch.pair_id.as_deref() == Some(ab.pair_id.as_str())
    }));
}

#[cfg(feature = "python")]
#[test]
fn embedded_encoder_preserves_unavailable_coverage_for_empty_files() {
    let submissions = vec![
        submission("e1", vec![text_file(DEFAULT_FILE_ID, b"")]),
        submission("e2", vec![text_file(DEFAULT_FILE_ID, b"")]),
        submission(
            "t",
            vec![text_file(
                DEFAULT_FILE_ID,
                b"some real content for baseline",
            )],
        ),
    ];
    let (prepared, manifest) = prepare_submissions(submissions, set_real_encoder_manifest);
    let model = EmbeddedModel::load_encoder(hashing_encoder_spec()).expect("real encoder loads");
    let output = run_pipeline(
        &prepared,
        PipelineOptions::lexical_only(&manifest).with_encoder_only(&model),
    )
    .expect("encoder-only run with empty files succeeds");
    assert_artifact_structure(&prepared, &output.artifact);
    assert_no_score_claim(&output);

    let pair = pair_between(&output.artifact, "e1", "e2");
    assert_eq!(pair.status, PairStatus::Evaluated);
    let similarity = pair
        .raw_similarity
        .as_ref()
        .expect("evaluated pair has raw similarity");
    assert!(similarity.exact_match);
    assert_eq!(
        similarity.left_matched_coverage, None,
        "zero eligible bytes makes left coverage unavailable, not zero"
    );
    assert_eq!(similarity.right_matched_coverage, None);
    assert_eq!(similarity.matched_chunk_pairs, 0);
    assert!(pair.evidence.is_empty());
    let handoff = pair_handoff(&output, &pair.pair_id);
    assert_eq!(handoff.feature_observations.bilateral_min_coverage, None);
    assert_eq!(handoff.feature_observations.max_char5_jaccard, None);
    assert_eq!(handoff.feature_observations.max_cosine, None);
    assert!(
        handoff
            .feature_evaluation
            .missing_required
            .contains(&MissingSignal::BilateralMinCoverage)
    );
    assert!(
        handoff
            .feature_evaluation
            .missing_required
            .contains(&MissingSignal::MaxChar5Jaccard)
    );
    assert!(
        handoff
            .feature_evaluation
            .missing_required
            .contains(&MissingSignal::MaxCosine)
    );
    assert!(handoff.feature_evaluation.features.is_none());
    assert!(handoff.raw_score.is_none());
    assert!(pair.risk.is_none());

    let mixed = pair_between(&output.artifact, "e1", "t");
    assert_eq!(mixed.status, PairStatus::Evaluated);
    let mixed_similarity = mixed
        .raw_similarity
        .as_ref()
        .expect("evaluated pair has raw similarity");
    assert_eq!(
        mixed_similarity.left_matched_coverage, None,
        "unavailable coverage on either side stays unavailable"
    );
    assert_eq!(mixed_similarity.right_matched_coverage, None);
    let mixed_handoff = pair_handoff(&output, &mixed.pair_id);
    assert_eq!(
        mixed_handoff.feature_observations.bilateral_min_coverage,
        None
    );
}
