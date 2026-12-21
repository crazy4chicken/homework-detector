mod common;

use std::collections::BTreeMap;

use common::{RUN_ASSIGNMENT, RUN_COHORT, input_with, manifest_for, raw_file, seal};
use homework_core::baseline::{
    BASELINE_VERSION, BaselineAnalyzer, ESTIMATOR_VERSION, EmpiricalUnavailableReason, FocalPair,
    LengthBucket, MIN_DISJOINT_PEER_PAIRS, PairObservation, PeerMeasurementPolicy,
    PeerObservationSource, SpanFingerprint, StratumLevel, SubmissionModality, evaluate_focal_pair,
    evaluate_focal_pair_with_policy, length_bucket_for_bytes, pair_language_key,
    submission_length_bucket, submission_modality, submission_pair_stratum_key,
};
use homework_core::lexical::compare_submissions;
use homework_core::{
    CandidatePolicy, CandidateSignal, CollaborationGroup, ComparisonMode, MediaType, PairStatus,
    PreparedRun, RawFile, SharedSource, Submission,
};

#[derive(Clone)]
struct Spec {
    id: String,
    files: Vec<RawFile>,
    language: Option<String>,
}

fn text_spec(id: &str, unique_index: usize, len: usize, language: Option<&str>) -> Spec {
    let scalar = 0x21 + (unique_index % 94) as u8;
    let body: String = std::iter::repeat(scalar as char).take(len).collect();
    Spec {
        id: id.to_owned(),
        files: vec![raw_file(
            "f1",
            "essay.txt",
            MediaType::Text,
            body.as_bytes(),
        )],
        language: language.map(str::to_owned),
    }
}

fn pseudo_text(seed: u64, len: usize) -> String {
    let mut state = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    let mut output = String::with_capacity(len);
    for _ in 0..len {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let scalar = 0x21 + ((state >> 33) % 94) as u8;
        output.push(scalar as char);
    }
    output
}

fn build_run(
    specs: Vec<Spec>,
    collaboration_groups: Vec<CollaborationGroup>,
    shared_sources: Vec<SharedSource>,
) -> PreparedRun {
    build_run_with_manifest(
        specs,
        collaboration_groups,
        shared_sources,
        manifest_for(&[RUN_COHORT]),
    )
}

fn build_run_with_manifest(
    specs: Vec<Spec>,
    collaboration_groups: Vec<CollaborationGroup>,
    shared_sources: Vec<SharedSource>,
    mut manifest: homework_core::RunManifest,
) -> PreparedRun {
    let mut submissions = Vec::new();
    let mut cohorts = BTreeMap::new();
    for spec in specs {
        cohorts.insert(spec.id.clone(), RUN_COHORT.to_owned());
        submissions.push(Submission {
            submission_id: spec.id,
            author_key: None,
            language: spec.language,
            files: spec.files,
        });
    }
    manifest.collaboration_groups = collaboration_groups;
    manifest.shared_sources = shared_sources;
    let run = seal(input_with(submissions, cohorts, manifest));
    run.prepare().expect("baseline test run should prepare")
}

fn candidate_uniform_short_run(peer_count: usize) -> PreparedRun {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    manifest.mode = ComparisonMode::Candidate;
    manifest.candidate_policy = Some(CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        budget_pair_ceiling: None,
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: None,
    });
    manifest.versions.candidate_index_version = Some("candidate-index-v1".to_owned());
    let mut specs = vec![
        text_spec("f00", 0, 16, Some("en")),
        text_spec("f01", 1, 16, Some("en")),
    ];
    for index in 0..peer_count {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("en"),
        ));
    }
    build_run_with_manifest(specs, Vec::new(), Vec::new(), manifest)
}

fn uniform_short_run(peer_count: usize) -> PreparedRun {
    let mut specs = vec![
        text_spec("f00", 0, 16, Some("en")),
        text_spec("f01", 1, 16, Some("en")),
    ];
    for index in 0..peer_count {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("en"),
        ));
    }
    build_run(specs, Vec::new(), Vec::new())
}

fn peer_ids(peer_count: usize) -> Vec<String> {
    (0..peer_count)
        .map(|index| format!("p{index:02}"))
        .collect()
}

fn consecutive_pairs(ids: &[String]) -> Vec<(String, String)> {
    ids.chunks_exact(2)
        .map(|chunk| (chunk[0].clone(), chunk[1].clone()))
        .collect()
}

fn observed(
    pair_id: &str,
    left: &str,
    right: &str,
    value: f64,
    max_char5_at_least_half: bool,
) -> PairObservation {
    PairObservation::new(
        pair_id,
        left,
        right,
        PairStatus::Evaluated,
        Some(value),
        max_char5_at_least_half,
    )
}

fn evaluate(
    run: &PreparedRun,
    groups: &[CollaborationGroup],
    observations: &[PairObservation],
    left: &str,
    right: &str,
    strength: f64,
) -> homework_core::baseline::BaselineEvaluation {
    evaluate_focal_pair(
        run,
        groups,
        observations,
        FocalPair::new(left, right, strength),
    )
    .expect("baseline evaluation should succeed")
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1e-12,
        "expected {expected}, got {actual}"
    );
}

