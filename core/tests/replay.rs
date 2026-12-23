mod common;

use std::collections::BTreeMap;

use common::{
    RUN_ASSIGNMENT, RUN_COHORT, input_with, manifest_for, memberships, param, seal, sha256_hex,
    submission, text_file,
};
use homework_core::coverage::{
    CoverageReason, PairCoverageObservation, ReasonCount, build_coverage_ledger, eligible_pair_ids,
};
use homework_core::evidence::{RawFileProvenance, Side, SpanProvenance};
use homework_core::lexical::compare_submissions;
use homework_core::model::{Embedding, EncodingResult};
use homework_core::replay::{
    ANALYSIS_CONTEXT_DOMAIN, AuthorGroup, DatasetExchangeRow, DatasetPairJoin, DatasetSplit,
    EffectiveAnalysisContext, LoadedArtifact, LoadedArtifactRole, ReplayComparison,
    ReplayMismatchClass, ReplayProvenance, ReplayRunInput, compare_encoding_results,
    compare_run_artifacts, embedding_vectors_match, exact_equal, f32_slice_within_tolerance,
    f32_within_tolerance, f64_slice_within_tolerance, f64_within_tolerance,
    optional_f64_within_tolerance, replay_provenance_sha256,
};
use homework_core::review::Label;
use homework_core::risk::{
    AlternativeExplanation, BaselineKind, CohortBaseline, CohortRelative, ExplanationKind,
    ExplanationStatus, RawSimilarity, RiskAssessment, RiskBand, RiskEstimate, UncalibratedRisk,
};
use homework_core::{
    AuditAction, AuditRecord, CandidateIndexSpec, CandidatePolicy, CandidateSignal,
    CollaborationGroup, ComparisonMode, DetectionError, Exclusion, ExclusionOwner, ExclusionReason,
    GroupSummary, PairRecord, PairStatus, PreparedRun, RunArtifact, RunManifest, SharedSource,
    Submission, VersionManifest, VersionRef, VersionedComponent,
};

fn base_manifest() -> RunManifest {
    manifest_for(&[RUN_COHORT])
}

fn two_submissions() -> Vec<Submission> {
    vec![
        submission("a", vec![text_file("f1", b"alpha shared evidence body")]),
        submission(
            "b",
            vec![text_file("f1", b"beta alpha shared evidence body")],
        ),
    ]
}

fn two_cohorts() -> BTreeMap<String, String> {
    memberships(&[("a", RUN_COHORT), ("b", RUN_COHORT)])
}

fn prepare_run(manifest: RunManifest, submissions: Vec<Submission>) -> (PreparedRun, RunManifest) {
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|submission| (submission.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(submissions, cohorts, manifest));
    let manifest = run.manifest.clone();
    let prepared = run.prepare().expect("run should prepare");
    (prepared, manifest)
}

fn prepare_base() -> (PreparedRun, RunManifest) {
    prepare_run(base_manifest(), two_submissions())
}

fn prepare_swapped_order() -> (PreparedRun, RunManifest) {
    let mut submissions = two_submissions();
    submissions.reverse();
    prepare_run(base_manifest(), submissions)
}

fn loaded_artifacts(manifest: &VersionManifest) -> Vec<LoadedArtifact> {
    let mut artifacts = vec![
        LoadedArtifact {
            role: LoadedArtifactRole::Encoder,
            artifact_id: manifest.encoder_artifact_id.clone(),
            artifact_sha256: manifest.encoder_artifact_sha256.clone(),
            version: "encoder-v1".to_owned(),
            preprocessing: None,
            pooling: None,
            device: None,
        },
        LoadedArtifact {
            role: LoadedArtifactRole::Scorer,
            artifact_id: "scorer-1".to_owned(),
            artifact_sha256: sha256_hex(b"scorer"),
            version: "scorer-v1".to_owned(),
            preprocessing: None,
            pooling: None,
            device: None,
        },
    ];
    if let Some(version) = manifest.calibration_version.as_ref() {
        artifacts.push(LoadedArtifact {
            role: LoadedArtifactRole::Calibration,
            artifact_id: "calibration-1".to_owned(),
            artifact_sha256: sha256_hex(b"calibration"),
            version: version.clone(),
            preprocessing: None,
            pooling: None,
            device: None,
        });
    }
    artifacts
}

fn artifact_for(prepared: &PreparedRun, manifest: &RunManifest) -> RunArtifact {
    let pair_ids: Vec<String> = prepared
        .exhaustive_pairs()
        .expect("exhaustive pair enumeration")
        .map(|pair| pair.pair_id)
        .collect();
    let observations: Vec<PairCoverageObservation> = pair_ids
        .iter()
        .cloned()
        .map(PairCoverageObservation::evaluated)
        .collect();
    let coverage = build_coverage_ledger(prepared, None, &observations, None)
        .expect("coverage ledger should build");

    let mut pairs = Vec::new();
    for pair in prepared
        .exhaustive_pairs()
        .expect("exhaustive pair enumeration")
    {
        let lexical = compare_submissions(pair.left, pair.right).expect("lexical comparison");
        let evidence = lexical.evidence_span_pairs(&pair.pair_id);
        let rank = pairs.len() as u64 + 1;
        pairs.push(PairRecord {
            pair_id: pair.pair_id.clone(),
            scope: prepared.scope().clone(),
            mode: *prepared.mode(),
            left_submission_id: pair.left.submission_id().to_owned(),
            right_submission_id: pair.right.submission_id().to_owned(),
            status: PairStatus::Evaluated,
            rank: Some(rank),
            tie_breaker: pair.pair_id.clone(),
            raw_similarity: Some(RawSimilarity {
                localized_match_strength: lexical.localized_match_strength,
                left_matched_coverage: lexical.left_matched_coverage,
                right_matched_coverage: lexical.right_matched_coverage,
                spatial_distribution: lexical.spatial_distribution,
                matched_chunk_pairs: lexical.matched_chunk_pairs,
                exact_match: lexical.exact_match,
            }),
            cohort_relative: Some(CohortRelative {
                anomaly_score: Some(0.25),
                percentile: Some(0.8),
                baseline: CohortBaseline {
                    kind: BaselineKind::Empirical,
                    version: "cohort-median-mad-v1".to_owned(),
                    independent_peer_pairs: 10,
                    estimator: "median-mad".to_owned(),
                    contaminated: false,
                    fallback: None,
                    small_cohort_caveat: false,
                },
                leave_cluster_out: true,
            }),
            risk: Some(RiskAssessment {
                estimate: RiskEstimate::Uncalibrated(UncalibratedRisk {
                    ordinal_score: 0.5,
                    caveat: "calibration_absent".to_owned(),
                    small_cohort_caveat: false,
                }),
                band: Some(RiskBand {
                    label: "medium".to_owned(),
                }),
                calibration_version: manifest.versions.calibration_version.clone(),
                threshold_policy_version: manifest.versions.threshold_policy_version.clone(),
                small_cohort_caveat: false,
            }),
            explanations: vec![AlternativeExplanation {
                kind: ExplanationKind::SharedSource,
                confidence: 0.5,
                registry_id: Some("registry-1".to_owned()),
                collaboration_id: None,
                evidence_ids: evidence
                    .iter()
                    .map(|entry| entry.evidence_id.clone())
                    .collect(),
                summary: "shared source explanation".to_owned(),
            }],
            explanation_status: ExplanationStatus::PartiallyExplained,
            evidence,
            reason_codes: Vec::new(),
            versions: vec![
                VersionRef {
                    component: VersionedComponent::Pipeline,
                    version: manifest.versions.pipeline_version.clone(),
                    artifact_id: None,
                    artifact_sha256: None,
                },
                VersionRef {
                    component: VersionedComponent::Encoder,
                    version: "encoder-v1".to_owned(),
                    artifact_id: Some(manifest.versions.encoder_artifact_id.clone()),
                    artifact_sha256: Some(manifest.versions.encoder_artifact_sha256.clone()),
                },
            ],
        });
    }

    let groups = vec![GroupSummary {
        group_id: "group-1".to_owned(),
        scope: prepared.scope().clone(),
        mode: *prepared.mode(),
        submission_ids: prepared
            .submissions()
            .iter()
            .map(|submission| submission.submission_id().to_owned())
            .collect(),
        evaluated_pair_ids: pairs.iter().map(|pair| pair.pair_id.clone()).collect(),
        common_source_warning: false,
        explanation_summary: Some("group summary".to_owned()),
        threshold_policy_version: manifest.versions.threshold_policy_version.clone(),
    }];

    RunArtifact {
        manifest: manifest.clone(),
        coverage,
        pairs,
        groups,
        exclusions: prepared.exclusions().to_vec(),
        audit_log: vec![AuditRecord {
            sequence: 1,
            actor_id: "core".to_owned(),
            action: AuditAction::RunCreated,
            target_id: Some(manifest.run_id.clone()),
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        }],
    }
}

struct Fixture {
    prepared: PreparedRun,
    manifest: RunManifest,
    loaded: Vec<LoadedArtifact>,
    provenance: ReplayProvenance,
    artifact: RunArtifact,
}

fn fixture_for(prepared: PreparedRun, manifest: RunManifest) -> Fixture {
    let loaded = loaded_artifacts(&manifest.versions);
    let provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &loaded).expect("provenance");
    let artifact = artifact_for(&prepared, &manifest);
    Fixture {
        prepared,
        manifest,
        loaded,
        provenance,
        artifact,
    }
}

fn base_fixture() -> Fixture {
    let (prepared, manifest) = prepare_base();
    fixture_for(prepared, manifest)
}

fn fixture_with(manifest: RunManifest, submissions: Vec<Submission>) -> Fixture {
    let (prepared, manifest) = prepare_run(manifest, submissions);
    fixture_for(prepared, manifest)
}

fn compare_variant(
    fixture: &Fixture,
    artifact: &RunArtifact,
) -> Result<ReplayComparison, DetectionError> {
    compare_run_artifacts(
        ReplayRunInput {
            prepared: &fixture.prepared,
            artifact: &fixture.artifact,
            provenance: &fixture.provenance,
            loaded_artifacts: &fixture.loaded,
        },
        ReplayRunInput {
            prepared: &fixture.prepared,
            artifact,
            provenance: &fixture.provenance,
            loaded_artifacts: &fixture.loaded,
        },
    )
}

fn compare_fixtures(left: &Fixture, right: &Fixture) -> Result<ReplayComparison, DetectionError> {
    compare_run_artifacts(
        ReplayRunInput {
            prepared: &left.prepared,
            artifact: &left.artifact,
            provenance: &left.provenance,
            loaded_artifacts: &left.loaded,
        },
        ReplayRunInput {
            prepared: &right.prepared,
            artifact: &right.artifact,
            provenance: &right.provenance,
            loaded_artifacts: &right.loaded,
        },
    )
}

