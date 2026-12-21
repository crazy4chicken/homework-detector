mod common;

use std::collections::BTreeSet;

use common::{
    DEFAULT_FILE_ID, RUN_COHORT, input_with, manifest_for, memberships, param, seal, sha256_hex,
    submission, text_file,
};
use homework_core::coverage::{
    CandidateRecall, CoverageReason, ExhaustiveRecallReference, PairCoverageObservation,
    PairStatus, ReasonCount, build_coverage_ledger, eligible_pair_ids, measure_candidate_recall,
    reconcile_coverage_ledger,
};
use homework_core::{
    CandidateIndexSpec, CandidatePolicy, CandidateSignal, ComparisonMode, DetectionError,
    ExclusionReason, MediaType, PreparedRun, RawFile, Submission,
};

struct Fixture {
    prepared: PreparedRun,
    policy: Option<CandidatePolicy>,
}

fn invalid_file(file_id: &str) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: "bad.txt".to_owned(),
        media_type: MediaType::Text,
        content_base64: "!!!".to_owned(),
        content_sha256: "0".repeat(64),
    }
}

fn candidate_policy(budget: Option<u64>, approximate: bool) -> CandidatePolicy {
    CandidatePolicy {
        signals: vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        budget_pair_ceiling: budget,
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: approximate.then(|| CandidateIndexSpec {
            version: "approx-index-1".to_owned(),
            parameters: vec![param("nprobe", "8")],
        }),
    }
}

fn fixture(
    submissions: Vec<Submission>,
    mode: ComparisonMode,
    policy: Option<CandidatePolicy>,
) -> Fixture {
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|submission| (submission.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let mut manifest = manifest_for(&[RUN_COHORT]);
    manifest.mode = mode;
    if policy.is_some() {
        manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
        manifest.versions.candidate_index_parameters = vec![param("ann", "unit")];
    }
    manifest.candidate_policy = policy.clone();
    let run = seal(input_with(submissions, cohorts, manifest));
    let prepared = match run.prepare() {
        Ok(prepared) => prepared,
        Err(error) => panic!("fixture should prepare: {error:?}"),
    };
    Fixture { prepared, policy }
}

fn valid_fixture() -> Fixture {
    fixture(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"alpha unique body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta unique body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma unique body")]),
        ],
        ComparisonMode::Exhaustive,
        None,
    )
}

fn pair_ids(prepared: &PreparedRun) -> Vec<String> {
    eligible_pair_ids(prepared).collect()
}

fn expect_error<T>(result: Result<T, DetectionError>, code: &str) {
    match result {
        Ok(_) => panic!("expected coverage error `{code}`"),
        Err(error) => {
            assert_eq!(error.code, code);
            assert!(!error.message.is_empty());
        }
    }
}

#[test]
fn wire_labels_and_exclusion_reason_mapping_are_closed() {
    assert_eq!(PairStatus::Evaluated.as_str(), "evaluated");
    assert_eq!(PairStatus::Partial.as_str(), "partial");
    assert_eq!(PairStatus::NotEvaluated.as_str(), "not_evaluated");
    assert_eq!(
        CoverageReason::ALL.map(CoverageReason::as_str),
        [
            "blocking",
            "budget",
            "invalid_content",
            "excluded_scope",
            "unsupported_media",
            "other"
        ]
    );
    for reason in [
        ExclusionReason::Unreadable,
        ExclusionReason::UnsafePath,
        ExclusionReason::Undecodable,
        ExclusionReason::HashMismatch,
        ExclusionReason::DuplicateSubmissionId,
        ExclusionReason::DuplicateFileId,
    ] {
        assert_eq!(
            CoverageReason::from_exclusion_reason(reason),
            CoverageReason::InvalidContent
        );
    }
    assert_eq!(
        CoverageReason::from_exclusion_reason(ExclusionReason::UnsupportedMedia),
        CoverageReason::UnsupportedMedia
    );
    assert_eq!(
        CoverageReason::from_exclusion_reason(ExclusionReason::MissingScope),
        CoverageReason::ExcludedScope
    );
    assert_eq!(
        CoverageReason::from_exclusion_reason(ExclusionReason::UnauthorizedCrossCohort),
        CoverageReason::ExcludedScope
    );
    assert_eq!(
        CoverageReason::from_exclusion_reason(ExclusionReason::Oversized),
        CoverageReason::Other
    );
    assert_eq!(
        CoverageReason::from_exclusion_reason(ExclusionReason::Other),
        CoverageReason::Other
    );
}