fn submission<'a>(run: &'a PreparedRun, id: &str) -> &'a homework_core::SnapshotSubmission {
    run.submissions()
        .iter()
        .find(|submission| submission.submission_id() == id)
        .expect("submission exists")
}

#[test]
fn stratum_keys_cover_modality_language_and_length_boundaries() {
    let text = raw_file("t1", "essay.txt", MediaType::Text, b"alpha beta");
    let code = raw_file("c1", "main.py", MediaType::Code, b"fn main() {}");
    let mixed = raw_file("m1", "mixed.md", MediaType::Mixed, b"# mixed");
    let run = build_run(
        vec![
            Spec {
                id: "text".to_owned(),
                files: vec![text],
                language: Some("fr".to_owned()),
            },
            Spec {
                id: "code".to_owned(),
                files: vec![code],
                language: Some("en".to_owned()),
            },
            Spec {
                id: "both".to_owned(),
                files: vec![
                    raw_file("a", "a.txt", MediaType::Text, b"aaa"),
                    raw_file("b", "b.py", MediaType::Code, b"bbb"),
                ],
                language: None,
            },
            Spec {
                id: "mixed".to_owned(),
                files: vec![mixed],
                language: Some("de".to_owned()),
            },
            Spec {
                id: "empty".to_owned(),
                files: Vec::new(),
                language: Some("en".to_owned()),
            },
        ],
        Vec::new(),
        Vec::new(),
    );

    assert_eq!(
        submission_modality(submission(&run, "text")),
        SubmissionModality::Text
    );
    assert_eq!(
        submission_modality(submission(&run, "code")),
        SubmissionModality::Code
    );
    assert_eq!(
        submission_modality(submission(&run, "both")),
        SubmissionModality::Mixed
    );
    assert_eq!(
        submission_modality(submission(&run, "mixed")),
        SubmissionModality::Mixed
    );
    assert_eq!(
        submission_modality(submission(&run, "empty")),
        SubmissionModality::Mixed
    );

    assert_eq!(length_bucket_for_bytes(0), LengthBucket::Short);
    assert_eq!(length_bucket_for_bytes(4095), LengthBucket::Short);
    assert_eq!(length_bucket_for_bytes(4096), LengthBucket::Medium);
    assert_eq!(length_bucket_for_bytes(65_535), LengthBucket::Medium);
    assert_eq!(length_bucket_for_bytes(65_536), LengthBucket::Long);
    assert_eq!(length_bucket_for_bytes(100_000), LengthBucket::Long);

    let boundaries = build_run(
        vec![
            text_spec("b4095", 0, 4095, Some("en")),
            text_spec("b4096", 1, 4096, Some("en")),
            text_spec("b65535", 2, 65_535, Some("en")),
            text_spec("b65536", 3, 65_536, Some("en")),
        ],
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(
        submission_length_bucket(submission(&boundaries, "b4095")),
        LengthBucket::Short
    );
    assert_eq!(
        submission_length_bucket(submission(&boundaries, "b4096")),
        LengthBucket::Medium
    );
    assert_eq!(
        submission_length_bucket(submission(&boundaries, "b65535")),
        LengthBucket::Medium
    );
    assert_eq!(
        submission_length_bucket(submission(&boundaries, "b65536")),
        LengthBucket::Long
    );

    assert_eq!(
        pair_language_key(Some("fr"), Some("en")),
        pair_language_key(Some("en"), Some("fr"))
    );
    assert!(matches!(
        pair_language_key(Some("en"), Some("fr")),
        homework_core::baseline::LanguageKey::Declared { .. }
    ));
    assert!(matches!(
        pair_language_key(Some("en"), None),
        homework_core::baseline::LanguageKey::UnknownOrMixed
    ));
    assert!(matches!(
        pair_language_key(None, None),
        homework_core::baseline::LanguageKey::UnknownOrMixed
    ));

    let key = submission_pair_stratum_key(submission(&run, "code"), submission(&run, "text"));
    assert_eq!(
        key.modalities,
        (SubmissionModality::Text, SubmissionModality::Code)
    );
    assert_eq!(
        (key.lengths.0, key.lengths.1),
        (LengthBucket::Short, LengthBucket::Short)
    );

    let long_key = submission_pair_stratum_key(
        submission(&boundaries, "b65536"),
        submission(&boundaries, "b4095"),
    );
    assert_eq!(long_key.lengths, (LengthBucket::Short, LengthBucket::Long));
}

#[test]
fn focal_cluster_exclusion_is_exact_for_collaboration_exact_hash_and_near_duplicate() {
    let f0_body = pseudo_text(11, 300);
    let mut c4_body = f0_body.clone();
    let mut c4_chars: Vec<char> = c4_body.chars().collect();
    let last = c4_chars.len() - 1;
    c4_chars[last] = if c4_chars[last] == '!' { '"' } else { '!' };
    c4_body = c4_chars.into_iter().collect();

    let f1_body = pseudo_text(12, 300);
    let specs = vec![
        Spec {
            id: "f0".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                f0_body.as_bytes(),
            )],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "f1".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                f1_body.as_bytes(),
            )],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "c1".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                b"collaboration partner",
            )],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "c2".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                b"collaboration partner",
            )],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "c3".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                f1_body.as_bytes(),
            )],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "c4".to_owned(),
            files: vec![raw_file(
                "f1",
                "essay.txt",
                MediaType::Text,
                c4_body.as_bytes(),
            )],
            language: Some("en".to_owned()),
        },
        text_spec("e0", 20, 16, Some("en")),
        text_spec("e1", 21, 16, Some("en")),
        text_spec("e2", 22, 16, Some("en")),
        text_spec("e3", 23, 16, Some("en")),
    ];
    let groups = vec![CollaborationGroup {
        collaboration_id: "group-1".to_owned(),
        submission_ids: vec!["f0".to_owned(), "c1".to_owned()],
    }];
    let run = build_run(specs, groups.clone(), Vec::new());

    // Confirm the near-duplicate link uses the frozen full-file threshold.
    let f0 = submission(&run, "f0");
    let c4 = submission(&run, "c4");
    assert!(
        compare_submissions(f0, c4)
            .expect("lexical")
            .near_duplicate()
    );

    let result = evaluate(&run, &groups, &[], "f0", "f1", 0.1);
    let cluster = &result.diagnostics.focal_cluster_submission_ids;
    assert_eq!(
        cluster,
        &vec![
            "c1".to_owned(),
            "c2".to_owned(),
            "c3".to_owned(),
            "c4".to_owned(),
            "f0".to_owned(),
            "f1".to_owned(),
        ]
    );
    assert_eq!(result.diagnostics.focal_cluster_size, 6);
    assert!(result.diagnostics.leave_cluster_out);
    assert_eq!(result.diagnostics.stratum.peer_pair_counts.all_peers, 2);
    assert_eq!(result.relative.baseline.independent_peer_pairs, 2);
    assert!(result.diagnostics.stratum.selected_peer_pairs.is_empty());

    // A focal pair with no cluster relation reports leave_cluster_out false.
    let plain = evaluate(&run, &groups, &[], "e0", "e1", 0.1);
    assert!(!plain.diagnostics.leave_cluster_out);
    assert_eq!(plain.diagnostics.focal_cluster_size, 2);
}

