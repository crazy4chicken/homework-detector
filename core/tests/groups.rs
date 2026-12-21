mod common;

use common::{
    RUN_ASSIGNMENT, RUN_COHORT, input_with, manifest_for, memberships, seal, submission, text_file,
};
use homework_core::coverage::PairStatus;
use homework_core::evidence::{EvidenceAnnotation, EvidenceSpanPair};
use homework_core::groups::{
    GROUP_SUMMARY_TEMPLATE_VERSION, GroupAnalysis, PairObservation, analyze_groups,
};
use homework_core::input::{
    CollaborationGroup, CrossCohortAuthorization, SharedSource, TrustedRunContext,
};
use homework_core::lexical::{Char5Jaccard, compare_submissions};
use homework_core::risk::{ExplanationKind, ExplanationStatus};
use homework_core::{
    ComparisonMode, PreparedRun, RunInput, RunManifest, SnapshotSubmission, Submission,
};

fn manifest_with(
    shared_sources: Vec<SharedSource>,
    collaboration_groups: Vec<CollaborationGroup>,
) -> RunManifest {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    manifest.shared_sources = shared_sources;
    manifest.collaboration_groups = collaboration_groups;
    manifest
}

fn prepare_with(
    submissions: Vec<Submission>,
    shared_sources: Vec<SharedSource>,
    collaboration_groups: Vec<CollaborationGroup>,
) -> PreparedRun {
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|item| (item.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(
        submissions,
        cohorts,
        manifest_with(shared_sources, collaboration_groups),
    ));
    run.prepare().expect("grouping test run should prepare")
}

fn prepare_files(
    files: &[(&str, &str)],
    shared_sources: Vec<SharedSource>,
    collaboration_groups: Vec<CollaborationGroup>,
) -> PreparedRun {
    let submissions = files
        .iter()
        .map(|(id, body)| submission(id, vec![text_file("f1", body.as_bytes())]))
        .collect();
    prepare_with(submissions, shared_sources, collaboration_groups)
}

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

fn submission_by_id<'a>(run: &'a PreparedRun, id: &str) -> &'a SnapshotSubmission {
    run.submissions()
        .iter()
        .find(|item| item.submission_id() == id)
        .expect("submission exists in prepared run")
}

#[derive(Clone)]
struct TestObservation {
    pair_id: String,
    left_id: String,
    right_id: String,
    status: PairStatus,
    ratio: Option<Char5Jaccard>,
    evidence: Vec<EvidenceSpanPair>,
}

impl TestObservation {
    fn borrowed(&self) -> PairObservation<'_> {
        PairObservation {
            pair_id: &self.pair_id,
            left_submission_id: &self.left_id,
            right_submission_id: &self.right_id,
            status: self.status,
            max_char5_jaccard: self.ratio,
            evidence: self.evidence.as_slice(),
        }
    }
}

fn observe(
    run: &PreparedRun,
    pair_id: &str,
    left_id: &str,
    right_id: &str,
    status: PairStatus,
) -> TestObservation {
    let (left_id, right_id) = if left_id <= right_id {
        (left_id, right_id)
    } else {
        (right_id, left_id)
    };
    let left = submission_by_id(run, left_id);
    let right = submission_by_id(run, right_id);
    let lexical = compare_submissions(left, right).expect("lexical comparison should succeed");
    let evidence = lexical.evidence_span_pairs(pair_id);
    TestObservation {
        pair_id: pair_id.to_owned(),
        left_id: left_id.to_owned(),
        right_id: right_id.to_owned(),
        status,
        ratio: lexical.max_char5_jaccard_ratio,
        evidence,
    }
}

fn analyze(run: &PreparedRun, observations: &[TestObservation]) -> GroupAnalysis {
    let borrowed: Vec<PairObservation<'_>> =
        observations.iter().map(TestObservation::borrowed).collect();
    analyze_groups(run, &borrowed).expect("group analysis should succeed")
}

const SHARED_TEXT: &str =
    "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima";