fn expect_error<T>(result: Result<T, DetectionError>, code: &str) {
    match result {
        Ok(_) => panic!("expected error `{code}`"),
        Err(error) => {
            assert_eq!(error.code, code);
            assert!(!error.message.is_empty());
        }
    }
}

fn assert_lowercase_sha256(value: &str) {
    assert_eq!(value.len(), 64);
    assert!(
        value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
}

fn candidate_manifest() -> RunManifest {
    let mut manifest = base_manifest();
    manifest.mode = ComparisonMode::Candidate;
    manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
    manifest.versions.candidate_index_parameters = vec![param("ann", "unit")];
    manifest.candidate_policy = Some(CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        budget_pair_ceiling: Some(10),
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: Some(CandidateIndexSpec {
            version: "approx-index-1".to_owned(),
            parameters: vec![param("nprobe", "8"), param("ef", "64")],
        }),
    });
    manifest
}

fn assert_mismatch(
    fixture: &Fixture,
    mutated: &RunArtifact,
    class: ReplayMismatchClass,
    check: impl FnOnce(&ReplayComparison) -> bool,
) {
    let comparison = compare_variant(fixture, mutated).expect("variant comparison should run");
    assert!(!comparison.matched);
    assert!(check(&comparison), "expected check to fail for {class:?}");
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == class),
        "missing mismatch class {class:?}: {:?}",
        comparison.mismatches
    );
}

#[test]
fn effective_analysis_context_digest_is_canonical_and_separate_from_snapshot() {
    let (prepared, manifest) = prepare_base();
    let sealed = seal(input_with(
        two_submissions(),
        two_cohorts(),
        base_manifest(),
    ));
    let from_input = EffectiveAnalysisContext::from_input(&sealed).expect("context from input");
    let from_prepared = EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
        .expect("context from prepared");
    assert_eq!(from_input, from_prepared);

    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    let provenance = from_prepared.provenance();
    assert_eq!(provenance.version, ANALYSIS_CONTEXT_DOMAIN);
    assert_lowercase_sha256(&provenance.sha256);
    assert_ne!(provenance.sha256, snapshot);
    assert_eq!(from_prepared.digest(), provenance.sha256);
    provenance
        .verify(&from_prepared)
        .expect("analysis context provenance verifies");

    let mut wrong_version = provenance.clone();
    wrong_version.version = "homework-detector/analysis-context/v0".to_owned();
    expect_error(
        wrong_version.verify(&from_prepared),
        "analysis_context_mismatch",
    );
    let mut wrong_hash = provenance.clone();
    wrong_hash.sha256 = "0".repeat(64);
    expect_error(
        wrong_hash.verify(&from_prepared),
        "analysis_context_mismatch",
    );

    let mut manifest_a = base_manifest();
    manifest_a.collaboration_groups = vec![CollaborationGroup {
        collaboration_id: "collab-1".to_owned(),
        submission_ids: vec!["b".to_owned(), "a".to_owned()],
    }];
    manifest_a.shared_sources = vec![
        SharedSource {
            registry_id: "source-1".to_owned(),
            provenance: "common_library".to_owned(),
            cohort_id: RUN_COHORT.to_owned(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            files: vec![text_file("s1", b"shared source one")],
        },
        SharedSource {
            registry_id: "source-2".to_owned(),
            provenance: "template".to_owned(),
            cohort_id: RUN_COHORT.to_owned(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            files: vec![text_file("s2", b"shared source two")],
        },
    ];
    let mut manifest_b = manifest_a.clone();
    manifest_b.collaboration_groups[0].submission_ids = vec!["a".to_owned(), "b".to_owned()];
    manifest_b.shared_sources.reverse();
    let (prepared_a, sealed_a) = prepare_run(manifest_a, two_submissions());
    let mut reversed_submissions = two_submissions();
    reversed_submissions.reverse();
    let (prepared_b, sealed_b) = prepare_run(manifest_b, reversed_submissions);
    let digest_a = prepared_a.verify_input_snapshot_sha256().expect("digest a");
    let digest_b = prepared_b.verify_input_snapshot_sha256().expect("digest b");
    assert_eq!(digest_a, digest_b);
    let context_a =
        EffectiveAnalysisContext::from_prepared(&prepared_a, &sealed_a).expect("context a");
    let context_b =
        EffectiveAnalysisContext::from_prepared(&prepared_b, &sealed_b).expect("context b");
    assert_eq!(context_a, context_b);
    assert_eq!(context_a.digest(), context_b.digest());
    assert_ne!(context_a.digest(), from_prepared.digest());

    let mut collab_manifest = base_manifest();
    collab_manifest.collaboration_groups = vec![CollaborationGroup {
        collaboration_id: "collab-only".to_owned(),
        submission_ids: vec!["a".to_owned(), "b".to_owned()],
    }];
    let (collab_prepared, collab_sealed) = prepare_run(collab_manifest, two_submissions());
    let collab_digest = collab_prepared
        .verify_input_snapshot_sha256()
        .expect("collab snapshot");
    assert_eq!(collab_digest, snapshot);
    let collab_context = EffectiveAnalysisContext::from_prepared(&collab_prepared, &collab_sealed)
        .expect("collab context");
    assert_ne!(collab_context.digest(), from_prepared.digest());

    let mut language_submissions = two_submissions();
    language_submissions[1].language = Some("fr".to_owned());
    let (language_prepared, language_manifest) = prepare_run(base_manifest(), language_submissions);
    assert_eq!(
        language_prepared
            .verify_input_snapshot_sha256()
            .expect("language snapshot"),
        snapshot
    );
    let language_context =
        EffectiveAnalysisContext::from_prepared(&language_prepared, &language_manifest)
            .expect("language context");
    assert_ne!(language_context.digest(), from_prepared.digest());

    let mut content_submissions = two_submissions();
    content_submissions[1].files = vec![text_file("f1", b"different content body")];
    let (content_prepared, content_manifest) = prepare_run(base_manifest(), content_submissions);
    assert_ne!(
        content_prepared
            .verify_input_snapshot_sha256()
            .expect("content snapshot"),
        snapshot
    );
    let content_context =
        EffectiveAnalysisContext::from_prepared(&content_prepared, &content_manifest)
            .expect("content context");
    assert_eq!(content_context.digest(), from_prepared.digest());
}

#[test]
fn effective_analysis_context_changes_with_policy_versions_and_candidate_settings() {
    let template = seal(input_with(
        two_submissions(),
        two_cohorts(),
        base_manifest(),
    ));
    let baseline = EffectiveAnalysisContext::from_input(&template).expect("baseline context");

    let mut cases: Vec<(&str, homework_core::RunInput)> = Vec::new();
    let mut changed = template.clone();
    changed.manifest.versions.configuration_version = "configuration-2".to_owned();
    cases.push(("configuration", changed));

    let mut changed = template.clone();
    changed.manifest.versions.random_seed = 99;
    cases.push(("seed", changed));

    let mut changed = template.clone();
    changed.manifest.versions.pipeline_version = "pipeline-2".to_owned();
    cases.push(("pipeline", changed));

    let mut changed = template.clone();
    changed.manifest.versions.handoff_version = "handoff-2".to_owned();
    cases.push(("handoff", changed));

    let mut changed = template.clone();
    changed.manifest.versions.runtime_version = "runtime-2".to_owned();
    cases.push(("runtime", changed));

    let mut changed = template.clone();
    changed.manifest.versions.chunking_version = "chunking-2".to_owned();
    cases.push(("chunking", changed));

    let mut changed = template.clone();
    changed.manifest.versions.normalization_versions =
        vec!["normalization-2".to_owned(), "normalization-1".to_owned()];
    cases.push(("normalization", changed));

    let mut changed = template.clone();
    changed.manifest.versions.calibration_version = Some("calibration-2".to_owned());
    cases.push(("calibration", changed));

    let mut changed = template.clone();
    changed.manifest.versions.threshold_policy_version = "threshold-2".to_owned();
    cases.push(("threshold", changed));

    for (label, input) in cases {
        let context = EffectiveAnalysisContext::from_input(&input).expect("context");
        assert_ne!(
            context.digest(),
            baseline.digest(),
            "expected context digest to change for {label}"
        );
    }

    let candidate_template = seal(input_with(
        two_submissions(),
        two_cohorts(),
        candidate_manifest(),
    ));
    let candidate_base =
        EffectiveAnalysisContext::from_input(&candidate_template).expect("candidate context");
    assert_ne!(candidate_base.digest(), baseline.digest());

    let mut reordered = candidate_template.clone();
    let policy = reordered
        .manifest
        .candidate_policy
        .as_mut()
        .expect("policy");
    policy.signals.reverse();
    policy
        .approximate_index
        .as_mut()
        .expect("index")
        .parameters
        .reverse();
    reordered.manifest.versions.candidate_index_parameters = vec![param("ann", "unit")];
    let reordered_context =
        EffectiveAnalysisContext::from_input(&reordered).expect("reordered candidate context");
    assert_eq!(candidate_base, reordered_context);

    let mut budget = candidate_template.clone();
    budget
        .manifest
        .candidate_policy
        .as_mut()
        .expect("policy")
        .budget_pair_ceiling = Some(11);
    assert_ne!(
        EffectiveAnalysisContext::from_input(&budget)
            .expect("budget context")
            .digest(),
        candidate_base.digest()
    );

    let mut signals = candidate_template.clone();
    signals
        .manifest
        .candidate_policy
        .as_mut()
        .expect("policy")
        .signals
        .push(CandidateSignal::EncoderRetrieval);
    assert_ne!(
        EffectiveAnalysisContext::from_input(&signals)
            .expect("signals context")
            .digest(),
        candidate_base.digest()
    );

    let mut index_parameters = candidate_template.clone();
    index_parameters
        .manifest
        .candidate_policy
        .as_mut()
        .expect("policy")
        .approximate_index
        .as_mut()
        .expect("index")
        .parameters[0] = param("nprobe", "16");
    assert_ne!(
        EffectiveAnalysisContext::from_input(&index_parameters)
            .expect("index parameter context")
            .digest(),
        candidate_base.digest()
    );

    let mut index_version = candidate_template.clone();
    index_version.manifest.versions.candidate_index_version = Some("candidate-index-2".to_owned());
    assert_ne!(
        EffectiveAnalysisContext::from_input(&index_version)
            .expect("index version context")
            .digest(),
        candidate_base.digest()
    );

    let mut exhaustive = candidate_template.clone();
    exhaustive.manifest.mode = ComparisonMode::Exhaustive;
    exhaustive.manifest.candidate_policy = None;
    exhaustive.manifest.versions.candidate_index_version = None;
    exhaustive
        .manifest
        .versions
        .candidate_index_parameters
        .clear();
    assert_ne!(
        EffectiveAnalysisContext::from_input(&exhaustive)
            .expect("exhaustive context")
            .digest(),
        candidate_base.digest()
    );
}

#[test]
fn replay_provenance_binds_artifacts_and_verifies_manifest_matches() {
    let (prepared, manifest) = prepare_base();
    let loaded = loaded_artifacts(&manifest.versions);
    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    let provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &loaded).expect("provenance");
    assert_lowercase_sha256(&provenance.replay_provenance_sha256);
    assert_ne!(provenance.replay_provenance_sha256, snapshot);
    assert_ne!(
        provenance.replay_provenance_sha256,
        provenance.context.sha256
    );
    assert_eq!(
        provenance
            .artifacts
            .iter()
            .map(|a| a.role)
            .collect::<Vec<_>>(),
        vec![LoadedArtifactRole::Encoder, LoadedArtifactRole::Scorer]
    );
    provenance
        .verify_for_prepared(&prepared, &manifest, &loaded)
        .expect("prepared provenance verification");
    assert_eq!(
        replay_provenance_sha256(
            &snapshot,
            &manifest.versions,
            &provenance.context.sha256,
            &loaded,
        )
        .expect("replay digest helper"),
        provenance.replay_provenance_sha256
    );

    let mut reversed = loaded.clone();
    reversed.reverse();
    let reordered_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &reversed).expect("reordered");
    assert_eq!(reordered_provenance, provenance);
    reordered_provenance
        .verify(&snapshot, &manifest.versions, &reversed)
        .expect("unsorted loaded identities canonicalize");

    let mut duplicate_role = loaded.clone();
    duplicate_role.push(loaded[0].clone());
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &duplicate_role),
        "replay_artifact_duplicate_role",
    );

    let encoder_only: Vec<LoadedArtifact> = loaded
        .iter()
        .filter(|artifact| artifact.role != LoadedArtifactRole::Scorer)
        .cloned()
        .collect();
    let encoder_only_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &encoder_only)
            .expect("encoder-only provenance verifies without a scorer artifact");
    assert_eq!(
        encoder_only_provenance
            .artifacts
            .iter()
            .map(|artifact| artifact.role)
            .collect::<Vec<_>>(),
        vec![LoadedArtifactRole::Encoder]
    );

    let mut wrong_encoder = loaded.clone();
    for artifact in &mut wrong_encoder {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.artifact_id = "encoder-other".to_owned();
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &wrong_encoder),
        "replay_artifact_mismatch",
    );

    let mut wrong_encoder_hash = loaded.clone();
    for artifact in &mut wrong_encoder_hash {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.artifact_sha256 = sha256_hex(b"encoder-other");
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &wrong_encoder_hash),
        "replay_artifact_mismatch",
    );

    let mut tampered_hash = provenance.clone();
    tampered_hash.replay_provenance_sha256 = "0".repeat(64);
    expect_error(
        tampered_hash.verify_for_prepared(&prepared, &manifest, &loaded),
        "replay_provenance_mismatch",
    );
    let mut tampered_context = provenance.clone();
    tampered_context.context.sha256 = "0".repeat(64);
    expect_error(
        tampered_context.verify_for_prepared(&prepared, &manifest, &loaded),
        "replay_provenance_mismatch",
    );
    expect_error(
        provenance.verify(&"0".repeat(64), &manifest.versions, &loaded),
        "replay_snapshot_mismatch",
    );

    let mut scorer_changed = loaded.clone();
    for artifact in &mut scorer_changed {
        if artifact.role == LoadedArtifactRole::Scorer {
            artifact.artifact_sha256 = sha256_hex(b"scorer-other");
        }
    }
    expect_error(
        provenance.verify(&snapshot, &manifest.versions, &scorer_changed),
        "replay_artifact_mismatch",
    );

    let mut calibration_manifest = base_manifest();
    calibration_manifest.versions.calibration_version = Some("calibration-1".to_owned());
    let (calibration_prepared, calibration_manifest) =
        prepare_run(calibration_manifest, two_submissions());
    let calibration_loaded = loaded_artifacts(&calibration_manifest.versions);
    ReplayProvenance::from_prepared(
        &calibration_prepared,
        &calibration_manifest,
        &calibration_loaded,
    )
    .expect("calibration artifact verifies");
    let without_calibration: Vec<LoadedArtifact> = calibration_loaded
        .iter()
        .filter(|artifact| artifact.role != LoadedArtifactRole::Calibration)
        .cloned()
        .collect();
    expect_error(
        ReplayProvenance::from_prepared(
            &calibration_prepared,
            &calibration_manifest,
            &without_calibration,
        ),
        "replay_artifact_mismatch",
    );
    let mut wrong_calibration = calibration_loaded.clone();
    for artifact in &mut wrong_calibration {
        if artifact.role == LoadedArtifactRole::Calibration {
            artifact.version = "calibration-other".to_owned();
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(
            &calibration_prepared,
            &calibration_manifest,
            &wrong_calibration,
        ),
        "replay_artifact_mismatch",
    );

    let mut undeclared_calibration = loaded.clone();
    undeclared_calibration.push(LoadedArtifact {
        role: LoadedArtifactRole::Calibration,
        artifact_id: "calibration-1".to_owned(),
        artifact_sha256: sha256_hex(b"calibration"),
        version: "calibration-1".to_owned(),
        preprocessing: None,
        pooling: None,
        device: None,
    });
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &undeclared_calibration),
        "replay_artifact_mismatch",
    );

    let mut with_threshold = loaded.clone();
    with_threshold.push(LoadedArtifact {
        role: LoadedArtifactRole::Threshold,
        artifact_id: "threshold-1".to_owned(),
        artifact_sha256: sha256_hex(b"threshold"),
        version: manifest.versions.threshold_policy_version.clone(),
        preprocessing: None,
        pooling: None,
        device: None,
    });
    let threshold_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &with_threshold).expect("threshold");
    assert_eq!(
        threshold_provenance
            .artifacts
            .iter()
            .map(|artifact| artifact.role)
            .collect::<Vec<_>>(),
        vec![
            LoadedArtifactRole::Encoder,
            LoadedArtifactRole::Scorer,
            LoadedArtifactRole::Threshold
        ]
    );
    let mut wrong_threshold = with_threshold.clone();
    for artifact in &mut wrong_threshold {
        if artifact.role == LoadedArtifactRole::Threshold {
            artifact.version = "threshold-other".to_owned();
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &wrong_threshold),
        "replay_artifact_mismatch",
    );

    let base_context =
        EffectiveAnalysisContext::from_prepared(&prepared, &manifest).expect("base context");
    let mut encoder_manifest = base_manifest();
    encoder_manifest.versions.encoder_artifact_id = "encoder-2".to_owned();
    encoder_manifest.versions.encoder_artifact_sha256 = sha256_hex(b"encoder-2");
    encoder_manifest.versions.tokenizer_revision = "tokenizer-2".to_owned();
    let (encoder_prepared, encoder_manifest) = prepare_run(encoder_manifest, two_submissions());
    let encoder_loaded = loaded_artifacts(&encoder_manifest.versions);
    let encoder_context =
        EffectiveAnalysisContext::from_prepared(&encoder_prepared, &encoder_manifest)
            .expect("encoder context");
    let encoder_provenance =
        ReplayProvenance::from_prepared(&encoder_prepared, &encoder_manifest, &encoder_loaded)
            .expect("encoder provenance");
    assert_eq!(
        encoder_prepared
            .verify_input_snapshot_sha256()
            .expect("encoder snapshot"),
        snapshot
    );
    assert_eq!(encoder_context.digest(), base_context.digest());
    assert_ne!(
        encoder_provenance.replay_provenance_sha256,
        provenance.replay_provenance_sha256
    );
}