#[test]
fn disjoint_selection_uses_the_narrowest_stratum_with_ten_peer_pairs() {
    let run = uniform_short_run(20);
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let values = [0.05, 0.10, 0.15, 0.20, 0.25, 0.30, 0.35, 0.40, 0.45, 0.50];
    let mut observations: Vec<PairObservation> = pairs
        .iter()
        .zip(values.iter())
        .enumerate()
        .map(|(index, ((left, right), value))| {
            observed(&format!("pair-{index}"), left, right, *value, false)
        })
        .collect();
    observations.push(observed("focal", "f00", "f01", 0.4, false));

    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(
        stratum.selected_level,
        Some(StratumLevel::ModalityLanguageLength)
    );
    assert_eq!(stratum.peer_pair_counts.all_peers, 10);
    assert_eq!(stratum.peer_pair_counts.modality_language_length, 10);
    assert_eq!(result.relative.baseline.independent_peer_pairs, 10);
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );
    assert_eq!(stratum.selected_peer_pairs.len(), 10);

    let mut seen = std::collections::BTreeSet::new();
    for (index, pair) in stratum.selected_peer_pairs.iter().enumerate() {
        assert_eq!(pair.left_submission_id, pairs[index].0);
        assert_eq!(pair.right_submission_id, pairs[index].1);
        assert!(pair.left_submission_id < pair.right_submission_id);
        assert!(seen.insert(pair.left_submission_id.clone()));
        assert!(seen.insert(pair.right_submission_id.clone()));
        assert_eq!(pair.observation_source, PeerObservationSource::Observed);
        assert_eq!(pair.localized_match_strength, Some(values[index]));
    }
    assert!(!seen.contains("f00"));
    assert!(!seen.contains("f01"));
}