#[test]
fn exhaustive_pair_ids_match_enumeration_and_ledger_reconciles() {
    let Fixture { prepared, policy } = valid_fixture();
    assert!(policy.is_none());

    let enumerated: Vec<String> = prepared
        .exhaustive_pairs()
        .expect("exhaustive enumeration")
        .map(|pair| pair.pair_id)
        .collect();
    assert_eq!(enumerated, pair_ids(&prepared));

    let observations: Vec<PairCoverageObservation> = pair_ids(&prepared)
        .into_iter()
        .map(PairCoverageObservation::evaluated)
        .collect();
    let ledger = build_coverage_ledger(&prepared, None, &observations, None)
        .expect("exhaustive ledger should build");

    assert_eq!(ledger.scope, *prepared.scope());
    assert_eq!(ledger.mode, ComparisonMode::Exhaustive);
    assert_eq!(ledger.eligible_pairs, 3);
    assert_eq!(ledger.candidate_pairs, 3);
    assert_eq!(ledger.evaluated_pairs, 3);
    assert_eq!(ledger.partial_pairs, 0);
    assert_eq!(ledger.not_evaluated_pairs, 0);
    assert!(ledger.not_evaluated_by_reason.is_empty());
    assert!(ledger.complete);
    assert!(ledger.inclusion_rules.contains("exhaustive"));
    assert_eq!(ledger.enumeration_rule, None);
    assert_eq!(ledger.approximation, None);
    assert_eq!(
        ledger.recall,
        CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        }
    );
    reconcile_coverage_ledger(&ledger, &prepared, None, &observations, None)
        .expect("exhaustive ledger should reconcile");

    let mut wrong_complete = ledger.clone();
    wrong_complete.complete = false;
    expect_error(
        reconcile_coverage_ledger(&wrong_complete, &prepared, None, &observations, None),
        "coverage_complete_mismatch",
    );

    let mut wrong_count = ledger.clone();
    wrong_count.evaluated_pairs = 2;
    wrong_count.not_evaluated_pairs = 1;
    wrong_count.complete = false;
    wrong_count.not_evaluated_by_reason = vec![ReasonCount {
        reason: CoverageReason::Other,
        count: 1,
    }];
    expect_error(
        reconcile_coverage_ledger(&wrong_count, &prepared, None, &observations, None),
        "coverage_count_mismatch",
    );

    let mut wrong_reason = ledger.clone();
    wrong_reason.not_evaluated_by_reason = vec![ReasonCount {
        reason: CoverageReason::Other,
        count: 1,
    }];
    expect_error(
        reconcile_coverage_ledger(&wrong_reason, &prepared, None, &observations, None),
        "coverage_reason_count_mismatch",
    );

    let mut wrong_rules = ledger.clone();
    wrong_rules.inclusion_rules = "   ".to_owned();
    expect_error(
        reconcile_coverage_ledger(&wrong_rules, &prepared, None, &observations, None),
        "coverage_rule_mismatch",
    );

    let mut wrong_recall = ledger.clone();
    wrong_recall.recall = CandidateRecall::Unknown {
        method_version: "different".to_owned(),
        blind_spots: Vec::new(),
    };
    expect_error(
        reconcile_coverage_ledger(&wrong_recall, &prepared, None, &observations, None),
        "coverage_recall_mismatch",
    );
}