#[test]
fn dense_strong_component_produces_warning_and_stable_group_identity() {
    let different = "zulu yankee xray whiskey victor uniform tango sierra";
    let run = prepare_files(
        &[
            ("a", SHARED_TEXT),
            ("b", SHARED_TEXT),
            ("c", SHARED_TEXT),
            ("d", different),
        ],
        Vec::new(),
        Vec::new(),
    );
    let ids = ["a", "b", "c", "d"];
    let mut observations = Vec::new();
    for left in 0..ids.len() {
        for right in (left + 1)..ids.len() {
            let pair_id = format!("pair-{}-{}", ids[left], ids[right]);
            observations.push(observe(
                &run,
                &pair_id,
                ids[left],
                ids[right],
                PairStatus::Evaluated,
            ));
        }
    }

    let analysis = analyze(&run, &observations);
    assert_eq!(analysis.groups.len(), 1);
    let group = &analysis.groups[0];
    assert_eq!(
        group.submission_ids,
        vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
    );
    assert_eq!(group.group_id.len(), 64);
    assert!(
        group
            .group_id
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
    );
    assert_eq!(group.scope, run.scope().clone());
    assert_eq!(group.mode, ComparisonMode::Exhaustive);
    assert_eq!(
        group.threshold_policy_version,
        run.versions().threshold_policy_version
    );
    assert_eq!(
        group.evaluated_pair_ids,
        vec![
            "pair-a-b".to_owned(),
            "pair-a-c".to_owned(),
            "pair-b-c".to_owned()
        ]
    );
    assert!(group.common_source_warning);
    let summary = group
        .explanation_summary
        .as_deref()
        .expect("warning component carries a summary");
    assert!(summary.starts_with(GROUP_SUMMARY_TEMPLATE_VERSION));
    assert!(summary.contains("submissions=3"));
    assert!(summary.contains("strong_edges=3"));
    assert!(summary.contains("evaluated_pairs=3"));
    assert!(summary.contains("shared_source_registry_ids=[]"));

    assert_eq!(analysis.pair_explanations.len(), 6);
    assert!(
        analysis
            .pair_explanations
            .windows(2)
            .all(|window| window[0].pair_id < window[1].pair_id)
    );
    assert!(analysis.pair_explanation("pair-a-b").is_some());
    assert!(analysis.pair_explanation("missing").is_none());

    let mut reversed = observations.clone();
    reversed.reverse();
    let reversed_analysis = analyze(&run, &reversed);
    assert_eq!(analysis, reversed_analysis);
}

#[test]
fn chain_component_keeps_only_evaluated_pairs_and_skips_transitive_inference() {
    let block_a = "alpha bravo charlie delta echo foxtrot golf hotel";
    let block_c = "zulu yankee xray whiskey victor uniform tango sierra";
    let run = prepare_with(
        vec![
            submission("a", vec![text_file("f1", block_a.as_bytes())]),
            submission(
                "b",
                vec![
                    text_file("f1", block_a.as_bytes()),
                    text_file("f2", block_c.as_bytes()),
                ],
            ),
            submission("c", vec![text_file("f1", block_c.as_bytes())]),
        ],
        Vec::new(),
        Vec::new(),
    );

    let observations = vec![
        observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated),
        observe(&run, "pair-bc", "b", "c", PairStatus::Partial),
        observe(&run, "pair-ac", "a", "c", PairStatus::NotEvaluated),
    ];
    assert!(observations[0].ratio.expect("ratio").at_least_half());
    assert!(observations[1].ratio.expect("ratio").at_least_half());
    assert!(!observations[2].ratio.expect("ratio").at_least_half());

    let analysis = analyze(&run, &observations);
    assert_eq!(analysis.groups.len(), 1);
    let group = &analysis.groups[0];
    assert_eq!(
        group.submission_ids,
        vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
    );
    assert_eq!(
        group.evaluated_pair_ids,
        vec!["pair-ab".to_owned(), "pair-bc".to_owned()]
    );
    assert!(!group.common_source_warning);
    assert_eq!(group.explanation_summary, None);

    assert!(analysis.pair_explanation("pair-ac").is_none());
    let ab = analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(ab.explanation_status, ExplanationStatus::Unexplained);
    assert!(ab.explanations.is_empty());
    assert!(!ab.evidence.is_empty());
    assert!(ab.evidence.iter().all(|entry| entry.annotations.is_empty()));
}