#[test]
fn strata_fall_back_through_modality_language_modality_and_all_peers() {
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let values = [0.05, 0.10, 0.15, 0.20, 0.25, 0.30, 0.35, 0.40, 0.45, 0.50];
    let base_observations = |flag_focal: bool| -> Vec<PairObservation> {
        let mut observations: Vec<PairObservation> = pairs
            .iter()
            .zip(values.iter())
            .enumerate()
            .map(|(index, ((left, right), value))| {
                observed(&format!("pair-{index}"), left, right, *value, false)
            })
            .collect();
        observations.push(observed("focal", "f00", "f01", 0.4, flag_focal));
        observations
    };

    // Narrowest stratum has 4 pairs; modality+language has all 10.
    let mut specs = vec![
        text_spec("f00", 0, 16, Some("en")),
        text_spec("f01", 1, 16, Some("en")),
    ];
    for index in 0..8 {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("en"),
        ));
    }
    for index in 8..20 {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            4096,
            Some("en"),
        ));
    }
    let run = build_run(specs, Vec::new(), Vec::new());
    let observations = base_observations(false);
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(stratum.peer_pair_counts.modality_language_length, 4);
    assert_eq!(stratum.peer_pair_counts.modality_language, 10);
    assert_eq!(stratum.selected_level, Some(StratumLevel::ModalityLanguage));
    assert_eq!(result.relative.baseline.independent_peer_pairs, 10);
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );

    // Modality+language has 5 pairs; modality has all 10.
    let mut specs = vec![
        text_spec("f00", 0, 16, Some("en")),
        text_spec("f01", 1, 16, Some("en")),
    ];
    for index in 0..10 {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("en"),
        ));
    }
    for index in 10..20 {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("fr"),
        ));
    }
    let run = build_run(specs, Vec::new(), Vec::new());
    let observations = base_observations(false);
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(stratum.peer_pair_counts.modality_language, 5);
    assert_eq!(stratum.peer_pair_counts.modality, 10);
    assert_eq!(stratum.selected_level, Some(StratumLevel::Modality));
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );

    // Modality has 5 pairs; all nonfocal peers has 10.
    let mut specs = vec![
        text_spec("f00", 0, 16, Some("en")),
        text_spec("f01", 1, 16, Some("en")),
    ];
    for index in 0..10 {
        specs.push(text_spec(
            &format!("p{index:02}"),
            index + 2,
            16,
            Some("en"),
        ));
    }
    for index in 10..20 {
        let scalar = 0x21 + ((index + 2) % 94) as u8;
        let body: String = std::iter::repeat(scalar as char).take(16).collect();
        specs.push(Spec {
            id: format!("p{index:02}"),
            files: vec![raw_file("f1", "main.py", MediaType::Code, body.as_bytes())],
            language: Some("en".to_owned()),
        });
    }
    let run = build_run(specs, Vec::new(), Vec::new());
    let observations = base_observations(false);
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(stratum.peer_pair_counts.modality, 5);
    assert_eq!(stratum.peer_pair_counts.all_peers, 10);
    assert_eq!(stratum.selected_level, Some(StratumLevel::AllPeers));
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );
}

#[test]
fn robust_median_mad_anomaly_and_percentile_match_exact_peer_values() {
    let run = uniform_short_run(20);
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let values = [0.1, 0.2, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4, 0.4, 0.5];
    let mut observations: Vec<PairObservation> = pairs
        .iter()
        .zip(values.iter())
        .enumerate()
        .map(|(index, ((left, right), value))| {
            observed(&format!("pair-{index}"), left, right, *value, false)
        })
        .collect();
    observations.push(observed("focal", "f00", "f01", 0.4, false));

    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let relative = &result.relative;
    assert_eq!(
        relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );
    assert_eq!(relative.baseline.version, BASELINE_VERSION);
    assert_eq!(relative.baseline.estimator, ESTIMATOR_VERSION);
    assert_eq!(relative.baseline.independent_peer_pairs, 10);
    assert!(!relative.baseline.contaminated);
    assert_eq!(relative.baseline.fallback, None);
    assert!(!relative.baseline.small_cohort_caveat);
    assert!(!relative.leave_cluster_out);

    let expected_median = 0.3;
    let expected_mad = 0.1;
    let expected_anomaly = (0.4 - expected_median) / (1.4826 * expected_mad);
    assert_eq!(result.diagnostics.peer_median, Some(expected_median));
    assert_eq!(result.diagnostics.peer_mad, Some(expected_mad));
    let anomaly = relative.anomaly_score.expect("empirical anomaly available");
    assert_close(anomaly, expected_anomaly);
    assert_close(result.robust_cohort_anomaly(), expected_anomaly);
    assert_eq!(result.missingness_flag(), 0.0);
    // Midrank percentile: 6 values below 0.4, 3 equal, 1 above.
    assert_eq!(relative.percentile, Some(75.0));
    assert!(result.diagnostics.empirical_unavailable_reasons.is_empty());
}

#[test]
fn small_cohort_zero_mad_non_finite_and_short_input_fall_back_to_pooled_prior() {
    // Four-submission cohort: focal pair leaves one disjoint nonfocal peer pair.
    let run = build_run(
        vec![
            text_spec("f00", 0, 16, Some("en")),
            text_spec("f01", 1, 16, Some("en")),
            text_spec("p00", 2, 16, Some("en")),
            text_spec("p01", 3, 16, Some("en")),
        ],
        Vec::new(),
        Vec::new(),
    );
    let observations = vec![
        observed("pair-0", "p00", "p01", 0.2, false),
        observed("focal", "f00", "f01", 0.5, false),
    ];
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.5);
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert_eq!(
        result.relative.baseline.fallback.as_deref(),
        Some("PooledPrior")
    );
    assert!(result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.baseline.independent_peer_pairs, 1);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.robust_cohort_anomaly(), 0.0);
    assert_eq!(result.missingness_flag(), 1.0);
    assert_eq!(result.diagnostics.stratum.selected_level, None);
    assert_eq!(result.diagnostics.stratum.peer_pair_counts.all_peers, 1);
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::InsufficientDisjointPeerPairs]
    );

    let run = uniform_short_run(20);
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let build_observations = |values: &[f64]| -> Vec<PairObservation> {
        let mut observations: Vec<PairObservation> = pairs
            .iter()
            .zip(values.iter())
            .enumerate()
            .map(|(index, ((left, right), value))| {
                observed(&format!("pair-{index}"), left, right, *value, false)
            })
            .collect();
        observations.push(observed("focal", "f00", "f01", 0.6, false));
        observations
    };

    // MAD == 0 with sufficient peers.
    let zero_values = [0.5; 10];
    let observations = build_observations(&zero_values);
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.6);
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert!(result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.diagnostics.peer_median, Some(0.5));
    assert_eq!(result.diagnostics.peer_mad, Some(0.0));
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::ZeroMad]
    );

    // Non-finite peer observation suppresses empirical estimation.
    let mut non_finite_values = [0.1, 0.2, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4, 0.4, 0.5];
    non_finite_values[3] = f64::NAN;
    let observations = build_observations(&non_finite_values);
    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.6);
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert!(result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.diagnostics.peer_median, None);
    assert_eq!(result.diagnostics.peer_mad, None);
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::NonFiniteObservation]
    );

    // Explicit short input suppresses empirical estimation even with valid peers.
    let normal_values = [0.1, 0.2, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4, 0.4, 0.5];
    let observations = build_observations(&normal_values);
    let result = evaluate_focal_pair(
        &run,
        &[],
        &observations,
        FocalPair::new("f00", "f01", 0.6).with_short_input(true),
    )
    .expect("baseline evaluation should succeed");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert!(result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::ExplicitShortInput]
    );
}