#[test]
fn exhaustive_partial_pairs_and_exclusions_reconcile() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission(
                "a",
                vec![
                    text_file(DEFAULT_FILE_ID, b"shared passage"),
                    invalid_file("f2"),
                ],
            ),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"shared passage")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"other passage")]),
        ],
        ComparisonMode::Exhaustive,
        None,
    );
    assert!(policy.is_none());

    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 3);
    let observations = vec![
        PairCoverageObservation::partial(ids[0].clone(), vec![CoverageReason::InvalidContent]),
        PairCoverageObservation::partial(ids[1].clone(), vec![CoverageReason::InvalidContent]),
        PairCoverageObservation::evaluated(ids[2].clone()),
    ];
    let ledger = build_coverage_ledger(&prepared, None, &observations, None)
        .expect("partial ledger should build");
    assert_eq!(ledger.eligible_pairs, 3);
    assert_eq!(ledger.candidate_pairs, 3);
    assert_eq!(ledger.evaluated_pairs, 3);
    assert_eq!(ledger.partial_pairs, 2);
    assert_eq!(ledger.not_evaluated_pairs, 0);
    assert!(!ledger.complete, "partial coverage is not complete");
    reconcile_coverage_ledger(&ledger, &prepared, None, &observations, None)
        .expect("partial ledger should reconcile");

    let mut evaluated_with_exclusion = observations.clone();
    evaluated_with_exclusion[0] = PairCoverageObservation::evaluated(ids[0].clone());
    expect_error(
        build_coverage_ledger(&prepared, None, &evaluated_with_exclusion, None),
        "invalid_pair_status",
    );

    let mut partial_without_exclusion = observations.clone();
    partial_without_exclusion[2] =
        PairCoverageObservation::partial(ids[2].clone(), vec![CoverageReason::InvalidContent]);
    expect_error(
        build_coverage_ledger(&prepared, None, &partial_without_exclusion, None),
        "partial_without_exclusion",
    );

    let mut partial_wrong_reason = observations.clone();
    partial_wrong_reason[0] =
        PairCoverageObservation::partial(ids[0].clone(), vec![CoverageReason::Other]);
    expect_error(
        build_coverage_ledger(&prepared, None, &partial_wrong_reason, None),
        "partial_reason_mismatch",
    );

    let mut not_evaluated_content_bearing = observations.clone();
    not_evaluated_content_bearing[0] =
        PairCoverageObservation::not_evaluated(ids[0].clone(), CoverageReason::Other);
    expect_error(
        build_coverage_ledger(&prepared, None, &not_evaluated_content_bearing, None),
        "invalid_pair_status",
    );
}

#[test]
fn content_ineligible_pairs_use_highest_priority_exclusion_reason() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission("a", vec![invalid_file("f1")]),
            submission("b", Vec::new()),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"valid body")]),
        ],
        ComparisonMode::Exhaustive,
        None,
    );
    assert!(policy.is_none());

    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 3);
    let observations = vec![
        PairCoverageObservation::not_evaluated(ids[0].clone(), CoverageReason::InvalidContent),
        PairCoverageObservation::not_evaluated(ids[1].clone(), CoverageReason::InvalidContent),
        PairCoverageObservation::not_evaluated(ids[2].clone(), CoverageReason::Other),
    ];
    let ledger = build_coverage_ledger(&prepared, None, &observations, None)
        .expect("content-ineligible ledger should build");
    assert_eq!(ledger.eligible_pairs, 3);
    assert_eq!(ledger.candidate_pairs, 3);
    assert_eq!(ledger.evaluated_pairs, 0);
    assert_eq!(ledger.partial_pairs, 0);
    assert_eq!(ledger.not_evaluated_pairs, 3);
    assert_eq!(
        ledger.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::InvalidContent,
                count: 2,
            },
            ReasonCount {
                reason: CoverageReason::Other,
                count: 1,
            },
        ]
    );
    assert_eq!(ledger.reason_count(CoverageReason::InvalidContent), 2);
    assert_eq!(ledger.reason_count(CoverageReason::Budget), 0);
    assert!(!ledger.complete);
    reconcile_coverage_ledger(&ledger, &prepared, None, &observations, None)
        .expect("content-ineligible ledger should reconcile");

    let mut wrong_precedence = observations.clone();
    wrong_precedence[0] =
        PairCoverageObservation::not_evaluated(ids[0].clone(), CoverageReason::Other);
    expect_error(
        build_coverage_ledger(&prepared, None, &wrong_precedence, None),
        "invalid_pair_status",
    );

    let mut missing = observations.clone();
    missing.pop();
    expect_error(
        build_coverage_ledger(&prepared, None, &missing, None),
        "missing_coverage_observation",
    );

    let mut duplicate = observations.clone();
    duplicate[1] = duplicate[0].clone();
    expect_error(
        build_coverage_ledger(&prepared, None, &duplicate, None),
        "duplicate_coverage_observation",
    );

    let mut unknown = observations.clone();
    unknown.push(PairCoverageObservation::evaluated("0".repeat(64)));
    expect_error(
        build_coverage_ledger(&prepared, None, &unknown, None),
        "unknown_coverage_observation",
    );
}