#[test]
fn strong_edge_threshold_uses_exact_half_ratio_and_includes_partial_pairs() {
    let run = prepare_files(
        &[
            ("a", "unrelated alpha material"),
            ("b", "other beta material"),
        ],
        Vec::new(),
        Vec::new(),
    );
    let exact_half = TestObservation {
        pair_id: "pair-ab".to_owned(),
        left_id: "a".to_owned(),
        right_id: "b".to_owned(),
        status: PairStatus::Partial,
        ratio: Some(Char5Jaccard {
            intersection: 1,
            union: 2,
        }),
        evidence: Vec::new(),
    };
    let exact_half_analysis = analyze(&run, &[exact_half]);
    assert_eq!(exact_half_analysis.groups.len(), 1);
    assert_eq!(
        exact_half_analysis.groups[0].evaluated_pair_ids,
        vec!["pair-ab".to_owned()]
    );
    assert!(!exact_half_analysis.groups[0].common_source_warning);

    let below_half = TestObservation {
        pair_id: "pair-ab".to_owned(),
        left_id: "a".to_owned(),
        right_id: "b".to_owned(),
        status: PairStatus::Evaluated,
        ratio: Some(Char5Jaccard {
            intersection: 1,
            union: 3,
        }),
        evidence: Vec::new(),
    };
    let below_half_analysis = analyze(&run, &[below_half]);
    assert!(below_half_analysis.groups.is_empty());
}

#[test]
fn shared_source_and_boilerplate_annotations_are_sorted_and_fully_explain_evidence() {
    let text = SHARED_TEXT;
    let run = prepare_files(
        &[("a", text), ("b", text)],
        vec![
            source("starter", "template", &[("f1", text)]),
            source(
                "other",
                "common_library",
                &[("f1", "completely unrelated material")],
            ),
            source("manual", "licensed_snippet", &[("f1", text)]),
        ],
        Vec::new(),
    );
    let observation = observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated);
    assert_eq!(observation.evidence.len(), 1);
    let original = observation.evidence[0].clone();
    let input_evidence = observation.evidence.clone();

    let analysis = analyze(&run, &[observation.clone()]);
    assert_eq!(observation.evidence, input_evidence);
    assert!(observation.evidence[0].annotations.is_empty());
    let explanation = analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair explanation");
    assert_eq!(
        explanation.explanation_status,
        ExplanationStatus::FullyExplained
    );
    assert_eq!(explanation.evidence.len(), 1);
    let annotated = &explanation.evidence[0];
    assert_eq!(annotated.evidence_id, original.evidence_id);
    assert_eq!(annotated.left, original.left);
    assert_eq!(annotated.right, original.right);
    assert_eq!(
        annotated.annotations,
        vec![
            EvidenceAnnotation::SharedSource {
                registry_id: "manual".to_owned(),
            },
            EvidenceAnnotation::SharedSource {
                registry_id: "starter".to_owned(),
            },
            EvidenceAnnotation::Boilerplate,
        ]
    );

    assert_eq!(explanation.explanations.len(), 3);
    let kinds: Vec<ExplanationKind> = explanation
        .explanations
        .iter()
        .map(|item| item.kind)
        .collect();
    assert_eq!(
        kinds,
        vec![
            ExplanationKind::SharedSource,
            ExplanationKind::SharedSource,
            ExplanationKind::CommonBoilerplate,
        ]
    );
    assert_eq!(
        explanation.explanations[0].registry_id.as_deref(),
        Some("manual")
    );
    assert_eq!(
        explanation.explanations[1].registry_id.as_deref(),
        Some("starter")
    );
    assert_eq!(explanation.explanations[2].registry_id, None);
    for item in &explanation.explanations {
        assert_eq!(item.confidence, 1.0);
        assert_eq!(item.evidence_ids, vec![original.evidence_id.clone()]);
        assert!(!item.summary.is_empty());
        assert!(!item.summary.contains("bravo"));
    }
    let group = &analysis.groups[0];
    assert!(!group.common_source_warning);
    assert_eq!(group.explanation_summary, None);
}

#[test]
fn shared_source_cohort_must_cover_both_submissions() {
    let text = SHARED_TEXT;
    let mut manifest = manifest_for(&[RUN_COHORT, "cohort-2"]);
    manifest.shared_sources = vec![source("starter", "template", &[("f1", text)])];
    let submissions = vec![
        submission("a", vec![text_file("f1", text.as_bytes())]),
        submission("b", vec![text_file("f1", text.as_bytes())]),
    ];
    let trusted_context = TrustedRunContext {
        submission_cohorts: memberships(&[("a", RUN_COHORT), ("b", "cohort-2")]),
        cross_cohort_authorization: Some(CrossCohortAuthorization {
            authorization_id: "authorization-1".to_owned(),
            assignment_id: RUN_ASSIGNMENT.to_owned(),
            cohort_ids: vec!["cohort-2".to_owned(), RUN_COHORT.to_owned()],
            authorized_by: "server".to_owned(),
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        }),
    };
    let run = seal(RunInput {
        manifest,
        submissions,
        trusted_context,
    })
    .prepare()
    .expect("cross-cohort test run should prepare");

    let observation = observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated);
    assert!(!observation.evidence.is_empty());
    let analysis = analyze(&run, &[observation]);
    let explanation = analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair explanation");
    assert_eq!(
        explanation.explanation_status,
        ExplanationStatus::Unexplained
    );
    assert!(explanation.explanations.is_empty());
    assert!(
        explanation
            .evidence
            .iter()
            .all(|entry| entry.annotations.is_empty())
    );
}