#[test]
fn replay_provenance_exposes_encoder_preprocessing_and_pooling_metadata() {
    let (prepared, manifest) = prepare_base();
    let base_loaded = loaded_artifacts(&manifest.versions);
    let mut loaded = base_loaded.clone();
    let encoder = loaded
        .iter_mut()
        .find(|artifact| artifact.role == LoadedArtifactRole::Encoder)
        .expect("fixture has an encoder artifact");
    encoder.preprocessing =
        Some("frozen-nfkc-casefold-whitespace-v1-no-instruction".to_owned());
    encoder.pooling = Some("l2-normalized-last-token-left-padding-v1".to_owned());

    let provenance = ReplayProvenance::from_prepared(&prepared, &manifest, &loaded)
        .expect("encoder metadata provenance verifies");
    let encoder_artifact = provenance
        .artifacts
        .iter()
        .find(|artifact| artifact.role == LoadedArtifactRole::Encoder)
        .expect("encoder artifact retained");
    assert_eq!(
        encoder_artifact.preprocessing.as_deref(),
        Some("frozen-nfkc-casefold-whitespace-v1-no-instruction")
    );
    assert_eq!(
        encoder_artifact.pooling.as_deref(),
        Some("l2-normalized-last-token-left-padding-v1")
    );
    assert_eq!(encoder_artifact.version, "encoder-v1");
    assert_eq!(
        encoder_artifact.artifact_sha256,
        manifest.versions.encoder_artifact_sha256
    );
    provenance
        .verify_for_prepared(&prepared, &manifest, &loaded)
        .expect("explicit metadata provenance verifies");

    let without_metadata = ReplayProvenance::from_prepared(&prepared, &manifest, &base_loaded)
        .expect("metadata-free provenance verifies");
    assert_ne!(
        provenance.replay_provenance_sha256,
        without_metadata.replay_provenance_sha256,
        "encoder preprocessing/pooling metadata must bind into replay provenance"
    );

    let mut changed_loaded = loaded.clone();
    for artifact in &mut changed_loaded {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.pooling = Some("other-pooling".to_owned());
        }
    }
    let changed_provenance = ReplayProvenance::from_prepared(&prepared, &manifest, &changed_loaded)
        .expect("changed metadata provenance verifies against its own digest");
    assert_ne!(
        provenance.replay_provenance_sha256,
        changed_provenance.replay_provenance_sha256
    );
    let artifact = artifact_for(&prepared, &manifest);
    expect_error(
        compare_run_artifacts(
            ReplayRunInput {
                prepared: &prepared,
                artifact: &artifact,
                provenance: &provenance,
                loaded_artifacts: &loaded,
            },
            ReplayRunInput {
                prepared: &prepared,
                artifact: &artifact,
                provenance: &changed_provenance,
                loaded_artifacts: &changed_loaded,
            },
        ),
        "replay_provenance_mismatch",
    );

    let mut tampered = provenance.clone();
    for artifact in &mut tampered.artifacts {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.preprocessing = Some("tampered-preprocessing".to_owned());
        }
    }
    expect_error(
        tampered.verify_for_prepared(&prepared, &manifest, &loaded),
        "replay_provenance_mismatch",
    );

    let mut half_metadata = loaded.clone();
    for artifact in &mut half_metadata {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.pooling = None;
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &half_metadata),
        "replay_artifact_invalid",
    );

    let mut non_encoder_metadata = loaded.clone();
    for artifact in &mut non_encoder_metadata {
        if artifact.role == LoadedArtifactRole::Scorer {
            artifact.preprocessing = Some("preprocessing".to_owned());
            artifact.pooling = Some("pooling".to_owned());
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &non_encoder_metadata),
        "replay_artifact_invalid",
    );
}