#[test]
fn lexical_pair_contamination_triggers_at_exactly_half_of_evaluated_pairs() {
    let run = uniform_short_run(20);
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let values = [0.1, 0.2, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4, 0.4, 0.5];
    let build_observations = |focal_flagged: bool| -> Vec<PairObservation> {
        let mut observations: Vec<PairObservation> = pairs
            .iter()
            .zip(values.iter())
            .enumerate()
            .map(|(index, ((left, right), value))| {
                observed(&format!("pair-{index}"), left, right, *value, index < 5)
            })
            .collect();
        observations.push(observed("focal", "f00", "f01", 0.4, focal_flagged));
        observations
    };

    // 5 strong lexical pairs out of 11 evaluated pairs: below half.
    let observations = build_observations(false);
    let analyzer = BaselineAnalyzer::new(&run, &[], &observations).expect("analyzer");
    assert!(!analyzer.contamination().contaminated);
    assert_eq!(analyzer.contamination().lexical_half_or_more_pair_count, 5);
    assert_eq!(analyzer.contamination().evaluated_or_partial_pair_count, 11);
    let result = analyzer
        .evaluate_focal_pair(FocalPair::new("f00", "f01", 0.4))
        .expect("baseline evaluation");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::Empirical
    );

    // 6 strong lexical pairs out of 11: at least half.
    let observations = build_observations(true);
    let analyzer = BaselineAnalyzer::new(&run, &[], &observations).expect("analyzer");
    let contamination = analyzer.contamination();
    assert!(contamination.contaminated);
    assert!(contamination.lexical_pair_triggered);
    assert!(!contamination.strong_component_triggered);
    assert!(!contamination.dominant_span_triggered);
    assert_eq!(
        contamination.fallback_kind,
        Some(homework_core::BaselineKind::PooledPrior)
    );
    assert!(contamination.warning.is_some());

    let result = analyzer
        .evaluate_focal_pair(FocalPair::new("f00", "f01", 0.4))
        .expect("baseline evaluation");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert_eq!(
        result.relative.baseline.fallback.as_deref(),
        Some("PooledPrior")
    );
    assert!(result.relative.baseline.contaminated);
    assert!(!result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.robust_cohort_anomaly(), 0.0);
    assert_eq!(result.missingness_flag(), 1.0);
}

#[test]
fn strong_component_contamination_requires_density_and_half_the_cohort() {
    let specs = vec![
        text_spec("a", 0, 16, Some("en")),
        text_spec("b", 1, 16, Some("en")),
        text_spec("c", 2, 16, Some("en")),
        text_spec("d", 3, 16, Some("en")),
        text_spec("e", 4, 16, Some("en")),
        text_spec("f", 5, 16, Some("en")),
    ];
    let run = build_run(specs, Vec::new(), Vec::new());

    // Complete triangle on a,b,c: 3 members and density 1.0, exactly half the cohort.
    // 3 strong lexical edges among 8 evaluated pairs keeps lexical-pair trigger false.
    let triangle_observations = vec![
        observed("ab", "a", "b", 0.8, true),
        observed("ac", "a", "c", 0.8, true),
        observed("bc", "b", "c", 0.8, true),
        observed("ad", "a", "d", 0.1, false),
        observed("cd", "c", "d", 0.1, false),
        observed("de", "d", "e", 0.1, false),
        observed("df", "d", "f", 0.1, false),
        observed("ef", "e", "f", 0.1, false),
    ];
    let analyzer = BaselineAnalyzer::new(&run, &[], &triangle_observations).expect("analyzer");
    let contamination = analyzer.contamination();
    assert!(contamination.strong_component_triggered);
    assert!(!contamination.lexical_pair_triggered);
    assert!(contamination.contaminated);
    assert_eq!(contamination.possible_common_source_component_count, 1);
    assert_eq!(contamination.possible_common_source_submission_count, 3);
    assert_eq!(
        contamination.fallback_kind,
        Some(homework_core::BaselineKind::PooledPrior)
    );
    let result = analyzer
        .evaluate_focal_pair(FocalPair::new("a", "b", 0.8))
        .expect("baseline evaluation");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert!(result.relative.baseline.contaminated);

    // A 3-node path has density 2/3 < 0.8 and must not qualify.
    let path_observations = vec![
        observed("ab", "a", "b", 0.8, true),
        observed("bc", "b", "c", 0.8, true),
        observed("cd", "c", "d", 0.1, false),
        observed("de", "d", "e", 0.1, false),
        observed("ef", "e", "f", 0.1, false),
    ];
    let analyzer = BaselineAnalyzer::new(&run, &[], &path_observations).expect("analyzer");
    let contamination = analyzer.contamination();
    assert!(!contamination.strong_component_triggered);
    assert!(!contamination.contaminated);
    assert_eq!(contamination.possible_common_source_component_count, 0);
    assert_eq!(contamination.fallback_kind, None);
    assert_eq!(contamination.warning, None);
}