#[test]
fn candidate_ledger_reports_incomplete_coverage_and_approximation() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission(
                "a",
                vec![
                    text_file(DEFAULT_FILE_ID, b"alpha unique body"),
                    invalid_file("f2"),
                ],
            ),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta unique body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma unique body")]),
            submission("d", vec![text_file(DEFAULT_FILE_ID, b"delta unique body")]),
        ],
        ComparisonMode::Candidate,
        Some(candidate_policy(Some(2), true)),
    );
    let policy = policy.as_ref();
    assert!(policy.is_some());

    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 6);
    // Pair order for sorted submissions a,b,c,d: (a,b),(a,c),(a,d),(b,c),(b,d),(c,d).
    let observations = vec![
        PairCoverageObservation::partial(ids[0].clone(), vec![CoverageReason::InvalidContent]),
        PairCoverageObservation::not_evaluated(ids[1].clone(), CoverageReason::Budget),
        PairCoverageObservation::not_evaluated(ids[2].clone(), CoverageReason::Budget),
        PairCoverageObservation::evaluated(ids[3].clone()),
        PairCoverageObservation::not_evaluated(ids[4].clone(), CoverageReason::Blocking),
        PairCoverageObservation::not_evaluated(ids[5].clone(), CoverageReason::Blocking),
    ];
    let ledger = build_coverage_ledger(&prepared, policy, &observations, None)
        .expect("candidate ledger should build");

    assert_eq!(ledger.mode, ComparisonMode::Candidate);
    assert_eq!(ledger.eligible_pairs, 6);
    assert_eq!(ledger.candidate_pairs, 4);
    assert_eq!(ledger.evaluated_pairs, 2);
    assert_eq!(ledger.partial_pairs, 1);
    assert_eq!(ledger.not_evaluated_pairs, 4);
    assert_eq!(
        ledger.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::Blocking,
                count: 2,
            },
            ReasonCount {
                reason: CoverageReason::Budget,
                count: 2,
            },
        ]
    );
    assert!(!ledger.complete, "candidate coverage is always incomplete");
    assert!(ledger.inclusion_rules.contains("candidate-nomination-v1"));
    assert!(ledger.inclusion_rules.contains("budget_pair_ceiling 2"));
    let enumeration_rule = ledger
        .enumeration_rule
        .as_ref()
        .expect("candidate mode requires an authorized enumeration rule");
    assert!(enumeration_rule.contains("candidate-nomination-v1"));
    assert_eq!(
        ledger.approximation,
        Some(homework_core::coverage::Approximation {
            index_version: "approx-index-1".to_owned(),
            parameters: vec![param("nprobe", "8")],
        })
    );
    assert_eq!(
        ledger.recall,
        CandidateRecall::Unknown {
            method_version: "candidate-nomination-v1".to_owned(),
            blind_spots: vec![
                "non-nominated pairs".to_owned(),
                "budget-dropped pairs".to_owned(),
                "approximate index: approx-index-1".to_owned(),
            ],
        }
    );
    reconcile_coverage_ledger(&ledger, &prepared, policy, &observations, None)
        .expect("candidate ledger should reconcile");

    let mut wrong_complete = ledger.clone();
    wrong_complete.complete = true;
    expect_error(
        reconcile_coverage_ledger(&wrong_complete, &prepared, policy, &observations, None),
        "coverage_complete_mismatch",
    );

    let mut wrong_candidate_count = ledger.clone();
    wrong_candidate_count.candidate_pairs = 6;
    expect_error(
        reconcile_coverage_ledger(
            &wrong_candidate_count,
            &prepared,
            policy,
            &observations,
            None,
        ),
        "coverage_count_mismatch",
    );

    let mut wrong_approximation = ledger.clone();
    wrong_approximation.approximation = None;
    expect_error(
        reconcile_coverage_ledger(&wrong_approximation, &prepared, policy, &observations, None),
        "coverage_approximation_mismatch",
    );

    let mut wrong_enumeration = ledger.clone();
    wrong_enumeration.enumeration_rule = None;
    expect_error(
        reconcile_coverage_ledger(&wrong_enumeration, &prepared, policy, &observations, None),
        "coverage_rule_mismatch",
    );

    let mut wrong_blind_spots = ledger.clone();
    wrong_blind_spots.recall = CandidateRecall::Unknown {
        method_version: "candidate-nomination-v1".to_owned(),
        blind_spots: vec![
            "non-nominated pairs".to_owned(),
            "budget-dropped pairs".to_owned(),
        ],
    };
    expect_error(
        reconcile_coverage_ledger(&wrong_blind_spots, &prepared, policy, &observations, None),
        "coverage_recall_mismatch",
    );

    expect_error(
        build_coverage_ledger(&prepared, None, &observations, None),
        "incoherent_candidate_mode",
    );

    let mut mismatched_policy = policy.cloned().expect("candidate policy");
    mismatched_policy.budget_pair_ceiling = Some(4);
    expect_error(
        build_coverage_ledger(&prepared, Some(&mismatched_policy), &observations, None),
        "candidate_policy_mismatch",
    );
    expect_error(
        reconcile_coverage_ledger(
            &ledger,
            &prepared,
            Some(&mismatched_policy),
            &observations,
            None,
        ),
        "candidate_policy_mismatch",
    );
    let candidate_ids: BTreeSet<String> = ids.iter().cloned().collect();
    expect_error(
        measure_candidate_recall(&prepared, Some(&mismatched_policy), &candidate_ids, None),
        "candidate_policy_mismatch",
    );

    let mut excessive_budget_drop = observations.clone();
    excessive_budget_drop[4] = PairCoverageObservation::evaluated(ids[4].clone());
    expect_error(
        build_coverage_ledger(&prepared, policy, &excessive_budget_drop, None),
        "budget_ceiling_inconsistent",
    );

    let Fixture {
        prepared: unbounded_prepared,
        policy: unbounded_policy,
    } = fixture(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"alpha unique body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta unique body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma unique body")]),
        ],
        ComparisonMode::Candidate,
        Some(candidate_policy(None, false)),
    );
    let unbounded_policy = unbounded_policy.as_ref();
    let unbounded_ids = pair_ids(&unbounded_prepared);
    let mut unbounded_observations: Vec<PairCoverageObservation> = unbounded_ids
        .iter()
        .cloned()
        .map(PairCoverageObservation::evaluated)
        .collect();
    unbounded_observations[0] =
        PairCoverageObservation::not_evaluated(unbounded_ids[0].clone(), CoverageReason::Budget);
    expect_error(
        build_coverage_ledger(
            &unbounded_prepared,
            unbounded_policy,
            &unbounded_observations,
            None,
        ),
        "budget_reason_without_ceiling",
    );
}