#[test]
fn lexical_only_replay_provenance_requires_no_loaded_model_artifacts() {
    let (prepared, manifest) = prepare_base();
    let no_artifacts: Vec<LoadedArtifact> = Vec::new();
    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    let provenance = ReplayProvenance::from_prepared(&prepared, &manifest, &no_artifacts)
        .expect("lexical-only provenance requires no fabricated artifacts");
    assert!(provenance.artifacts.is_empty());
    provenance
        .verify(&snapshot, &manifest.versions, &no_artifacts)
        .expect("lexical-only replay digest verifies");
    provenance
        .verify_for_prepared(&prepared, &manifest, &no_artifacts)
        .expect("lexical-only prepared provenance verifies");
    assert_eq!(
        replay_provenance_sha256(
            &snapshot,
            &manifest.versions,
            &provenance.context.sha256,
            &no_artifacts,
        )
        .expect("lexical-only replay digest helper"),
        provenance.replay_provenance_sha256
    );
    let artifact = artifact_for(&prepared, &manifest);
    let comparison = compare_run_artifacts(
        ReplayRunInput {
            prepared: &prepared,
            artifact: &artifact,
            provenance: &provenance,
            loaded_artifacts: &no_artifacts,
        },
        ReplayRunInput {
            prepared: &prepared,
            artifact: &artifact,
            provenance: &provenance,
            loaded_artifacts: &no_artifacts,
        },
    )
    .expect("lexical-only replay comparison");
    assert!(comparison.matched);
}

#[test]
fn provenance_verifies_manifest_policy_groups_membership_and_identifiers() {
    let mut manifest = candidate_manifest();
    manifest.collaboration_groups = vec![CollaborationGroup {
        collaboration_id: "collab-1".to_owned(),
        submission_ids: vec!["b".to_owned(), "a".to_owned()],
    }];
    manifest
        .candidate_policy
        .as_mut()
        .expect("policy")
        .approximate_index
        .as_mut()
        .expect("index")
        .parameters = vec![param("nprobe", "8"), param("ef", "64")];
    let (prepared, sealed) = prepare_run(manifest, two_submissions());
    let loaded = loaded_artifacts(&sealed.versions);
    let context = EffectiveAnalysisContext::from_prepared(&prepared, &sealed)
        .expect("prepared context verifies");
    let provenance = ReplayProvenance::from_prepared(&prepared, &sealed, &loaded)
        .expect("prepared provenance verifies");

    let mut reordered = sealed.clone();
    reordered.collaboration_groups[0].submission_ids.reverse();
    let policy = reordered.candidate_policy.as_mut().expect("policy");
    policy.signals.reverse();
    policy
        .approximate_index
        .as_mut()
        .expect("index")
        .parameters
        .reverse();
    let reordered_context = EffectiveAnalysisContext::from_prepared(&prepared, &reordered)
        .expect("canonical reorder verifies");
    assert_eq!(context, reordered_context);
    assert_eq!(context.digest(), reordered_context.digest());
    let reordered_provenance = ReplayProvenance::from_prepared(&prepared, &reordered, &loaded)
        .expect("canonical reordered manifest verifies provenance");
    assert_eq!(provenance, reordered_provenance);

    let mut tampered_policy = sealed.clone();
    tampered_policy
        .candidate_policy
        .as_mut()
        .expect("policy")
        .budget_pair_ceiling = Some(11);
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &tampered_policy),
        "analysis_context_invalid",
    );
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &tampered_policy, &loaded),
        "replay_provenance_mismatch",
    );
    expect_error(
        provenance.verify_for_prepared(&prepared, &tampered_policy, &loaded),
        "replay_provenance_mismatch",
    );

    let mut tampered_groups = sealed.clone();
    tampered_groups.collaboration_groups[0].collaboration_id = "collab-other".to_owned();
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &tampered_groups),
        "analysis_context_invalid",
    );
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &tampered_groups, &loaded),
        "replay_provenance_mismatch",
    );

    let mut duplicate_cohorts = sealed.clone();
    duplicate_cohorts.comparison_scope.cohort_ids =
        vec![RUN_COHORT.to_owned(), RUN_COHORT.to_owned()];
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &duplicate_cohorts),
        "analysis_context_invalid",
    );

    let mut extra_cohort = sealed.clone();
    extra_cohort
        .comparison_scope
        .cohort_ids
        .push("cohort-2".to_owned());
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &extra_cohort),
        "analysis_context_invalid",
    );

    let mut empty_identifier = sealed.clone();
    empty_identifier.run_id.clear();
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &empty_identifier),
        "analysis_context_invalid",
    );

    let mut wrong_mode = sealed.clone();
    wrong_mode.mode = ComparisonMode::Exhaustive;
    expect_error(
        EffectiveAnalysisContext::from_prepared(&prepared, &wrong_mode),
        "analysis_context_invalid",
    );
}

#[test]
fn effective_analysis_context_binds_author_grouping() {
    let (base_prepared, base_run_manifest) = prepare_base();
    let base_context =
        EffectiveAnalysisContext::from_prepared(&base_prepared, &base_run_manifest)
            .expect("base context");
    let base_snapshot = base_prepared
        .verify_input_snapshot_sha256()
        .expect("base snapshot");
    assert!(base_context.author_groups.is_empty());

    let mut grouped = two_submissions();
    grouped[0].author_key = Some("shared-author-key".to_owned());
    grouped[1].author_key = Some("shared-author-key".to_owned());
    let sealed_grouped = seal(input_with(grouped.clone(), two_cohorts(), base_manifest()));
    let from_input =
        EffectiveAnalysisContext::from_input(&sealed_grouped).expect("grouped input context");
    let (prepared, grouped_manifest) = prepare_run(base_manifest(), grouped);
    let from_prepared = EffectiveAnalysisContext::from_prepared(&prepared, &grouped_manifest)
        .expect("grouped prepared context");
    assert_eq!(from_input, from_prepared);
    assert_eq!(
        from_prepared.author_groups,
        vec![AuthorGroup {
            submission_ids: vec!["a".to_owned(), "b".to_owned()],
        }]
    );
    assert_eq!(
        prepared
            .verify_input_snapshot_sha256()
            .expect("grouped snapshot"),
        base_snapshot,
        "author grouping must not change the content snapshot digest"
    );
    assert_ne!(from_prepared.digest(), base_context.digest());

    let mut renamed = two_submissions();
    renamed[0].author_key = Some("other-author-key".to_owned());
    renamed[1].author_key = Some("other-author-key".to_owned());
    renamed.reverse();
    let (renamed_prepared, renamed_manifest) = prepare_run(base_manifest(), renamed);
    let renamed_context =
        EffectiveAnalysisContext::from_prepared(&renamed_prepared, &renamed_manifest)
            .expect("renamed context");
    assert_eq!(renamed_context, from_prepared);
    assert_eq!(renamed_context.digest(), from_prepared.digest());

    let mut ungrouped = two_submissions();
    ungrouped[0].author_key = None;
    ungrouped[1].author_key = Some(String::new());
    let (ungrouped_prepared, ungrouped_manifest) = prepare_run(base_manifest(), ungrouped);
    let ungrouped_context =
        EffectiveAnalysisContext::from_prepared(&ungrouped_prepared, &ungrouped_manifest)
            .expect("ungrouped context");
    assert_eq!(ungrouped_context.author_groups, Vec::new());
    assert_eq!(ungrouped_context.digest(), base_context.digest());
}

#[test]
fn replay_comparison_rejects_author_grouping_change_with_unchanged_content_digest() {
    let left = base_fixture();
    let mut grouped = two_submissions();
    grouped[0].author_key = Some("shared-author".to_owned());
    grouped[1].author_key = Some("shared-author".to_owned());
    let right = fixture_with(base_manifest(), grouped);
    assert_eq!(
        right
            .prepared
            .verify_input_snapshot_sha256()
            .expect("right snapshot"),
        left.prepared
            .verify_input_snapshot_sha256()
            .expect("left snapshot")
    );
    assert_ne!(
        right.provenance.context.sha256,
        left.provenance.context.sha256
    );
    expect_error(
        compare_fixtures(&left, &right),
        "replay_provenance_mismatch",
    );
}

#[test]
fn replay_provenance_binds_runtime_identity_into_digest_and_gate() {
    let fixture = base_fixture();
    let snapshot = fixture
        .prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    let context = EffectiveAnalysisContext::from_prepared(&fixture.prepared, &fixture.manifest)
        .expect("effective context");
    let unbound_digest = fixture.provenance.replay_provenance_sha256.clone();
    assert_eq!(fixture.provenance.runtime, None);
    assert_eq!(
        replay_provenance_sha256(
            &snapshot,
            &fixture.manifest.versions,
            &fixture.provenance.context.sha256,
            &fixture.loaded,
        )
        .expect("unbound replay digest helper"),
        unbound_digest,
    );

    let mut bound = fixture.provenance.clone();
    expect_error(bound.bind_runtime(""), "replay_artifact_invalid");
    bound
        .bind_runtime("python-runtime-3.12")
        .expect("bind runtime");
    assert_eq!(bound.runtime.as_deref(), Some("python-runtime-3.12"));
    assert_ne!(bound.replay_provenance_sha256, unbound_digest);
    assert_lowercase_sha256(&bound.replay_provenance_sha256);
    bound
        .verify(&snapshot, &fixture.manifest.versions, &fixture.loaded)
        .expect("bound provenance verifies");
    bound
        .verify_with_context(
            &snapshot,
            &fixture.manifest.versions,
            &context,
            &fixture.loaded,
        )
        .expect("bound provenance verifies with context");
    bound
        .verify_for_prepared(&fixture.prepared, &fixture.manifest, &fixture.loaded)
        .expect("bound provenance verifies for prepared run");
    expect_error(
        bound.bind_runtime("python-runtime-3.12"),
        "replay_provenance_mismatch",
    );

    let mut tampered_runtime = bound.clone();
    tampered_runtime.runtime = Some("python-runtime-other".to_owned());
    expect_error(
        tampered_runtime.verify(&snapshot, &fixture.manifest.versions, &fixture.loaded),
        "replay_provenance_mismatch",
    );
    let mut cleared_runtime = bound.clone();
    cleared_runtime.runtime = None;
    expect_error(
        cleared_runtime.verify(&snapshot, &fixture.manifest.versions, &fixture.loaded),
        "replay_provenance_mismatch",
    );

    let mut same_runtime = fixture.provenance.clone();
    same_runtime
        .bind_runtime("python-runtime-3.12")
        .expect("bind same runtime");
    let same_comparison = compare_run_artifacts(
        ReplayRunInput::new(
            &fixture.prepared,
            &fixture.artifact,
            &bound,
            &fixture.loaded,
        ),
        ReplayRunInput::new(
            &fixture.prepared,
            &fixture.artifact,
            &same_runtime,
            &fixture.loaded,
        ),
    )
    .expect("same runtime comparison");
    assert!(same_comparison.matched);
    assert!(same_comparison.handoff_metadata_match);
    assert!(same_comparison.handoff_components_match);
    assert!(same_comparison.pair_handoffs_match);

    let mut other_runtime = fixture.provenance.clone();
    other_runtime
        .bind_runtime("python-runtime-3.13")
        .expect("bind other runtime");
    expect_error(
        compare_run_artifacts(
            ReplayRunInput::new(
                &fixture.prepared,
                &fixture.artifact,
                &bound,
                &fixture.loaded,
            ),
            ReplayRunInput::new(
                &fixture.prepared,
                &fixture.artifact,
                &other_runtime,
                &fixture.loaded,
            ),
        ),
        "replay_provenance_mismatch",
    );
    expect_error(
        compare_run_artifacts(
            ReplayRunInput::new(
                &fixture.prepared,
                &fixture.artifact,
                &bound,
                &fixture.loaded,
            ),
            ReplayRunInput::new(
                &fixture.prepared,
                &fixture.artifact,
                &fixture.provenance,
                &fixture.loaded,
            ),
        ),
        "replay_provenance_mismatch",
    );
}