#[test]
fn dominant_spans_trigger_contamination_and_template_aware_fallback() {
    let template = "shared starter template code block";
    let template_fingerprint =
        SpanFingerprint::from_normalized_text(template).expect("template has five scalars");

    let specs = vec![
        text_spec("s0", 0, 16, Some("en")),
        text_spec("s1", 1, 16, Some("en")),
        text_spec("s2", 2, 16, Some("en")),
        text_spec("s3", 3, 16, Some("en")),
        text_spec("s4", 4, 16, Some("en")),
        text_spec("s5", 5, 16, Some("en")),
    ];
    let source_text = "shared\nstarter\ttemplate   code block";
    let source = SharedSource {
        registry_id: "registry-template".to_owned(),
        provenance: "template".to_owned(),
        cohort_id: RUN_COHORT.to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        files: vec![raw_file(
            "template-file",
            "starter.txt",
            MediaType::Text,
            source_text.as_bytes(),
        )],
    };
    let run_with_source = build_run(specs.clone(), Vec::new(), vec![source]);
    let run_without_source = build_run(specs, Vec::new(), Vec::new());

    // One pair covers two submissions: below half of six, not a dominant span.
    let mut weak_observations = vec![
        observed("pair-01", "s0", "s1", 0.1, false)
            .with_span_fingerprints(vec![template_fingerprint.clone()]),
        observed("pair-23", "s2", "s3", 0.2, false),
    ];
    let analyzer =
        BaselineAnalyzer::new(&run_with_source, &[], &weak_observations).expect("analyzer");
    assert!(!analyzer.contamination().contaminated);
    assert!(!analyzer.contamination().dominant_span_triggered);
    assert!(analyzer.contamination().dominant_spans.is_empty());

    // Both pairs carry the span: four of six submissions, at least half.
    weak_observations[1] = observed("pair-23", "s2", "s3", 0.2, false)
        .with_span_fingerprints(vec![template_fingerprint.clone()]);
    let analyzer =
        BaselineAnalyzer::new(&run_with_source, &[], &weak_observations).expect("analyzer");
    let contamination = analyzer.contamination();
    assert!(contamination.contaminated);
    assert!(contamination.dominant_span_triggered);
    assert!(!contamination.lexical_pair_triggered);
    assert!(!contamination.strong_component_triggered);
    assert_eq!(contamination.dominant_spans.len(), 1);
    assert_eq!(contamination.dominant_spans[0].submission_count, 4);
    assert!(contamination.dominant_spans[0].template_covered);
    assert!(contamination.dominant_spans_template_covered);
    assert_eq!(
        contamination.fallback_kind,
        Some(homework_core::BaselineKind::TemplateAware)
    );
    assert!(contamination.warning.is_some());

    let result = analyzer
        .evaluate_focal_pair(FocalPair::new("s4", "s5", 0.3))
        .expect("baseline evaluation");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::TemplateAware
    );
    assert_eq!(
        result.relative.baseline.fallback.as_deref(),
        Some("TemplateAware")
    );
    assert!(result.relative.baseline.contaminated);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.robust_cohort_anomaly(), 0.0);
    assert_eq!(result.missingness_flag(), 1.0);

    // Without an in-scope shared source the fallback is the pooled prior.
    let analyzer =
        BaselineAnalyzer::new(&run_without_source, &[], &weak_observations).expect("analyzer");
    let contamination = analyzer.contamination();
    assert!(contamination.contaminated);
    assert!(contamination.dominant_span_triggered);
    assert!(!contamination.dominant_spans_template_covered);
    assert_eq!(
        contamination.fallback_kind,
        Some(homework_core::BaselineKind::PooledPrior)
    );
    let result = analyzer
        .evaluate_focal_pair(FocalPair::new("s4", "s5", 0.3))
        .expect("baseline evaluation");
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert_eq!(
        result.relative.baseline.fallback.as_deref(),
        Some("PooledPrior")
    );
}