#[test]
fn candidate_union_without_budget_drops_must_fit_ceiling() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"alpha unique body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta unique body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma unique body")]),
        ],
        ComparisonMode::Candidate,
        Some(candidate_policy(Some(1), false)),
    );
    let policy = policy.as_ref();
    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 3);
    let observations: Vec<PairCoverageObservation> = ids
        .into_iter()
        .map(PairCoverageObservation::evaluated)
        .collect();
    expect_error(
        build_coverage_ledger(&prepared, policy, &observations, None),
        "budget_ceiling_inconsistent",
    );
}

#[test]
fn mandatory_exact_content_pairs_must_be_evaluated() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"identical body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"identical body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"different body")]),
        ],
        ComparisonMode::Candidate,
        Some(candidate_policy(Some(1), false)),
    );
    let policy = policy.as_ref();
    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 3);
    // Pair (a,b) is a mandatory exact-content candidate.
    let mut observations = vec![
        PairCoverageObservation::evaluated(ids[0].clone()),
        PairCoverageObservation::not_evaluated(ids[1].clone(), CoverageReason::Blocking),
        PairCoverageObservation::not_evaluated(ids[2].clone(), CoverageReason::Blocking),
    ];
    let ledger = build_coverage_ledger(&prepared, policy, &observations, None)
        .expect("mandatory pair ledger should build");
    assert_eq!(ledger.candidate_pairs, 1);
    assert_eq!(ledger.evaluated_pairs, 1);
    assert_eq!(ledger.not_evaluated_pairs, 2);
    reconcile_coverage_ledger(&ledger, &prepared, policy, &observations, None)
        .expect("mandatory pair ledger should reconcile");

    observations[0] =
        PairCoverageObservation::not_evaluated(ids[0].clone(), CoverageReason::Blocking);
    expect_error(
        build_coverage_ledger(&prepared, policy, &observations, None),
        "mandatory_pair_not_evaluated",
    );

    observations[0] =
        PairCoverageObservation::not_evaluated(ids[0].clone(), CoverageReason::Budget);
    expect_error(
        build_coverage_ledger(&prepared, policy, &observations, None),
        "mandatory_pair_not_evaluated",
    );
}