#[test]
fn replay_comparison_gate_rejects_provenance_and_version_mismatches() {
    let base = base_fixture();
    let self_comparison = compare_fixtures(&base, &base).expect("self comparison");
    assert!(self_comparison.matched);
    assert!(self_comparison.mismatches.is_empty());

    let mut collab_manifest = base_manifest();
    collab_manifest.collaboration_groups = vec![CollaborationGroup {
        collaboration_id: "collab-1".to_owned(),
        submission_ids: vec!["a".to_owned(), "b".to_owned()],
    }];
    let right = fixture_with(collab_manifest, two_submissions());
    assert_eq!(
        right
            .prepared
            .verify_input_snapshot_sha256()
            .expect("right snapshot"),
        base.prepared
            .verify_input_snapshot_sha256()
            .expect("left snapshot")
    );
    assert_ne!(
        right.provenance.context.sha256,
        base.provenance.context.sha256
    );
    expect_error(
        compare_fixtures(&base, &right),
        "replay_provenance_mismatch",
    );

    let mut language_submissions = two_submissions();
    language_submissions[1].language = Some("fr".to_owned());
    let right = fixture_with(base_manifest(), language_submissions);
    assert_eq!(
        right
            .prepared
            .verify_input_snapshot_sha256()
            .expect("language snapshot"),
        base.prepared
            .verify_input_snapshot_sha256()
            .expect("base snapshot"),
    );
    assert_ne!(
        right.provenance.context.sha256,
        base.provenance.context.sha256
    );
    expect_error(
        compare_fixtures(&base, &right),
        "replay_provenance_mismatch",
    );

    let mut content_submissions = two_submissions();
    content_submissions[1].files = vec![text_file("f1", b"different body content")];
    let right = fixture_with(base_manifest(), content_submissions);
    expect_error(
        compare_fixtures(&base, &right),
        "replay_provenance_mismatch",
    );

    let mut version_manifest = base_manifest();
    version_manifest.versions.pipeline_version = "pipeline-2".to_owned();
    version_manifest.versions.configuration_version = "configuration-2".to_owned();
    let right = fixture_with(version_manifest, two_submissions());
    expect_error(
        compare_fixtures(&base, &right),
        "replay_provenance_mismatch",
    );

    let mut scorer_b_loaded = base.loaded.clone();
    for artifact in &mut scorer_b_loaded {
        if artifact.role == LoadedArtifactRole::Scorer {
            artifact.artifact_sha256 = sha256_hex(b"scorer-b");
        }
    }
    let scorer_b_provenance =
        ReplayProvenance::from_prepared(&base.prepared, &base.manifest, &scorer_b_loaded)
            .expect("scorer b provenance");
    expect_error(
        compare_run_artifacts(
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &base.provenance,
                loaded_artifacts: &base.loaded,
            },
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &scorer_b_provenance,
                loaded_artifacts: &scorer_b_loaded,
            },
        ),
        "replay_provenance_mismatch",
    );

    let mut threshold_loaded = base.loaded.clone();
    threshold_loaded.push(LoadedArtifact {
        role: LoadedArtifactRole::Threshold,
        artifact_id: "threshold-1".to_owned(),
        artifact_sha256: sha256_hex(b"threshold"),
        version: base.manifest.versions.threshold_policy_version.clone(),
        preprocessing: None,
        pooling: None,
        device: None,
    });
    let threshold_provenance =
        ReplayProvenance::from_prepared(&base.prepared, &base.manifest, &threshold_loaded)
            .expect("threshold provenance");
    expect_error(
        compare_run_artifacts(
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &base.provenance,
                loaded_artifacts: &base.loaded,
            },
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &threshold_provenance,
                loaded_artifacts: &threshold_loaded,
            },
        ),
        "replay_provenance_mismatch",
    );

    let mut tampered = base.provenance.clone();
    tampered.replay_provenance_sha256 = "0".repeat(64);
    expect_error(
        compare_run_artifacts(
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &base.provenance,
                loaded_artifacts: &base.loaded,
            },
            ReplayRunInput {
                prepared: &base.prepared,
                artifact: &base.artifact,
                provenance: &tampered,
                loaded_artifacts: &base.loaded,
            },
        ),
        "replay_provenance_mismatch",
    );
}

#[test]
fn replay_comparison_detects_exact_structural_and_numeric_differences() {
    let fixture = base_fixture();
    assert!(
        !fixture.artifact.pairs[0].evidence.is_empty(),
        "fixture needs real lexical evidence"
    );

    let mut timestamp_changed = fixture.artifact.clone();
    timestamp_changed.audit_log[0].recorded_at = "2030-01-01T00:00:00Z".to_owned();
    let comparison = compare_variant(&fixture, &timestamp_changed).expect("timestamp comparison");
    assert!(comparison.matched, "audit timestamps are excluded");

    let mut within_tolerance = fixture.artifact.clone();
    within_tolerance.pairs[0]
        .raw_similarity
        .as_mut()
        .expect("raw similarity")
        .localized_match_strength += 5e-7;
    within_tolerance.pairs[0].explanations[0].confidence += 5e-7;
    within_tolerance.pairs[0]
        .cohort_relative
        .as_mut()
        .expect("cohort relative")
        .anomaly_score = Some(0.25 + 5e-7);
    {
        let estimate = &mut within_tolerance.pairs[0]
            .risk
            .as_mut()
            .expect("risk assessment")
            .estimate;
        if let RiskEstimate::Uncalibrated(risk) = estimate {
            risk.ordinal_score += 5e-7;
        }
    }
    let comparison = compare_variant(&fixture, &within_tolerance).expect("tolerance comparison");
    assert!(comparison.matched, "finite values within tolerance match");

    let mut numeric_out = fixture.artifact.clone();
    numeric_out.pairs[0]
        .raw_similarity
        .as_mut()
        .expect("raw similarity")
        .localized_match_strength += 2e-5;
    let comparison = compare_variant(&fixture, &numeric_out).expect("numeric mismatch comparison");
    assert!(!comparison.matched);
    assert!(!comparison.pair_raw_similarity_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::RawSimilarityNumeric)
    );

    let mut coverage_presence = fixture.artifact.clone();
    {
        let raw = coverage_presence.pairs[0]
            .raw_similarity
            .as_mut()
            .expect("raw similarity");
        raw.left_matched_coverage = match raw.left_matched_coverage {
            Some(_) => None,
            None => Some(0.0),
        };
    }
    let comparison =
        compare_variant(&fixture, &coverage_presence).expect("coverage presence comparison");
    assert!(!comparison.matched);
    assert!(!comparison.pair_raw_similarity_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::RawSimilarityNumeric)
    );

    let mut nonfinite = fixture.artifact.clone();
    {
        let estimate = &mut nonfinite.pairs[0]
            .risk
            .as_mut()
            .expect("risk assessment")
            .estimate;
        if let RiskEstimate::Uncalibrated(risk) = estimate {
            risk.ordinal_score = f64::NAN;
        }
    }
    let comparison = compare_variant(&fixture, &nonfinite).expect("non-finite comparison");
    assert!(!comparison.matched);
    assert!(!comparison.pair_risk_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::InvalidNumericValue)
    );

    let mut rank = fixture.artifact.clone();
    rank.pairs[0].rank = Some(2);
    assert_mismatch(
        &fixture,
        &rank,
        ReplayMismatchClass::PairRank,
        |comparison| !comparison.pair_ranks_match,
    );

    let mut tie_breaker = fixture.artifact.clone();
    tie_breaker.pairs[0].tie_breaker = "other".to_owned();
    assert_mismatch(
        &fixture,
        &tie_breaker,
        ReplayMismatchClass::PairTieBreaker,
        |comparison| !comparison.pair_tie_breakers_match,
    );

    let mut status = fixture.artifact.clone();
    status.pairs[0].status = PairStatus::NotEvaluated;
    assert_mismatch(
        &fixture,
        &status,
        ReplayMismatchClass::PairStatus,
        |comparison| !comparison.pair_statuses_match,
    );

    let mut reasons = fixture.artifact.clone();
    reasons.pairs[0].reason_codes = vec![CoverageReason::Budget];
    assert_mismatch(
        &fixture,
        &reasons,
        ReplayMismatchClass::PairReasonCodes,
        |comparison| !comparison.pair_reason_codes_match,
    );

    let mut evidence = fixture.artifact.clone();
    evidence.pairs[0].evidence[0].left.start_byte += 1;
    assert_mismatch(
        &fixture,
        &evidence,
        ReplayMismatchClass::Evidence,
        |comparison| !comparison.pair_evidence_match,
    );

    let mut explanations = fixture.artifact.clone();
    explanations.pairs[0].explanations[0].summary = "different".to_owned();
    assert_mismatch(
        &fixture,
        &explanations,
        ReplayMismatchClass::ExplanationExact,
        |comparison| !comparison.pair_explanations_match,
    );

    let mut explanation_status = fixture.artifact.clone();
    explanation_status.pairs[0].explanation_status = ExplanationStatus::Unexplained;
    assert_mismatch(
        &fixture,
        &explanation_status,
        ReplayMismatchClass::ExplanationStatus,
        |comparison| !comparison.pair_explanation_status_match,
    );

    let mut baseline = fixture.artifact.clone();
    baseline.pairs[0]
        .cohort_relative
        .as_mut()
        .expect("cohort relative")
        .baseline
        .version = "other-baseline".to_owned();
    assert_mismatch(
        &fixture,
        &baseline,
        ReplayMismatchClass::BaselineMetadata,
        |comparison| {
            !comparison.pair_cohort_relative_and_baseline_match
                && !comparison.baseline_metadata_match
        },
    );

    let mut risk_exact = fixture.artifact.clone();
    {
        let estimate = &mut risk_exact.pairs[0]
            .risk
            .as_mut()
            .expect("risk assessment")
            .estimate;
        if let RiskEstimate::Uncalibrated(risk) = estimate {
            risk.caveat = "different-caveat".to_owned();
        }
    }
    assert_mismatch(
        &fixture,
        &risk_exact,
        ReplayMismatchClass::RiskExact,
        |comparison| !comparison.pair_risk_match,
    );

    let mut versions = fixture.artifact.clone();
    versions.pairs[0].versions.clear();
    assert_mismatch(
        &fixture,
        &versions,
        ReplayMismatchClass::VersionReferences,
        |comparison| !comparison.pair_version_references_match,
    );

    let mut counts = fixture.artifact.clone();
    counts.coverage.evaluated_pairs += 1;
    assert_mismatch(
        &fixture,
        &counts,
        ReplayMismatchClass::CoverageCounts,
        |comparison| !comparison.coverage_counts_match,
    );

    let mut breakdown = fixture.artifact.clone();
    breakdown.coverage.not_evaluated_by_reason = vec![ReasonCount {
        reason: CoverageReason::Budget,
        count: 1,
    }];
    assert_mismatch(
        &fixture,
        &breakdown,
        ReplayMismatchClass::CoverageReasonBreakdown,
        |comparison| !comparison.coverage_reason_breakdown_match,
    );

    let mut coverage_metadata = fixture.artifact.clone();
    coverage_metadata.coverage.complete = !coverage_metadata.coverage.complete;
    assert_mismatch(
        &fixture,
        &coverage_metadata,
        ReplayMismatchClass::CoverageMetadata,
        |comparison| !comparison.coverage_metadata_match,
    );

    let mut groups = fixture.artifact.clone();
    groups.groups[0].common_source_warning = true;
    assert_mismatch(
        &fixture,
        &groups,
        ReplayMismatchClass::GroupSummary,
        |comparison| !comparison.group_summary_match,
    );

    let mut exclusions = fixture.artifact.clone();
    exclusions.exclusions.push(Exclusion {
        owner: ExclusionOwner::Submission("a".into()),
        file_id: Some("f1".to_owned()),
        reason: ExclusionReason::Other,
        message: "diagnostic".to_owned(),
    });
    assert_mismatch(
        &fixture,
        &exclusions,
        ReplayMismatchClass::Exclusions,
        |comparison| !comparison.exclusions_match,
    );

    let mut audit_sequence = fixture.artifact.clone();
    audit_sequence.audit_log[0].sequence = 2;
    assert_mismatch(
        &fixture,
        &audit_sequence,
        ReplayMismatchClass::AuditSequence,
        |comparison| !comparison.audit_sequence_match,
    );

    let mut audit_actor = fixture.artifact.clone();
    audit_actor.audit_log[0].actor_id = "other-actor".to_owned();
    assert_mismatch(
        &fixture,
        &audit_actor,
        ReplayMismatchClass::AuditActor,
        |comparison| !comparison.audit_actor_match,
    );

    let mut audit_action = fixture.artifact.clone();
    audit_action.audit_log[0].action = AuditAction::DetectionCompleted;
    assert_mismatch(
        &fixture,
        &audit_action,
        ReplayMismatchClass::AuditActionTarget,
        |comparison| !comparison.audit_action_and_target_match,
    );
}