#[test]
fn collaboration_membership_is_scoped_and_repeated_spans_require_outside_submissions() {
    let text = SHARED_TEXT;

    let confined_run = prepare_files(
        &[("a", text), ("b", text), ("c", text)],
        Vec::new(),
        vec![collaboration("lab-1", &["a", "b", "c"])],
    );
    let confined_observations = vec![
        observe(&confined_run, "pair-ab", "a", "b", PairStatus::Evaluated),
        observe(&confined_run, "pair-ac", "a", "c", PairStatus::Evaluated),
        observe(&confined_run, "pair-bc", "b", "c", PairStatus::Evaluated),
    ];
    let confined = analyze(&confined_run, &confined_observations);
    let ab = confined
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(ab.explanation_status, ExplanationStatus::FullyExplained);
    assert_eq!(
        ab.evidence[0].annotations,
        vec![EvidenceAnnotation::PermittedCollaboration {
            collaboration_id: "lab-1".to_owned(),
        }]
    );
    assert_eq!(ab.explanations.len(), 1);
    assert_eq!(
        ab.explanations[0].kind,
        ExplanationKind::PermittedCollaboration
    );
    assert_eq!(
        ab.explanations[0].collaboration_id.as_deref(),
        Some("lab-1")
    );
    assert_eq!(ab.explanations[0].confidence, 1.0);
    assert_eq!(
        ab.explanations[0].evidence_ids,
        vec![ab.evidence[0].evidence_id.clone()]
    );

    let outside_run = prepare_files(
        &[("a", text), ("b", text), ("c", text), ("d", text)],
        Vec::new(),
        vec![
            collaboration("lab-1", &["a", "b", "c"]),
            collaboration("lab-2", &["a", "b"]),
        ],
    );
    let outside_observation = observe(&outside_run, "pair-ab", "a", "b", PairStatus::Evaluated);
    let outside = analyze(&outside_run, &[outside_observation]);
    let ab = outside.pair_explanation("pair-ab").expect("evaluated pair");
    assert_eq!(
        ab.evidence[0].annotations,
        vec![
            EvidenceAnnotation::PermittedCollaboration {
                collaboration_id: "lab-1".to_owned(),
            },
            EvidenceAnnotation::PermittedCollaboration {
                collaboration_id: "lab-2".to_owned(),
            },
            EvidenceAnnotation::RepeatedAcrossCohort,
        ]
    );
    assert_eq!(ab.explanation_status, ExplanationStatus::FullyExplained);
    let kinds: Vec<ExplanationKind> = ab.explanations.iter().map(|item| item.kind).collect();
    assert_eq!(
        kinds,
        vec![
            ExplanationKind::PermittedCollaboration,
            ExplanationKind::PermittedCollaboration,
            ExplanationKind::RepeatedAcrossCohort,
        ]
    );
    assert_eq!(
        ab.explanations[0].collaboration_id.as_deref(),
        Some("lab-1")
    );
    assert_eq!(
        ab.explanations[1].collaboration_id.as_deref(),
        Some("lab-2")
    );
    assert_eq!(ab.explanations[2].confidence, 1.0);
    assert_eq!(ab.explanations[2].registry_id, None);
    assert_eq!(ab.explanations[2].collaboration_id, None);
}