#[test]
fn recall_is_validated_only_for_a_matching_reference() {
    let Fixture { prepared, .. } = valid_fixture();
    let ids = pair_ids(&prepared);
    let observations: Vec<PairCoverageObservation> = ids
        .iter()
        .cloned()
        .map(PairCoverageObservation::evaluated)
        .collect();

    let reference = ExhaustiveRecallReference::for_prepared(
        &prepared,
        vec![ids[0].clone(), ids[1].clone()],
        "exhaustive-v1",
    );
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&reference))
        .expect("recall ledger should build");
    assert_eq!(
        ledger.recall,
        CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-v1".to_owned(),
        }
    );
    reconcile_coverage_ledger(&ledger, &prepared, None, &observations, Some(&reference))
        .expect("recall ledger should reconcile");

    let mut wrong_digest = reference.clone();
    wrong_digest.input_snapshot_sha256 = sha256_hex(b"other snapshot");
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&wrong_digest))
        .expect("mismatched reference should still build");
    assert!(matches!(
        ledger.recall,
        CandidateRecall::Unknown { ref method_version, .. } if method_version == "exhaustive-mode"
    ));
    reconcile_coverage_ledger(&ledger, &prepared, None, &observations, Some(&wrong_digest))
        .expect("mismatched reference should reconcile as unknown");

    let mut wrong_unknown_method = ledger.clone();
    wrong_unknown_method.recall = CandidateRecall::Unknown {
        method_version: "different".to_owned(),
        blind_spots: Vec::new(),
    };
    expect_error(
        reconcile_coverage_ledger(
            &wrong_unknown_method,
            &prepared,
            None,
            &observations,
            Some(&wrong_digest),
        ),
        "coverage_recall_mismatch",
    );

    let mut wrong_scope = reference.clone();
    wrong_scope.scope.assignment_id = "other-assignment".to_owned();
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&wrong_scope))
        .expect("scope-mismatched reference should still build");
    assert!(matches!(ledger.recall, CandidateRecall::Unknown { .. }));

    let mut unknown_pair = reference.clone();
    unknown_pair.reference_pair_ids.push("0".repeat(64));
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&unknown_pair))
        .expect("unknown reference pair should still build");
    assert!(matches!(ledger.recall, CandidateRecall::Unknown { .. }));

    let mut duplicate_pair = reference.clone();
    duplicate_pair.reference_pair_ids.push(ids[0].clone());
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&duplicate_pair))
        .expect("duplicate reference pair should still build");
    assert!(matches!(ledger.recall, CandidateRecall::Unknown { .. }));

    let mut empty_reference = reference.clone();
    empty_reference.reference_pair_ids.clear();
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&empty_reference))
        .expect("empty reference should still build");
    assert!(matches!(ledger.recall, CandidateRecall::Unknown { .. }));
    reconcile_coverage_ledger(
        &ledger,
        &prepared,
        None,
        &observations,
        Some(&empty_reference),
    )
    .expect("empty reference ledger should reconcile as unknown");

    let mut empty_label = reference.clone();
    empty_label.reference = "   ".to_owned();
    let ledger = build_coverage_ledger(&prepared, None, &observations, Some(&empty_label))
        .expect("empty reference label should still build");
    assert!(matches!(ledger.recall, CandidateRecall::Unknown { .. }));

    let all_candidates: BTreeSet<String> = ids.iter().cloned().collect();
    assert!(matches!(
        measure_candidate_recall(&prepared, None, &all_candidates, Some(&empty_reference))
            .expect("measure empty reference recall"),
        CandidateRecall::Unknown { ref method_version, .. } if method_version == "exhaustive-mode"
    ));
    assert_eq!(
        measure_candidate_recall(&prepared, None, &all_candidates, Some(&reference))
            .expect("measure recall"),
        CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-v1".to_owned(),
        }
    );

    let subset: BTreeSet<String> = std::iter::once(ids[0].clone()).collect();
    assert_eq!(
        measure_candidate_recall(&prepared, None, &subset, Some(&reference))
            .expect("measure partial recall"),
        CandidateRecall::Validated {
            estimate: 0.5,
            lower: 0.5,
            upper: 0.5,
            confidence_level: 1.0,
            reference: "exhaustive-v1".to_owned(),
        }
    );
    let expected_subset_recall = 1.0 / 3.0;
    assert_eq!(
        measure_candidate_recall(&prepared, None, &subset, None)
            .expect("measure exhaustive subset recall"),
        CandidateRecall::Validated {
            estimate: expected_subset_recall,
            lower: expected_subset_recall,
            upper: expected_subset_recall,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        }
    );

    let mut candidate_with_unknown = all_candidates.clone();
    candidate_with_unknown.insert("0".repeat(64));
    assert!(matches!(
        measure_candidate_recall(&prepared, None, &candidate_with_unknown, Some(&reference))
            .expect("measure invalid candidate set"),
        CandidateRecall::Unknown { .. }
    ));
    assert!(matches!(
        measure_candidate_recall(&prepared, None, &candidate_with_unknown, None)
            .expect("measure invalid candidate set without reference"),
        CandidateRecall::Unknown { ref method_version, .. } if method_version == "exhaustive-mode"
    ));
    assert_eq!(
        measure_candidate_recall(&prepared, None, &all_candidates, None)
            .expect("measure without reference"),
        CandidateRecall::Validated {
            estimate: 1.0,
            lower: 1.0,
            upper: 1.0,
            confidence_level: 1.0,
            reference: "exhaustive-complete-enumeration".to_owned(),
        }
    );
}