#[test]
fn replay_comparison_checks_pair_order_and_identifiers() {
    let submissions = vec![
        submission("a", vec![text_file("f1", b"alpha shared evidence body")]),
        submission(
            "b",
            vec![text_file("f1", b"beta alpha shared evidence body")],
        ),
        submission("c", vec![text_file("f1", b"gamma unrelated content body")]),
    ];
    let (prepared, manifest) = prepare_run(base_manifest(), submissions);
    let fixture = fixture_for(prepared, manifest);
    assert!(fixture.artifact.pairs.len() >= 2);

    let mut reordered = fixture.artifact.clone();
    reordered.pairs.swap(0, 1);
    let comparison = compare_variant(&fixture, &reordered).expect("order comparison");
    assert!(!comparison.matched);
    assert!(!comparison.pair_set_and_ordering_match);
    assert!(comparison.pair_identifiers_match);
    assert!(
        comparison
            .mismatches
            .iter()
            .any(|mismatch| mismatch.class == ReplayMismatchClass::PairSetOrdering)
    );

    let mut renamed = fixture.artifact.clone();
    renamed.pairs[0].pair_id = "mutated-pair-id".to_owned();
    assert_mismatch(
        &fixture,
        &renamed,
        ReplayMismatchClass::PairIdentifiers,
        |comparison| !comparison.pair_identifiers_match,
    );
}

#[test]
fn replay_numeric_helpers_apply_combined_tolerance_and_reject_non_finite() {
    // Combined rule: |a - b| <= 1e-6 + 1e-5 * max(|a|, |b|).
    assert!(f64_within_tolerance(0.0, 1e-6));
    assert!(f64_within_tolerance(0.0, 1e-6 + 1e-12));
    assert!(!f64_within_tolerance(0.0, 1.1e-6));
    assert!(f64_within_tolerance(100.0, 100.001));
    assert!(!f64_within_tolerance(100.0, 100.0011));
    assert!(f64_within_tolerance(-100.0, -100.001));
    assert!(!f64_within_tolerance(-100.0, -100.0011));
    assert!(!f64_within_tolerance(f64::NAN, f64::NAN));
    assert!(!f64_within_tolerance(f64::INFINITY, f64::INFINITY));
    assert!(!f64_within_tolerance(0.0, f64::NEG_INFINITY));

    assert!(f32_within_tolerance(0.0, 5e-7));
    assert!(!f32_within_tolerance(0.0, 1.1e-6));
    assert!(f32_within_tolerance(100.0, 100.0005));
    assert!(!f32_within_tolerance(100.0, 100.01));
    assert!(!f32_within_tolerance(f32::NAN, f32::NAN));
    assert!(!f32_within_tolerance(f32::INFINITY, f32::INFINITY));

    assert!(f64_slice_within_tolerance(&[0.0, 1.0], &[5e-7, 1.0 + 1e-6]));
    assert!(!f64_slice_within_tolerance(&[0.0], &[0.0, 1.0]));
    assert!(f32_slice_within_tolerance(
        &[0.1, 0.2],
        &[0.1 + 5e-7, 0.2 + 5e-7]
    ));
    assert!(!f32_slice_within_tolerance(&[0.1, 0.2], &[0.2, 0.1]));
    assert!(!f32_slice_within_tolerance(&[0.0], &[1.0]));

    assert!(optional_f64_within_tolerance(None, None));
    assert!(optional_f64_within_tolerance(Some(0.25), Some(0.25 + 1e-7)));
    assert!(!optional_f64_within_tolerance(Some(0.25), None));
    assert!(!optional_f64_within_tolerance(Some(0.25), Some(f64::NAN)));

    assert!(exact_equal(&Side::Left, &Side::Left));
    assert!(!exact_equal(&Side::Left, &Side::Right));
    assert!(exact_equal("abc", "abc"));
    assert!(!exact_equal("abc", "abd"));
    assert!(embedding_vectors_match(&[0.1, 0.2], &[0.1 + 5e-7, 0.2]));
    assert!(!embedding_vectors_match(&[0.1, 0.2], &[0.2, 0.1]));
}

#[test]
fn encoding_comparison_checks_provenance_order_length_and_tolerance() {
    let artifact_sha = sha256_hex(b"encoder");
    let left = EncodingResult {
        artifact_id: "encoder-1".to_owned(),
        artifact_sha256: artifact_sha.clone(),
        embeddings: vec![
            Embedding {
                chunk_id: "chunk-a".to_owned(),
                vector: vec![0.1, 0.2],
            },
            Embedding {
                chunk_id: "chunk-b".to_owned(),
                vector: vec![0.3],
            },
        ],
    };
    let mut right = left.clone();
    right.embeddings[0].vector[0] += 5e-7;
    right.embeddings[1].vector[0] += 1e-6;
    let comparison = compare_encoding_results(&left, &right);
    assert!(comparison.matched);

    let mut out_of_tolerance = right.clone();
    out_of_tolerance.embeddings[0].vector[0] += 0.001;
    let comparison = compare_encoding_results(&left, &out_of_tolerance);
    assert!(!comparison.matched);
    assert!(!comparison.numeric_values_match);
    assert!(!comparison.invalid_non_finite);

    let mut non_finite = right.clone();
    non_finite.embeddings[0].vector[1] = f32::NAN;
    let comparison = compare_encoding_results(&left, &non_finite);
    assert!(!comparison.matched);
    assert!(!comparison.numeric_values_match);
    assert!(comparison.invalid_non_finite);

    let mut chunk_id = right.clone();
    chunk_id.embeddings[0].chunk_id = "chunk-x".to_owned();
    let comparison = compare_encoding_results(&left, &chunk_id);
    assert!(!comparison.matched);
    assert!(!comparison.chunk_identifiers_match);
    assert_eq!(comparison.mismatched_chunk_id.as_deref(), Some("chunk-a"));

    let mut vector_length = right.clone();
    vector_length.embeddings[0].vector.push(0.4);
    let comparison = compare_encoding_results(&left, &vector_length);
    assert!(!comparison.matched);
    assert!(!comparison.vector_lengths_match);

    let mut reordered = right.clone();
    reordered.embeddings.swap(0, 1);
    let comparison = compare_encoding_results(&left, &reordered);
    assert!(!comparison.matched);
    assert!(!comparison.chunk_identifiers_match);

    let mut provenance = right.clone();
    provenance.artifact_sha256 = sha256_hex(b"encoder-other");
    let comparison = compare_encoding_results(&left, &provenance);
    assert!(!comparison.matched);
    assert!(!comparison.artifact_identity_match);

    let mut malformed = right.clone();
    malformed.artifact_sha256 = "NOT-A-SHA".to_owned();
    let mut malformed_left = left.clone();
    malformed_left.artifact_sha256 = "NOT-A-SHA".to_owned();
    let comparison = compare_encoding_results(&malformed_left, &malformed);
    assert!(!comparison.matched);
    assert!(!comparison.artifact_identity_match);
}