#[test]
fn repeated_span_requires_three_submissions_and_five_nonspace_scalars() {
    let short_run = prepare_files(
        &[("a", "abcd"), ("b", "abcd"), ("c", "abcd")],
        Vec::new(),
        Vec::new(),
    );
    let short_observation = observe(&short_run, "pair-ab", "a", "b", PairStatus::Evaluated);
    assert!(!short_observation.evidence.is_empty());
    let short_analysis = analyze(&short_run, &[short_observation]);
    let short_pair = short_analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(
        short_pair.explanation_status,
        ExplanationStatus::Unexplained
    );
    assert!(short_pair.explanations.is_empty());
    assert!(short_pair.evidence[0].annotations.is_empty());

    let long_run = prepare_files(
        &[("a", SHARED_TEXT), ("b", SHARED_TEXT), ("c", SHARED_TEXT)],
        Vec::new(),
        Vec::new(),
    );
    let long_observation = observe(&long_run, "pair-ab", "a", "b", PairStatus::Evaluated);
    let long_analysis = analyze(&long_run, &[long_observation]);
    let long_pair = long_analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(
        long_pair.explanation_status,
        ExplanationStatus::FullyExplained
    );
    assert_eq!(
        long_pair.evidence[0].annotations,
        vec![EvidenceAnnotation::RepeatedAcrossCohort]
    );
    assert_eq!(long_pair.explanations.len(), 1);
    assert_eq!(
        long_pair.explanations[0].kind,
        ExplanationKind::RepeatedAcrossCohort
    );
    assert_eq!(long_pair.explanations[0].confidence, 1.0);
    assert_eq!(long_pair.explanations[0].registry_id, None);
    assert_eq!(long_pair.explanations[0].collaboration_id, None);
}

fn two_span_run(shared_sources: Vec<SharedSource>) -> (PreparedRun, TestObservation) {
    let block_one = "abcdefghijklmnopqrstuvwx";
    let block_two = "0123456789!@#$%^&*()-_=+";
    let middle_a = "zzzzzzzzzzzzzzzzzzzzzzzz";
    let middle_b = "yyyyyyyyyyyyyyyyyyyyyyyy";
    let text_a = format!("{block_one} {middle_a} {block_two}");
    let text_b = format!("{block_one} {middle_b} {block_two}");
    let run = prepare_files(
        &[("a", text_a.as_str()), ("b", text_b.as_str())],
        shared_sources,
        Vec::new(),
    );
    let observation = observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated);
    assert_eq!(observation.evidence.len(), 2);
    (run, observation)
}

#[test]
fn partial_explanation_reports_bilateral_confidence_for_annotated_spans() {
    let block_one = "abcdefghijklmnopqrstuvwx";
    let source_body = format!("header {block_one} footer");
    let (run, observation) = two_span_run(vec![source(
        "block-one",
        "licensed_snippet",
        &[("f1", source_body.as_str())],
    )]);
    let evidence_ids: Vec<String> = observation
        .evidence
        .iter()
        .map(|entry| entry.evidence_id.clone())
        .collect();

    let analysis = analyze(&run, &[observation.clone()]);
    let pair = analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(
        pair.explanation_status,
        ExplanationStatus::PartiallyExplained
    );
    let annotated_indices: Vec<usize> = pair
        .evidence
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.annotations.is_empty())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(annotated_indices.len(), 1);
    let annotated_index = annotated_indices[0];
    assert_eq!(
        pair.evidence[annotated_index].annotations,
        vec![EvidenceAnnotation::SharedSource {
            registry_id: "block-one".to_owned(),
        }]
    );

    let total_left: u64 = pair
        .evidence
        .iter()
        .map(|entry| entry.left.end_byte - entry.left.start_byte)
        .sum();
    let total_right: u64 = pair
        .evidence
        .iter()
        .map(|entry| entry.right.end_byte - entry.right.start_byte)
        .sum();
    let annotated = &pair.evidence[annotated_index];
    let left = (annotated.left.end_byte - annotated.left.start_byte) as f64 / total_left as f64;
    let right = (annotated.right.end_byte - annotated.right.start_byte) as f64 / total_right as f64;
    let expected = left.min(right);
    assert!(expected > 0.0 && expected < 1.0);

    assert_eq!(pair.explanations.len(), 1);
    let explanation = &pair.explanations[0];
    assert_eq!(explanation.kind, ExplanationKind::SharedSource);
    assert_eq!(explanation.registry_id.as_deref(), Some("block-one"));
    assert!((explanation.confidence - expected).abs() < 1e-12);
    assert_eq!(
        explanation.evidence_ids,
        vec![evidence_ids[annotated_index].clone()]
    );
}