#[test]
fn candidate_mode_uses_matching_reference_for_validated_recall() {
    let Fixture { prepared, policy } = fixture(
        vec![
            submission("a", vec![text_file(DEFAULT_FILE_ID, b"alpha unique body")]),
            submission("b", vec![text_file(DEFAULT_FILE_ID, b"beta unique body")]),
            submission("c", vec![text_file(DEFAULT_FILE_ID, b"gamma unique body")]),
        ],
        ComparisonMode::Candidate,
        Some(candidate_policy(Some(1), false)),
    );
    let policy = policy.as_ref();
    let ids = pair_ids(&prepared);
    assert_eq!(ids.len(), 3);
    let observations = vec![
        PairCoverageObservation::evaluated(ids[0].clone()),
        PairCoverageObservation::not_evaluated(ids[1].clone(), CoverageReason::Budget),
        PairCoverageObservation::not_evaluated(ids[2].clone(), CoverageReason::Blocking),
    ];
    let reference = ExhaustiveRecallReference::for_prepared(
        &prepared,
        vec![ids[0].clone(), ids[1].clone()],
        "exhaustive-v1",
    );
    let ledger = build_coverage_ledger(&prepared, policy, &observations, Some(&reference))
        .expect("candidate recall ledger should build");
    // Candidate union before budget trimming is evaluated/partial plus budget-dropped.
    assert_eq!(ledger.candidate_pairs, 2);
    assert_eq!(ledger.evaluated_pairs, 1);
    assert_eq!(
        ledger.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::Blocking,
                count: 1,
            },
            ReasonCount {
                reason: CoverageReason::Budget,
                count: 1,
            },
        ]
    );
    // Pair ids[1] is in the reference but was dropped by the budget, so it is
    // not a recall hit; only the one post-budget evaluated reference pair counts.
    assert_eq!(
        ledger.recall,
        CandidateRecall::Validated {
            estimate: 0.5,
            lower: 0.5,
            upper: 0.5,
            confidence_level: 1.0,
            reference: "exhaustive-v1".to_owned(),
        }
    );
    assert!(!ledger.complete);
    reconcile_coverage_ledger(&ledger, &prepared, policy, &observations, Some(&reference))
        .expect("candidate recall ledger should reconcile");

    let dropped_reference = ExhaustiveRecallReference::for_prepared(
        &prepared,
        vec![ids[1].clone()],
        "exhaustive-dropped",
    );
    let dropped_ledger =
        build_coverage_ledger(&prepared, policy, &observations, Some(&dropped_reference))
            .expect("explicit dropped target ledger should build");
    assert_eq!(dropped_ledger.candidate_pairs, 2);
    assert_eq!(
        dropped_ledger.recall,
        CandidateRecall::Validated {
            estimate: 0.0,
            lower: 0.0,
            upper: 0.0,
            confidence_level: 1.0,
            reference: "exhaustive-dropped".to_owned(),
        }
    );
    reconcile_coverage_ledger(
        &dropped_ledger,
        &prepared,
        policy,
        &observations,
        Some(&dropped_reference),
    )
    .expect("explicit dropped target ledger should reconcile");

    let empty_reference =
        ExhaustiveRecallReference::for_prepared(&prepared, Vec::new(), "exhaustive-empty");
    let ledger = build_coverage_ledger(&prepared, policy, &observations, Some(&empty_reference))
        .expect("empty reference ledger should build");
    assert!(matches!(
        ledger.recall,
        CandidateRecall::Unknown {
            ref method_version,
            ref blind_spots,
        } if method_version == "candidate-nomination-v1"
            && blind_spots.iter().any(|spot| spot == "non-nominated pairs")
            && blind_spots.iter().any(|spot| spot == "budget-dropped pairs")
    ));
    reconcile_coverage_ledger(
        &ledger,
        &prepared,
        policy,
        &observations,
        Some(&empty_reference),
    )
    .expect("empty reference candidate ledger should reconcile");

    let mut tampered = ledger.clone();
    tampered.recall = CandidateRecall::Unknown {
        method_version: "candidate-nomination-v1".to_owned(),
        blind_spots: vec!["non-nominated pairs".to_owned()],
    };
    expect_error(
        reconcile_coverage_ledger(
            &tampered,
            &prepared,
            policy,
            &observations,
            Some(&reference),
        ),
        "coverage_recall_mismatch",
    );
}