#[test]
fn dataset_pair_join_maps_oriented_rows_and_matches_exhaustive_pair_identity() {
    let (prepared, _manifest) = prepare_base();
    let expected_pair = prepared
        .exhaustive_pairs()
        .expect("exhaustive pairs")
        .next()
        .expect("one pair");
    let expected_pair_id = expected_pair.pair_id.clone();
    let rows = vec![
        DatasetExchangeRow {
            example_id: "example-forward".to_owned(),
            left_id: "a".to_owned(),
            right_id: "b".to_owned(),
            label: Label::CopyingPositive,
            split: DatasetSplit::Train,
            source_group_id: "group-1".to_owned(),
        },
        DatasetExchangeRow {
            example_id: "example-reversed".to_owned(),
            left_id: "b".to_owned(),
            right_id: "a".to_owned(),
            label: Label::SharedSourceNegative,
            split: DatasetSplit::Calibration,
            source_group_id: "group-1".to_owned(),
        },
    ];
    let join = DatasetPairJoin::from_prepared(&prepared, &rows).expect("join");
    assert_eq!(join.len(), 2);
    assert_eq!(
        join.pair_id_for_example("example-forward")
            .expect("forward id"),
        expected_pair_id
    );
    assert_eq!(
        join.pair_id_for_example("example-reversed")
            .expect("reversed id"),
        expected_pair_id
    );

    let forward = join.entry("example-forward").expect("forward entry");
    assert!(!forward.reversed());
    assert_eq!(
        forward.canonical_side_for_exchange_side(Side::Left),
        Side::Left
    );
    assert_eq!(
        forward.canonical_side_for_exchange_side(Side::Right),
        Side::Right
    );
    assert_eq!(forward.exchange_submission_id(Side::Left), "a");
    assert_eq!(forward.canonical_submission_id(Side::Right), "b");

    let reversed = join.entry("example-reversed").expect("reversed entry");
    assert!(reversed.reversed());
    assert_eq!(
        reversed.canonical_side_for_exchange_side(Side::Left),
        Side::Right
    );
    assert_eq!(
        reversed.canonical_side_for_exchange_side(Side::Right),
        Side::Left
    );
    assert_eq!(
        reversed.exchange_side_for_canonical_side(Side::Left),
        Side::Right
    );
    assert_eq!(reversed.exchange_submission_id(Side::Left), "b");
    assert_eq!(reversed.canonical_submission_id(Side::Left), "a");

    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    join.verify_scope(&snapshot, RUN_ASSIGNMENT, &[RUN_COHORT.to_owned()])
        .expect("scope verifies");
    join.verify_scope(
        &snapshot,
        RUN_ASSIGNMENT,
        &[RUN_COHORT.to_owned(), RUN_COHORT.to_owned()],
    )
    .expect("cohort set canonicalizes duplicates");
    join.verify_prepared_scope(&prepared)
        .expect("prepared scope verifies");
    assert_eq!(
        join.canonical_side_for_exchange_side("example-reversed", Side::Left)
            .expect("side"),
        Side::Right
    );
    assert_eq!(
        join.exchange_side_for_canonical_side("example-reversed", Side::Left)
            .expect("side"),
        Side::Right
    );
    assert_eq!(
        join.presentation_submission_id("example-reversed", Side::Left)
            .expect("id"),
        "b"
    );
    assert_eq!(
        join.canonical_submission_id("example-reversed", Side::Left)
            .expect("id"),
        "a"
    );

    let (swapped_prepared, _swapped_manifest) = prepare_swapped_order();
    assert_eq!(
        swapped_prepared
            .verify_input_snapshot_sha256()
            .expect("swapped digest"),
        snapshot
    );
    let swapped_expected = swapped_prepared
        .exhaustive_pairs()
        .expect("swapped pairs")
        .next()
        .expect("swapped pair")
        .pair_id;
    assert_eq!(swapped_expected, expected_pair_id);
    let swapped_join =
        DatasetPairJoin::from_prepared(&swapped_prepared, &rows).expect("swapped join");
    assert_eq!(
        swapped_join
            .pair_id_for_example("example-reversed")
            .expect("swapped reversed id"),
        expected_pair_id
    );

    let (candidate_prepared, _candidate_manifest) =
        prepare_run(candidate_manifest(), two_submissions());
    let candidate_pair_id = eligible_pair_ids(&candidate_prepared)
        .next()
        .expect("candidate pair");
    let candidate_join =
        DatasetPairJoin::from_prepared(&candidate_prepared, &rows[..1]).expect("candidate join");
    assert_eq!(
        candidate_join
            .pair_id_for_example("example-forward")
            .expect("candidate id"),
        candidate_pair_id
    );

    assert_eq!(DatasetSplit::Train.as_str(), "train");
    assert_eq!(DatasetSplit::Calibration.as_str(), "calibration");
    assert_eq!(DatasetSplit::Test.as_str(), "test");
}

#[test]
fn dataset_pair_join_remaps_reversed_evidence_after_file_verification() {
    let (prepared, _manifest) = prepare_base();
    let pair_id = prepared
        .exhaustive_pairs()
        .expect("exhaustive pairs")
        .next()
        .expect("pair")
        .pair_id;
    let lexical = compare_submissions(&prepared.submissions()[0], &prepared.submissions()[1])
        .expect("lexical comparison");
    let canonical_evidence = lexical.evidence_span_pairs(&pair_id);
    assert!(!canonical_evidence.is_empty());
    let evidence = canonical_evidence[0].clone();

    let forward_row = DatasetExchangeRow {
        example_id: "example-forward".to_owned(),
        left_id: "a".to_owned(),
        right_id: "b".to_owned(),
        label: Label::CopyingPositive,
        split: DatasetSplit::Train,
        source_group_id: "group-1".to_owned(),
    };
    let reversed_row = DatasetExchangeRow {
        example_id: "example-reversed".to_owned(),
        left_id: "b".to_owned(),
        right_id: "a".to_owned(),
        label: Label::CopyingPositive,
        split: DatasetSplit::Test,
        source_group_id: "group-1".to_owned(),
    };
    let join =
        DatasetPairJoin::from_prepared(&prepared, &[forward_row, reversed_row]).expect("join");

    let forward_verified = join
        .verify_canonical_evidence("example-forward", &evidence)
        .expect("forward evidence verifies");
    assert_eq!(forward_verified.pair_id, pair_id);
    assert_eq!(forward_verified.left.canonical_side, Side::Left);
    assert_eq!(forward_verified.left.exchange_side, Side::Left);
    assert_eq!(forward_verified.left.submission_id, "a");
    assert_eq!(forward_verified.right.canonical_side, Side::Right);
    assert_eq!(forward_verified.right.exchange_side, Side::Right);
    assert_eq!(forward_verified.right.submission_id, "b");
    assert_eq!(forward_verified.left.file_id, "f1");
    assert_eq!(
        forward_verified.left.content_sha256,
        evidence.left.content_sha256
    );
    assert_eq!(
        join.remap_canonical_evidence_for_presentation("example-forward", &evidence)
            .expect("forward remap"),
        evidence
    );

    let reversed_verified = join
        .verify_canonical_evidence("example-reversed", &evidence)
        .expect("reversed evidence verifies");
    assert_eq!(reversed_verified.left.canonical_side, Side::Left);
    assert_eq!(reversed_verified.left.exchange_side, Side::Right);
    assert_eq!(reversed_verified.left.submission_id, "a");
    assert_eq!(reversed_verified.right.canonical_side, Side::Right);
    assert_eq!(reversed_verified.right.exchange_side, Side::Left);
    assert_eq!(reversed_verified.right.submission_id, "b");

    let presentation = join
        .remap_canonical_evidence_for_presentation("example-reversed", &evidence)
        .expect("reversed remap");
    assert_eq!(presentation.evidence_id, evidence.evidence_id);
    assert_eq!(presentation.annotations, evidence.annotations);
    assert_eq!(presentation.left.side, Side::Left);
    assert_eq!(presentation.right.side, Side::Right);
    assert_eq!(presentation.left.file_id, evidence.right.file_id);
    assert_eq!(
        presentation.left.content_sha256,
        evidence.right.content_sha256
    );
    assert_eq!(presentation.left.start_byte, evidence.right.start_byte);
    assert_eq!(presentation.left.end_byte, evidence.right.end_byte);
    assert_eq!(
        presentation.left.excerpt_sha256,
        evidence.right.excerpt_sha256
    );
    assert_eq!(presentation.right.file_id, evidence.left.file_id);
    assert_eq!(
        presentation.right.content_sha256,
        evidence.left.content_sha256
    );
    assert_eq!(presentation.right.start_byte, evidence.left.start_byte);
    assert_eq!(presentation.right.end_byte, evidence.left.end_byte);
    assert_eq!(
        presentation.right.excerpt_sha256,
        evidence.left.excerpt_sha256
    );

    let resolved = join
        .resolve_exchange_span(
            "example-reversed",
            Side::Left,
            &evidence.right.file_id,
            &evidence.right.content_sha256,
        )
        .expect("exchange span resolves");
    assert_eq!(resolved.canonical_side, Side::Right);
    assert_eq!(resolved.submission_id, "b");
    assert_eq!(resolved.pair_id, pair_id);

    let resolved_forward = join
        .resolve_exchange_span(
            "example-forward",
            Side::Left,
            &evidence.left.file_id,
            &evidence.left.content_sha256,
        )
        .expect("forward exchange span resolves");
    assert_eq!(resolved_forward.canonical_side, Side::Left);
    assert_eq!(resolved_forward.submission_id, "a");
}