#[test]
fn union_of_explanation_kinds_can_fully_explain_all_spans() {
    let block_one = "abcdefghijklmnopqrstuvwx";
    let block_two = "0123456789!@#$%^&*()-_=+";
    let (run, observation) = two_span_run(vec![
        source("block-one", "template", &[("f1", block_one)]),
        source("block-two", "common_library", &[("f1", block_two)]),
    ]);
    let analysis = analyze(&run, &[observation]);
    let pair = analysis
        .pair_explanation("pair-ab")
        .expect("evaluated pair");
    assert_eq!(pair.explanation_status, ExplanationStatus::FullyExplained);
    assert_eq!(pair.evidence.len(), 2);
    assert!(
        pair.evidence
            .iter()
            .all(|entry| entry.annotations.len() == 2)
    );
    let kinds: Vec<ExplanationKind> = pair.explanations.iter().map(|item| item.kind).collect();
    assert_eq!(
        kinds,
        vec![
            ExplanationKind::SharedSource,
            ExplanationKind::SharedSource,
            ExplanationKind::CommonBoilerplate,
        ]
    );
    let shared_source_explanations: Vec<_> = pair
        .explanations
        .iter()
        .filter(|item| item.kind == ExplanationKind::SharedSource)
        .collect();
    assert_eq!(shared_source_explanations.len(), 2);
    for item in &shared_source_explanations {
        assert!((item.confidence - 0.5).abs() < 1e-12);
        assert_eq!(item.evidence_ids.len(), 1);
    }
    let boilerplate = pair
        .explanations
        .iter()
        .find(|item| item.kind == ExplanationKind::CommonBoilerplate)
        .expect("boilerplate explanation");
    assert_eq!(boilerplate.confidence, 1.0);
    assert_eq!(boilerplate.evidence_ids.len(), 2);
    let exposed: Vec<&str> = pair
        .explanations
        .iter()
        .filter_map(|item| item.registry_id.as_deref())
        .collect();
    assert_eq!(exposed, vec!["block-one", "block-two"]);
}

#[test]
fn dense_group_summary_sorts_registry_ids_and_contains_no_content() {
    let run = prepare_files(
        &[("a", SHARED_TEXT), ("b", SHARED_TEXT), ("c", SHARED_TEXT)],
        vec![
            source("zeta-src", "template", &[("f1", SHARED_TEXT)]),
            source("alpha-src", "common_library", &[("f1", SHARED_TEXT)]),
        ],
        Vec::new(),
    );
    let observations = vec![
        observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated),
        observe(&run, "pair-ac", "a", "c", PairStatus::Evaluated),
        observe(&run, "pair-bc", "b", "c", PairStatus::Evaluated),
    ];
    let analysis = analyze(&run, &observations);
    assert_eq!(analysis.groups.len(), 1);
    let group = &analysis.groups[0];
    assert!(group.common_source_warning);
    assert_eq!(
        group.explanation_summary.as_deref(),
        Some(
            "group-summary-v1 submissions=3 strong_edges=3 evaluated_pairs=3 shared_source_registry_ids=[alpha-src,zeta-src]"
        )
    );
    let summary = group.explanation_summary.as_deref().unwrap_or_default();
    assert!(!summary.contains("bravo"));
    assert!(!summary.contains("charlie"));
}

#[test]
fn out_of_scope_observation_is_rejected_with_redacted_diagnostic() {
    let run = prepare_files(
        &[("a", "text one"), ("b", "text two")],
        Vec::new(),
        Vec::new(),
    );
    let observation = TestObservation {
        pair_id: "pair-ghost".to_owned(),
        left_id: "ghost-submission".to_owned(),
        right_id: "b".to_owned(),
        status: PairStatus::Evaluated,
        ratio: None,
        evidence: Vec::new(),
    };
    let borrowed = [observation.borrowed()];
    let error = analyze_groups(&run, &borrowed).expect_err("out-of-scope observation fails");
    assert_eq!(error.code, "group_observation_out_of_scope");
    assert!(!error.message.contains("ghost"));
    assert!(!error.message.contains("pair-ghost"));
}

#[test]
fn mismatched_evidence_span_cannot_forge_source_annotation() {
    let run = prepare_files(
        &[("a", SHARED_TEXT), ("b", SHARED_TEXT)],
        vec![source("starter", "template", &[("f1", SHARED_TEXT)])],
        Vec::new(),
    );
    let mut observation = observe(&run, "pair-ab", "a", "b", PairStatus::Evaluated);
    assert!(!observation.evidence.is_empty());
    observation.evidence[0].left.file_id = "forged-file".to_owned();
    observation.evidence[0].left.content_sha256 = "0".repeat(64);
    let borrowed = [observation.borrowed()];
    let error =
        analyze_groups(&run, &borrowed).expect_err("mismatched evidence must not be annotated");
    assert_eq!(error.code, "group_evidence_unresolved");
    assert!(!error.message.contains("forged-file"));
}