#[test]
fn lexical_observation_helper_and_lexical_peer_fallback() {
    let shared = "the shared copied passage appears here";
    let run = build_run(
        vec![
            Spec {
                id: "a".to_owned(),
                files: vec![raw_file(
                    "f1",
                    "essay.txt",
                    MediaType::Text,
                    shared.as_bytes(),
                )],
                language: Some("en".to_owned()),
            },
            Spec {
                id: "b".to_owned(),
                files: vec![raw_file(
                    "f1",
                    "essay.txt",
                    MediaType::Text,
                    format!("prefix {shared} suffix").as_bytes(),
                )],
                language: Some("en".to_owned()),
            },
        ],
        Vec::new(),
        Vec::new(),
    );
    let left = submission(&run, "a");
    let right = submission(&run, "b");
    let matched = compare_submissions(left, right).expect("lexical comparison");
    assert!(!matched.evidence.is_empty());

    let observation = PairObservation::from_lexical_match(
        "pair-ab",
        PairStatus::Evaluated,
        left,
        right,
        &matched,
    );
    assert_eq!(observation.pair_id, "pair-ab");
    assert_eq!(observation.left_submission_id, "a");
    assert_eq!(observation.right_submission_id, "b");
    assert_eq!(observation.status, PairStatus::Evaluated);
    assert_eq!(
        observation.localized_match_strength,
        Some(matched.localized_match_strength)
    );
    assert_eq!(
        observation.max_char5_at_least_half,
        matched.max_char5_at_least_half()
    );
    assert!(!observation.span_fingerprints.is_empty());
    for fingerprint in &observation.span_fingerprints {
        assert!(fingerprint.scalar_length() >= 5);
        assert_eq!(fingerprint.sequence_sha256().len(), 64);
    }
    let direct = SpanFingerprint::from_evidence_span(left, &matched.evidence[0].left)
        .expect("evidence span fingerprint");
    assert!(observation.span_fingerprints.contains(&direct));

    // With no supplied observations, disjoint peer pairs use lexical fallback.
    let fallback_run = build_run(
        {
            let mut specs = vec![
                text_spec("f00", 0, 10, Some("en")),
                text_spec("f01", 1, 10, Some("en")),
            ];
            for index in 0..20 {
                specs.push(text_spec(
                    &format!("p{index:02}"),
                    index + 2,
                    10,
                    Some("en"),
                ));
            }
            specs
        },
        Vec::new(),
        Vec::new(),
    );
    let result = evaluate(&fallback_run, &[], &[], "f00", "f01", 0.2);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(
        stratum.selected_level,
        Some(StratumLevel::ModalityLanguageLength)
    );
    assert_eq!(stratum.selected_peer_pairs.len(), MIN_DISJOINT_PEER_PAIRS);
    for pair in &stratum.selected_peer_pairs {
        assert_eq!(
            pair.observation_source,
            PeerObservationSource::ComputedLexicalFallback
        );
        assert_eq!(pair.localized_match_strength, Some(0.0));
    }
    assert_eq!(result.diagnostics.peer_median, Some(0.0));
    assert_eq!(result.diagnostics.peer_mad, Some(0.0));
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::ZeroMad]
    );
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
}

#[test]
fn candidate_and_observed_only_runs_never_fall_back_to_lexical_peer_strength() {
    let run = candidate_uniform_short_run(20);
    let peers = peer_ids(20);
    let pairs = consecutive_pairs(&peers);
    let mut observations: Vec<PairObservation> = pairs
        .iter()
        .enumerate()
        .map(|(index, (left, right))| {
            PairObservation::new(
                format!("pair-{index}"),
                left.clone(),
                right.clone(),
                PairStatus::NotEvaluated,
                None,
                false,
            )
        })
        .collect();
    observations.push(observed("focal", "f00", "f01", 0.4, false));

    let result = evaluate(&run, &[], &observations, "f00", "f01", 0.4);
    let stratum = &result.diagnostics.stratum;
    assert_eq!(
        stratum.selected_level,
        Some(StratumLevel::ModalityLanguageLength)
    );
    assert_eq!(stratum.selected_peer_pairs.len(), MIN_DISJOINT_PEER_PAIRS);
    for pair in &stratum.selected_peer_pairs {
        assert_eq!(pair.observation_source, PeerObservationSource::Missing);
        assert_eq!(pair.localized_match_strength, None);
    }
    assert_eq!(
        result.relative.baseline.kind,
        homework_core::BaselineKind::PooledPrior
    );
    assert!(result.relative.baseline.small_cohort_caveat);
    assert_eq!(result.relative.anomaly_score, None);
    assert_eq!(result.relative.percentile, None);
    assert_eq!(result.diagnostics.peer_median, None);
    assert_eq!(result.diagnostics.peer_mad, None);
    assert_eq!(result.robust_cohort_anomaly(), 0.0);
    assert_eq!(result.missingness_flag(), 1.0);
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::MissingPeerMeasurement]
    );

    // Even when fallback is requested explicitly, candidate mode stays unavailable.
    let result = evaluate_focal_pair_with_policy(
        &run,
        &[],
        &observations,
        FocalPair::new("f00", "f01", 0.4),
        PeerMeasurementPolicy::ExhaustiveLexicalFallback,
    )
    .expect("baseline evaluation should succeed");
    for pair in &result.diagnostics.stratum.selected_peer_pairs {
        assert_eq!(pair.observation_source, PeerObservationSource::Missing);
        assert_eq!(pair.localized_match_strength, None);
    }
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::MissingPeerMeasurement]
    );

    // Exhaustive runs can require observed peer measurements for embedding-enabled selection.
    let exhaustive = uniform_short_run(20);
    let result = evaluate_focal_pair_with_policy(
        &exhaustive,
        &[],
        &[],
        FocalPair::new("f00", "f01", 0.4),
        PeerMeasurementPolicy::RequireObserved,
    )
    .expect("baseline evaluation should succeed");
    for pair in &result.diagnostics.stratum.selected_peer_pairs {
        assert_eq!(pair.observation_source, PeerObservationSource::Missing);
        assert_eq!(pair.localized_match_strength, None);
    }
    assert_eq!(
        result.diagnostics.empirical_unavailable_reasons,
        vec![EmpiricalUnavailableReason::MissingPeerMeasurement]
    );

    // The legitimate exhaustive lexical baseline still computes disjoint peer strengths.
    let result = evaluate(&exhaustive, &[], &[], "f00", "f01", 0.2);
    assert!(
        result
            .diagnostics
            .stratum
            .selected_peer_pairs
            .iter()
            .all(|pair| pair.observation_source == PeerObservationSource::ComputedLexicalFallback)
    );
    assert!(
        !result
            .diagnostics
            .empirical_unavailable_reasons
            .contains(&EmpiricalUnavailableReason::MissingPeerMeasurement)
    );
}