#[test]
fn dataset_pair_join_rejects_invalid_rows_scope_and_unverified_evidence() {
    let (prepared, _manifest) = prepare_base();
    let valid_row = DatasetExchangeRow {
        example_id: "example-1".to_owned(),
        left_id: "a".to_owned(),
        right_id: "b".to_owned(),
        label: Label::UnrelatedNegative,
        split: DatasetSplit::Train,
        source_group_id: "group-1".to_owned(),
    };
    let join =
        DatasetPairJoin::from_prepared(&prepared, std::slice::from_ref(&valid_row)).expect("join");

    let mut duplicate = valid_row.clone();
    duplicate.left_id = "a".to_owned();
    duplicate.right_id = "b".to_owned();
    expect_error(
        DatasetPairJoin::from_prepared(&prepared, &[valid_row.clone(), duplicate]),
        "dataset_join_duplicate_example",
    );
    let mut unknown_submission = valid_row.clone();
    unknown_submission.example_id = "example-unknown".to_owned();
    unknown_submission.left_id = "missing".to_owned();
    expect_error(
        DatasetPairJoin::from_prepared(&prepared, &[unknown_submission]),
        "dataset_join_submission_not_found",
    );
    let mut self_pair = valid_row.clone();
    self_pair.right_id = self_pair.left_id.clone();
    expect_error(
        DatasetPairJoin::from_prepared(&prepared, &[self_pair]),
        "dataset_join_self_pair",
    );
    for bad_row in [
        DatasetExchangeRow {
            example_id: String::new(),
            ..valid_row.clone()
        },
        DatasetExchangeRow {
            left_id: String::new(),
            ..valid_row.clone()
        },
        DatasetExchangeRow {
            right_id: String::new(),
            ..valid_row.clone()
        },
        DatasetExchangeRow {
            source_group_id: String::new(),
            ..valid_row.clone()
        },
    ] {
        expect_error(
            DatasetPairJoin::from_prepared(&prepared, &[bad_row]),
            "dataset_join_invalid_row",
        );
    }

    expect_error(
        join.pair_id_for_example("missing-example"),
        "dataset_join_example_not_found",
    );
    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    expect_error(
        join.verify_scope(&"0".repeat(64), RUN_ASSIGNMENT, &[RUN_COHORT.to_owned()]),
        "dataset_join_scope_mismatch",
    );
    expect_error(
        join.verify_scope(&snapshot, "assignment-other", &[RUN_COHORT.to_owned()]),
        "dataset_join_scope_mismatch",
    );
    expect_error(
        join.verify_scope(&snapshot, RUN_ASSIGNMENT, &["cohort-other".to_owned()]),
        "dataset_join_scope_mismatch",
    );
    expect_error(
        join.verify_scope(&snapshot, RUN_ASSIGNMENT, &[]),
        "dataset_join_scope_mismatch",
    );

    let pair_id = join
        .pair_id_for_example("example-1")
        .expect("pair id")
        .to_owned();
    let lexical = compare_submissions(&prepared.submissions()[0], &prepared.submissions()[1])
        .expect("lexical comparison");
    let evidence = lexical
        .evidence_span_pairs(&pair_id)
        .into_iter()
        .next()
        .expect("evidence");
    join.verify_canonical_evidence("example-1", &evidence)
        .expect("valid evidence verifies");

    let mut hashless = evidence.clone();
    hashless.left.content_sha256 = String::new();
    expect_error(
        join.verify_canonical_evidence("example-1", &hashless),
        "dataset_join_evidence_rejected",
    );
    expect_error(
        join.remap_canonical_evidence_for_presentation("example-1", &hashless),
        "dataset_join_evidence_rejected",
    );
    expect_error(
        join.resolve_exchange_span(
            "example-1",
            Side::Left,
            &hashless.left.file_id,
            &hashless.left.content_sha256,
        ),
        "dataset_join_evidence_rejected",
    );

    let mut fileless = evidence.clone();
    fileless.left.file_id = String::new();
    expect_error(
        join.verify_canonical_evidence("example-1", &fileless),
        "dataset_join_evidence_rejected",
    );

    let mut missing_file = evidence.clone();
    missing_file.left.file_id = "missing-file".to_owned();
    expect_error(
        join.verify_canonical_evidence("example-1", &missing_file),
        "dataset_join_evidence_rejected",
    );

    let mut uppercase_hash = evidence.clone();
    uppercase_hash.left.content_sha256 = "A".repeat(64);
    expect_error(
        join.verify_canonical_evidence("example-1", &uppercase_hash),
        "dataset_join_evidence_rejected",
    );

    let mut wrong_hash = evidence.clone();
    wrong_hash.left.content_sha256 = sha256_hex(b"different file content");
    expect_error(
        join.verify_canonical_evidence("example-1", &wrong_hash),
        "dataset_join_evidence_rejected",
    );

    let mut wrong_side = evidence.clone();
    wrong_side.left.side = Side::Right;
    expect_error(
        join.verify_canonical_evidence("example-1", &wrong_side),
        "dataset_join_evidence_rejected",
    );
    expect_error(
        join.remap_canonical_evidence_for_presentation("example-1", &wrong_side),
        "dataset_join_evidence_rejected",
    );

    let mut wrong_evidence_id = evidence.clone();
    wrong_evidence_id.evidence_id = "0".repeat(64);
    expect_error(
        join.verify_canonical_evidence("example-1", &wrong_evidence_id),
        "dataset_join_evidence_rejected",
    );

    let mut wrong_view = evidence.clone();
    wrong_view.left.view.view_id = "other-view".to_owned();
    wrong_view.right.view.view_id = "other-view".to_owned();
    expect_error(
        join.verify_canonical_evidence("example-1", &wrong_view),
        "dataset_join_evidence_rejected",
    );

    let mut excerpt_mismatch = evidence.clone();
    excerpt_mismatch.left.excerpt_byte_length += 1;
    expect_error(
        join.verify_canonical_evidence("example-1", &excerpt_mismatch),
        "dataset_join_evidence_rejected",
    );

    let mut malformed_excerpt_hash = evidence.clone();
    malformed_excerpt_hash.left.excerpt_sha256 = "NOT-A-SHA".to_owned();
    expect_error(
        join.verify_canonical_evidence("example-1", &malformed_excerpt_hash),
        "dataset_join_evidence_rejected",
    );

    let mut mixed_provenance = evidence.clone();
    mixed_provenance.left.provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id: evidence.left.file_id.clone(),
        content_sha256: evidence.left.content_sha256.clone(),
    });
    expect_error(
        join.verify_canonical_evidence("example-1", &mixed_provenance),
        "dataset_join_evidence_rejected",
    );

    let mut partial_raw_file = evidence.clone();
    partial_raw_file.left.provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id: evidence.left.file_id.clone(),
        content_sha256: evidence.left.content_sha256.clone(),
    });
    partial_raw_file.right.provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id: evidence.right.file_id.clone(),
        content_sha256: evidence.right.content_sha256.clone(),
    });
    expect_error(
        join.verify_canonical_evidence("example-1", &partial_raw_file),
        "dataset_join_evidence_rejected",
    );

    let mut zero_range = evidence.clone();
    zero_range.left.start_byte = zero_range.left.end_byte;
    expect_error(
        join.verify_canonical_evidence("example-1", &zero_range),
        "dataset_join_evidence_rejected",
    );

    let mut past_end = evidence.clone();
    past_end.left.end_byte = past_end.left.end_byte.saturating_add(1_000_000);
    expect_error(
        join.verify_canonical_evidence("example-1", &past_end),
        "dataset_join_evidence_rejected",
    );

    let mut reversed_row = valid_row;
    reversed_row.example_id = "example-reversed".to_owned();
    reversed_row.left_id = "b".to_owned();
    reversed_row.right_id = "a".to_owned();
    let reversed_join =
        DatasetPairJoin::from_prepared(&prepared, &[reversed_row]).expect("reversed join");
    expect_error(
        reversed_join.resolve_exchange_span(
            "example-reversed",
            Side::Left,
            &evidence.left.file_id,
            &evidence.left.content_sha256,
        ),
        "dataset_join_evidence_rejected",
    );
    reversed_join
        .resolve_exchange_span(
            "example-reversed",
            Side::Left,
            &evidence.right.file_id,
            &evidence.right.content_sha256,
        )
        .expect("presentation side resolves against reverse submission");
}

#[test]
fn replay_provenance_binds_resolved_pretrained_device() {
    let (prepared, manifest) = prepare_base();
    let snapshot = prepared
        .verify_input_snapshot_sha256()
        .expect("snapshot verification");
    let context_provenance = EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
        .expect("analysis context builds")
        .provenance();

    let mut cpu_loaded = loaded_artifacts(&manifest.versions);
    for artifact in &mut cpu_loaded {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.device = Some("cpu".to_owned());
        }
    }
    let cpu_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &cpu_loaded).expect("cpu provenance");
    assert_lowercase_sha256(&cpu_provenance.replay_provenance_sha256);
    assert_eq!(
        cpu_provenance
            .artifacts
            .iter()
            .find(|artifact| artifact.role == LoadedArtifactRole::Encoder)
            .and_then(|artifact| artifact.device.as_deref()),
        Some("cpu")
    );
    cpu_provenance
        .verify_for_prepared(&prepared, &manifest, &cpu_loaded)
        .expect("matching device provenance verifies");

    assert_eq!(
        prepared
            .verify_input_snapshot_sha256()
            .expect("snapshot verification"),
        snapshot,
        "resolved device must not change the content snapshot digest"
    );
    assert_eq!(
        EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
            .expect("analysis context builds")
            .provenance(),
        context_provenance,
        "resolved device must not change the analysis-context digest"
    );

    let mut no_device_loaded = cpu_loaded.clone();
    for artifact in &mut no_device_loaded {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.device = None;
        }
    }
    let no_device_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &no_device_loaded)
            .expect("device-absent provenance");
    assert_ne!(
        cpu_provenance.replay_provenance_sha256,
        no_device_provenance.replay_provenance_sha256,
        "resolved device must bind replay provenance"
    );
    let mut mps_loaded = cpu_loaded.clone();
    for artifact in &mut mps_loaded {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.device = Some("mps".to_owned());
        }
    }
    let mps_provenance =
        ReplayProvenance::from_prepared(&prepared, &manifest, &mps_loaded).expect("mps provenance");
    assert_ne!(
        cpu_provenance.replay_provenance_sha256,
        mps_provenance.replay_provenance_sha256
    );
    expect_error(
        cpu_provenance.verify(&snapshot, &manifest.versions, &mps_loaded),
        "replay_artifact_mismatch",
    );

    let artifact = artifact_for(&prepared, &manifest);
    expect_error(
        compare_run_artifacts(
            ReplayRunInput::new(&prepared, &artifact, &cpu_provenance, &cpu_loaded),
            ReplayRunInput::new(&prepared, &artifact, &mps_provenance, &mps_loaded),
        ),
        "replay_provenance_mismatch",
    );

    let mut invalid_device = cpu_loaded.clone();
    for artifact in &mut invalid_device {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.device = Some("tpu".to_owned());
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &invalid_device),
        "replay_artifact_invalid",
    );
    let mut empty_device = cpu_loaded.clone();
    for artifact in &mut empty_device {
        if artifact.role == LoadedArtifactRole::Encoder {
            artifact.device = Some(String::new());
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &empty_device),
        "replay_artifact_invalid",
    );
    let mut scorer_device = cpu_loaded.clone();
    for artifact in &mut scorer_device {
        if artifact.role == LoadedArtifactRole::Scorer {
            artifact.device = Some("cpu".to_owned());
        }
    }
    expect_error(
        ReplayProvenance::from_prepared(&prepared, &manifest, &scorer_device),
        "replay_artifact_invalid",
    );
}