#[test]
fn near_duplicate_cluster_uses_full_file_pair_max_not_concatenated_grams() {
    let x = pseudo_text(77, 300);
    let mut chars: Vec<char> = x.chars().collect();
    let last = chars.len() - 1;
    chars[last] = if chars[last] == '!' { '"' } else { '!' };
    let near_x: String = chars.into_iter().collect();

    let specs = vec![
        Spec {
            id: "a".to_owned(),
            files: vec![
                raw_file("f1", "one.txt", MediaType::Text, b"AAAAA"),
                raw_file("f2", "two.txt", MediaType::Text, b"BBBBB"),
            ],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "b".to_owned(),
            files: vec![raw_file("f1", "both.txt", MediaType::Text, b"AAAAABBBBB")],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "c".to_owned(),
            files: vec![
                raw_file("f1", "one.txt", MediaType::Text, x.as_bytes()),
                raw_file("f2", "two.txt", MediaType::Text, b"ZZZZZ"),
            ],
            language: Some("en".to_owned()),
        },
        Spec {
            id: "d".to_owned(),
            files: vec![
                raw_file("f1", "one.txt", MediaType::Text, b"WWWWW"),
                raw_file("f2", "near.txt", MediaType::Text, near_x.as_bytes()),
            ],
            language: Some("en".to_owned()),
        },
    ];
    let run = build_run(specs, Vec::new(), Vec::new());

    // Concatenating a's files would equal b's file, but no single file pair is near.
    assert!(
        !compare_submissions(submission(&run, "a"), submission(&run, "b"))
            .expect("lexical")
            .near_duplicate()
    );
    let ab = evaluate(&run, &[], &[], "a", "b", 0.1);
    assert!(!ab.diagnostics.leave_cluster_out);
    assert_eq!(ab.diagnostics.focal_cluster_size, 2);

    // c and d are near because of the maximum over their admitted file pairs.
    assert!(
        compare_submissions(submission(&run, "c"), submission(&run, "d"))
            .expect("lexical")
            .near_duplicate()
    );
    let cd = evaluate(&run, &[], &[], "c", "d", 0.1);
    assert!(cd.diagnostics.leave_cluster_out);
    assert_eq!(
        cd.diagnostics.focal_cluster_submission_ids,
        vec!["c".to_owned(), "d".to_owned()]
    );
}

#[test]
fn invalid_pair_observations_return_static_errors() {
    let run = build_run(
        vec![
            text_spec("a", 0, 16, Some("en")),
            text_spec("b", 1, 16, Some("en")),
            text_spec("c", 2, 16, Some("en")),
        ],
        Vec::new(),
        Vec::new(),
    );

    let duplicate = vec![
        observed("p1", "a", "b", 0.1, false),
        observed("p2", "b", "a", 0.2, false),
    ];
    let error = match BaselineAnalyzer::new(&run, &[], &duplicate) {
        Ok(_) => panic!("duplicate unordered pair must fail"),
        Err(error) => error,
    };
    assert_eq!(error.code, "baseline_duplicate_pair_observation");
    assert!(!error.message.contains("essay"));

    let unknown = vec![observed("p1", "a", "missing", 0.1, false)];
    let error = match BaselineAnalyzer::new(&run, &[], &unknown) {
        Ok(_) => panic!("unknown submission must fail"),
        Err(error) => error,
    };
    assert_eq!(error.code, "baseline_unknown_submission");

    let self_pair = vec![observed("p1", "a", "a", 0.1, false)];
    let error = match BaselineAnalyzer::new(&run, &[], &self_pair) {
        Ok(_) => panic!("self pair must fail"),
        Err(error) => error,
    };
    assert_eq!(error.code, "baseline_self_pair");

    let analyzer = BaselineAnalyzer::new(&run, &[], &[]).expect("analyzer");
    let error = match analyzer.evaluate_focal_pair(FocalPair::new("a", "a", 0.1)) {
        Ok(_) => panic!("self focal pair must fail"),
        Err(error) => error,
    };
    assert_eq!(error.code, "baseline_self_pair");
}
