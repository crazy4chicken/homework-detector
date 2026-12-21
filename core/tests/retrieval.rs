mod common;

use std::collections::BTreeMap;

use common::{
    RUN_COHORT, input_with, manifest_for, memberships, param, seal, submission, text_file,
};
use homework_core::lexical::compare_submissions;
use homework_core::retrieval::{PairRetrievalDiagnostics, PlannedPair, RetrievalPlan};
use homework_core::{
    CandidateIndexSpec, CandidatePolicy, CandidateRecall, CandidateSignal, ComparisonMode,
    CoverageReason, PairStatus, PreparedRun, RawFile, ReasonCount, SnapshotSubmission,
};

fn policy(
    signals: &[CandidateSignal],
    budget_pair_ceiling: Option<u64>,
    approximate: bool,
) -> CandidatePolicy {
    CandidatePolicy {
        signals: signals.to_vec(),
        budget_pair_ceiling,
        blocking_policy_version: "candidate-nomination-v1".to_owned(),
        approximate_index: if approximate {
            Some(CandidateIndexSpec {
                version: "approx-index-1".to_owned(),
                parameters: vec![param("nprobe", "8")],
            })
        } else {
            None
        },
    }
}

fn build_prepared(
    specs: &[(&str, Vec<RawFile>)],
    mode: ComparisonMode,
    candidate_policy: Option<CandidatePolicy>,
) -> PreparedRun {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    manifest.mode = mode;
    manifest.candidate_policy = candidate_policy;
    if mode == ComparisonMode::Candidate {
        manifest.versions.candidate_index_version = Some("candidate-index-1".to_owned());
        manifest.versions.candidate_index_parameters = vec![param("nlist", "16")];
    }
    let submissions = specs
        .iter()
        .map(|(id, files)| submission(id, files.clone()))
        .collect();
    let entries: Vec<(&str, &str)> = specs.iter().map(|(id, _)| (*id, RUN_COHORT)).collect();
    let cohorts = memberships(&entries);
    seal(input_with(submissions, cohorts, manifest))
        .prepare()
        .expect("test run should prepare")
}

fn mismatched_file(file_id: &str, content: &[u8]) -> RawFile {
    let mut file = text_file(file_id, content);
    file.content_sha256 = "0".repeat(64);
    file
}

fn pair_ref<'a>(plan: &'a RetrievalPlan, left: &str, right: &str) -> &'a PlannedPair {
    let (first, second) = if left <= right {
        (left, right)
    } else {
        (right, left)
    };
    plan.pairs
        .iter()
        .find(|pair| pair.left_submission_id == first && pair.right_submission_id == second)
        .unwrap_or_else(|| panic!("missing planned pair {first}-{second}"))
}

fn submission_ref<'a>(run: &'a PreparedRun, id: &str) -> &'a SnapshotSubmission {
    run.submissions()
        .iter()
        .find(|submission| submission.submission_id() == id)
        .expect("submission exists")
}

fn pair_id_for(specs: &[(&str, Vec<RawFile>)], left: &str, right: &str) -> String {
    let run = build_prepared(specs, ComparisonMode::Exhaustive, None);
    let plan = run
        .exhaustive_plan()
        .expect("exhaustive planning should succeed");
    pair_ref(&plan, left, right).pair_id.clone()
}

/// Distinct-token filler: tokens differ by tag and index, giving many distinct
/// 5-grams while each token itself is short.
fn filler(tag: &str, count: usize) -> String {
    let mut text = String::new();
    for index in 0..count {
        text.push_str(tag);
        text.push_str(&format!("{index:02} "));
    }
    text
}

#[test]
fn exhaustive_plan_reconciles_partial_and_no_file_reasons() {
    let specs = vec![
        (
            "a",
            vec![text_file(
                "f1",
                b"alpha unique content for submission aaaaa",
            )],
        ),
        (
            "b",
            vec![text_file("f1", b"beta unique content for submission bbbbb")],
        ),
        ("c", vec![mismatched_file("bad", b"corrupt digest")]),
        ("d", Vec::new()),
        (
            "e",
            vec![
                text_file("f1", b"essay e valid content"),
                mismatched_file("bad", b"other corrupt"),
            ],
        ),
    ];
    let run = build_prepared(&specs, ComparisonMode::Exhaustive, None);
    let plan = run
        .exhaustive_plan()
        .expect("exhaustive planning should succeed");

    assert_eq!(plan.mode, ComparisonMode::Exhaustive);
    assert_eq!(plan.scope, run.scope().clone());
    assert!(plan.enabled_signals.is_empty());
    assert_eq!(plan.pairs.len(), 10);
    for window in plan.pairs.windows(2) {
        assert!(window[0].pair_id < window[1].pair_id);
    }

    let ab = pair_ref(&plan, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    assert!(ab.reason_codes.is_empty());
    assert_eq!(ab.diagnostics, PairRetrievalDiagnostics::default());

    let ae = pair_ref(&plan, "a", "e");
    assert_eq!(ae.status, PairStatus::Partial);
    assert_eq!(ae.reason_codes, vec![CoverageReason::InvalidContent]);

    // Both sides have no admitted file: invalid_content takes precedence over
    // other (no files on `d`).
    let cd = pair_ref(&plan, "c", "d");
    assert_eq!(cd.status, PairStatus::NotEvaluated);
    assert_eq!(cd.reason_codes, vec![CoverageReason::InvalidContent]);

    let bd = pair_ref(&plan, "b", "d");
    assert_eq!(bd.status, PairStatus::NotEvaluated);
    assert_eq!(bd.reason_codes, vec![CoverageReason::Other]);

    let ce = pair_ref(&plan, "c", "e");
    assert_eq!(ce.status, PairStatus::NotEvaluated);
    assert_eq!(ce.reason_codes, vec![CoverageReason::InvalidContent]);

    // `d` has no admitted file, but `e` has an excluded file, so the mapped
    // exclusion reason across both sides is invalid_content rather than other.
    let de = pair_ref(&plan, "d", "e");
    assert_eq!(de.status, PairStatus::NotEvaluated);
    assert_eq!(de.reason_codes, vec![CoverageReason::InvalidContent]);

    let coverage = &plan.coverage;
    assert_eq!(coverage.scope, plan.scope);
    assert_eq!(coverage.mode, ComparisonMode::Exhaustive);
    assert_eq!(coverage.eligible_pairs, 10);
    assert_eq!(coverage.candidate_pairs, 10);
    assert_eq!(coverage.evaluated_pairs, 3);
    assert_eq!(coverage.partial_pairs, 2);
    assert_eq!(coverage.not_evaluated_pairs, 7);
    assert!(!coverage.complete);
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
    match &coverage.recall {
        CandidateRecall::Validated { estimate, .. } => assert_eq!(*estimate, 1.0),
        other => panic!("unexpected exhaustive recall: {other:?}"),
    }
    assert!(coverage.approximation.is_none());
    assert!(!coverage.inclusion_rules.is_empty());
    assert!(coverage.enumeration_rule.is_none());

    let candidate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    assert_eq!(
        run.candidate_plan(&candidate_policy, None)
            .expect_err("candidate planning must reject exhaustive runs")
            .code,
        "unsupported_mode"
    );
    let dispatched = run
        .retrieval_plan(None, None)
        .expect("exhaustive dispatch should succeed");
    assert_eq!(dispatched, plan);
    assert_eq!(
        run.retrieval_plan(Some(&candidate_policy), None)
            .expect_err("exhaustive dispatch must reject candidate policy")
            .code,
        "incoherent_candidate_mode"
    );

    let complete_run = build_prepared(
        &[
            ("a", vec![text_file("f1", b"alpha complete content")]),
            ("b", vec![text_file("f1", b"beta complete content")]),
        ],
        ComparisonMode::Exhaustive,
        None,
    );
    let complete_plan = complete_run
        .exhaustive_plan()
        .expect("exhaustive planning should succeed");
    assert!(complete_plan.coverage.complete);
    assert_eq!(complete_plan.coverage.eligible_pairs, 1);
    assert_eq!(complete_plan.coverage.evaluated_pairs, 1);
    assert_eq!(complete_plan.coverage.partial_pairs, 0);
    assert_eq!(complete_plan.coverage.not_evaluated_pairs, 0);
}

#[test]
fn candidate_mandatory_tiny_and_zero_byte_duplicates_are_always_evaluated() {
    let specs = vec![
        ("a", vec![text_file("f1", b"abc")]),
        ("b", vec![text_file("f1", b"abc")]),
        ("c", vec![text_file("f1", b"")]),
        ("d", vec![text_file("f1", b"")]),
        (
            "e",
            vec![text_file("f1", b"totally different content here for e")],
        ),
    ];
    let candidate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(candidate_policy.clone()),
    );
    let plan = run
        .candidate_plan(&candidate_policy, None)
        .expect("candidate planning should succeed");

    assert_eq!(plan.mode, ComparisonMode::Candidate);
    assert_eq!(
        plan.enabled_signals,
        vec![
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint
        ]
    );
    assert_eq!(plan.pairs.len(), 10);

    let ab = pair_ref(&plan, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    assert!(ab.diagnostics.mandatory_exact);
    assert_eq!(
        ab.diagnostics.nominated_by,
        vec![CandidateSignal::ExactHash]
    );
    assert!(ab.diagnostics.in_candidate_union);
    assert!(ab.diagnostics.admitted_by_budget);
    assert_eq!(ab.diagnostics.lexical_fingerprint, None);
    assert_eq!(ab.diagnostics.encoder_retrieval, None);
    assert_eq!(ab.diagnostics.priority, None);

    let cd = pair_ref(&plan, "c", "d");
    assert_eq!(cd.status, PairStatus::Evaluated);
    assert!(cd.diagnostics.mandatory_exact);
    assert_eq!(
        cd.diagnostics.nominated_by,
        vec![CandidateSignal::ExactHash]
    );

    let ae = pair_ref(&plan, "a", "e");
    assert_eq!(ae.status, PairStatus::NotEvaluated);
    assert_eq!(ae.reason_codes, vec![CoverageReason::Blocking]);
    assert!(!ae.diagnostics.in_candidate_union);

    let coverage = &plan.coverage;
    assert_eq!(coverage.mode, ComparisonMode::Candidate);
    assert_eq!(coverage.eligible_pairs, 10);
    assert_eq!(coverage.candidate_pairs, 2);
    assert_eq!(coverage.evaluated_pairs, 2);
    assert_eq!(coverage.partial_pairs, 0);
    assert_eq!(coverage.not_evaluated_pairs, 8);
    assert_eq!(
        coverage.not_evaluated_by_reason,
        vec![ReasonCount {
            reason: CoverageReason::Blocking,
            count: 8,
        }]
    );
    assert!(!coverage.complete);
    assert!(coverage.approximation.is_none());
    match &coverage.recall {
        CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            assert_eq!(method_version, "candidate-nomination-v1");
            assert!(
                blind_spots
                    .iter()
                    .any(|item| item.contains("non-nominated"))
            );
            assert!(
                blind_spots
                    .iter()
                    .any(|item| item.contains("budget-dropped"))
            );
        }
        other => {
            panic!("candidate recall must be unknown without an evaluation artifact: {other:?}")
        }
    }

    // Mandatory exact-content pairs stay mandatory even when `exact_hash` is
    // not an enabled signal; here encoder retrieval supplies no scores.
    let encoder_policy = policy(
        &[
            CandidateSignal::LexicalFingerprint,
            CandidateSignal::EncoderRetrieval,
        ],
        None,
        false,
    );
    let encoder_run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(encoder_policy.clone()),
    );
    let empty_scores: BTreeMap<String, f64> = BTreeMap::new();
    let plan_without_exact_hash = encoder_run
        .candidate_plan(&encoder_policy, Some(&empty_scores))
        .expect("candidate planning should succeed");
    let ab = pair_ref(&plan_without_exact_hash, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    assert!(ab.diagnostics.mandatory_exact);
    assert!(ab.diagnostics.nominated_by.is_empty());
    assert!(ab.diagnostics.in_candidate_union);
    assert_eq!(
        pair_ref(&plan_without_exact_hash, "c", "d").status,
        PairStatus::Evaluated
    );
    let ae = pair_ref(&plan_without_exact_hash, "a", "e");
    assert_eq!(ae.status, PairStatus::NotEvaluated);
    assert_eq!(ae.reason_codes, vec![CoverageReason::Blocking]);

    assert_eq!(
        run.retrieval_plan(None, None)
            .expect_err("candidate dispatch requires a policy")
            .code,
        "incoherent_candidate_mode"
    );
    assert_eq!(
        run.retrieval_plan(Some(&candidate_policy), None)
            .expect("candidate dispatch should succeed"),
        plan
    );
    assert_eq!(
        run.exhaustive_plan()
            .expect_err("exhaustive planning must reject candidate runs")
            .code,
        "unsupported_mode"
    );

    let mismatched_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        Some(1),
        false,
    );
    let error = run
        .candidate_plan(&mismatched_policy, None)
        .expect_err("candidate policy must match the prepared run policy");
    assert_eq!(error.code, "candidate_policy_mismatch");
    assert!(!error.message.contains("abc"));
}

#[test]
fn candidate_lexical_inverted_index_nominates_partial_copy_and_matches_lexical_signal() {
    let shared = filler("ss", 10);
    let a_text = format!("{}{}{}", filler("aa", 45), shared, filler("ab", 45));
    let b_text = format!("{}{}{}", filler("ba", 45), shared, filler("bb", 45));
    let c_text = filler("cc", 120);
    let specs = vec![
        ("a", vec![text_file("f1", a_text.as_bytes())]),
        ("b", vec![text_file("f1", b_text.as_bytes())]),
        ("c", vec![text_file("f1", c_text.as_bytes())]),
    ];
    let candidate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(candidate_policy.clone()),
    );
    let plan = run
        .candidate_plan(&candidate_policy, None)
        .expect("candidate planning should succeed");

    let expected = compare_submissions(submission_ref(&run, "a"), submission_ref(&run, "b"))
        .expect("lexical comparison should succeed")
        .max_char5_jaccard
        .expect("both sides have chunks");
    assert!(expected > 0.0, "partial copy must share 5-grams");

    let ab = pair_ref(&plan, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    assert!(!ab.diagnostics.mandatory_exact);
    assert_eq!(
        ab.diagnostics.nominated_by,
        vec![CandidateSignal::LexicalFingerprint]
    );
    assert_eq!(ab.diagnostics.lexical_fingerprint, Some(expected));
    let priority = ab
        .diagnostics
        .priority
        .as_ref()
        .expect("nomination priority should be recorded");
    assert_eq!(priority.signal_score, expected);
    assert!(priority.fingerprint_low <= priority.fingerprint_high);

    let ac = pair_ref(&plan, "a", "c");
    assert_eq!(ac.status, PairStatus::NotEvaluated);
    assert_eq!(ac.reason_codes, vec![CoverageReason::Blocking]);
    assert_eq!(ac.diagnostics.lexical_fingerprint, None);
    assert!(!ac.diagnostics.in_candidate_union);

    let bc = pair_ref(&plan, "b", "c");
    assert_eq!(bc.status, PairStatus::NotEvaluated);
    assert_eq!(bc.reason_codes, vec![CoverageReason::Blocking]);

    assert_eq!(plan.coverage.eligible_pairs, 3);
    assert_eq!(plan.coverage.candidate_pairs, 1);
    assert_eq!(plan.coverage.evaluated_pairs, 1);
    assert_eq!(plan.coverage.not_evaluated_pairs, 2);
    assert_eq!(
        plan.coverage.not_evaluated_by_reason,
        vec![ReasonCount {
            reason: CoverageReason::Blocking,
            count: 2,
        }]
    );
}

#[test]
fn candidate_top_twenty_expands_whole_ties_and_budget_stops_at_first_group() {
    let s_text = format!("{}{}", filler("cc", 8), filler("sa", 20));
    let t_text = format!("{}{}", filler("cc", 8), filler("ta", 16));
    let u_text = format!("{}{}", filler("sa", 4), filler("ub", 10));

    let mut owned_specs: Vec<(String, Vec<RawFile>)> = Vec::new();
    owned_specs.push(("s".to_owned(), vec![text_file("f1", s_text.as_bytes())]));
    for index in 0..25 {
        owned_specs.push((
            format!("t{index:02}"),
            vec![text_file("f1", t_text.as_bytes())],
        ));
    }
    owned_specs.push(("u".to_owned(), vec![text_file("f1", u_text.as_bytes())]));
    let specs: Vec<(&str, Vec<RawFile>)> = owned_specs
        .iter()
        .map(|(id, files)| (id.as_str(), files.clone()))
        .collect();

    let candidate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(candidate_policy.clone()),
    );
    let plan = run
        .candidate_plan(&candidate_policy, None)
        .expect("candidate planning should succeed");

    // 300 mandatory exact pairs among the 25 identical copies, 25 S-T pairs
    // selected by the whole tie group at S's nomination cutoff (all 25 tied),
    // and 1 S-U pair nominated from U's list.
    assert_eq!(plan.coverage.eligible_pairs, 351);
    assert_eq!(plan.coverage.candidate_pairs, 326);
    assert_eq!(plan.coverage.evaluated_pairs, 326);
    assert_eq!(plan.coverage.not_evaluated_pairs, 25);
    assert_eq!(
        plan.coverage.not_evaluated_by_reason,
        vec![ReasonCount {
            reason: CoverageReason::Blocking,
            count: 25,
        }]
    );

    let mut s_t_priorities: Vec<homework_core::retrieval::CandidatePriorityKey> = Vec::new();
    let mut s_t_score: Option<f64> = None;
    for index in 0..25 {
        let pair = pair_ref(&plan, "s", &format!("t{index:02}"));
        assert_eq!(pair.status, PairStatus::Evaluated);
        assert!(!pair.diagnostics.mandatory_exact);
        assert_eq!(
            pair.diagnostics.nominated_by,
            vec![CandidateSignal::LexicalFingerprint]
        );
        assert!(pair.diagnostics.in_candidate_union);
        let priority = pair
            .diagnostics
            .priority
            .as_ref()
            .expect("S-T pair has a lexical priority");
        if let Some(score) = s_t_score {
            assert_eq!(priority.signal_score, score);
        } else {
            s_t_score = Some(priority.signal_score);
        }
        s_t_priorities.push(priority.clone());
    }
    assert!(
        s_t_priorities
            .windows(2)
            .all(|window| window[0] == window[1]),
        "identical copies must share one content-derived priority key"
    );

    let su = pair_ref(&plan, "s", "u");
    assert_eq!(su.status, PairStatus::Evaluated);
    assert_eq!(
        su.diagnostics.nominated_by,
        vec![CandidateSignal::LexicalFingerprint]
    );
    let su_priority = su
        .diagnostics
        .priority
        .as_ref()
        .expect("S-U pair has a lexical priority");
    assert!(
        su_priority.signal_score < s_t_priorities[0].signal_score,
        "S-U must be lower priority than the S-T tie group"
    );

    let tt = pair_ref(&plan, "t00", "t01");
    assert_eq!(tt.status, PairStatus::Evaluated);
    assert!(tt.diagnostics.mandatory_exact);
    assert!(
        tt.diagnostics
            .nominated_by
            .contains(&CandidateSignal::ExactHash)
    );
    assert!(tt.diagnostics.in_candidate_union);

    let ut = pair_ref(&plan, "u", "t00");
    assert_eq!(ut.status, PairStatus::NotEvaluated);
    assert_eq!(ut.reason_codes, vec![CoverageReason::Blocking]);

    // Budget ceiling: 300 mandatory pairs + 24 remaining slots. The higher
    // priority S-T tie group has 25 pairs and does not fit, so allocation stops
    // and the lower priority S-U pair also receives reason budget.
    let budget_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        Some(324),
        false,
    );
    let budget_run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(budget_policy.clone()),
    );
    let budget_plan = budget_run
        .candidate_plan(&budget_policy, None)
        .expect("candidate planning should succeed");
    assert_eq!(budget_plan.coverage.eligible_pairs, 351);
    assert_eq!(budget_plan.coverage.candidate_pairs, 326);
    assert_eq!(budget_plan.coverage.evaluated_pairs, 300);
    assert_eq!(budget_plan.coverage.not_evaluated_pairs, 51);
    assert_eq!(
        budget_plan.coverage.not_evaluated_by_reason,
        vec![
            ReasonCount {
                reason: CoverageReason::Blocking,
                count: 25,
            },
            ReasonCount {
                reason: CoverageReason::Budget,
                count: 26,
            },
        ]
    );
    for index in 0..25 {
        let pair = pair_ref(&budget_plan, "s", &format!("t{index:02}"));
        assert_eq!(pair.status, PairStatus::NotEvaluated);
        assert_eq!(pair.reason_codes, vec![CoverageReason::Budget]);
        assert!(pair.diagnostics.in_candidate_union);
        assert!(!pair.diagnostics.admitted_by_budget);
    }
    let su = pair_ref(&budget_plan, "s", "u");
    assert_eq!(su.status, PairStatus::NotEvaluated);
    assert_eq!(su.reason_codes, vec![CoverageReason::Budget]);
    assert!(su.diagnostics.in_candidate_union);
    assert!(!su.diagnostics.admitted_by_budget);
    assert_eq!(
        pair_ref(&budget_plan, "t00", "t01").status,
        PairStatus::Evaluated
    );
    assert_eq!(
        pair_ref(&budget_plan, "u", "t00").status,
        PairStatus::NotEvaluated
    );
    assert_eq!(
        pair_ref(&budget_plan, "u", "t00").reason_codes,
        vec![CoverageReason::Blocking]
    );
}

#[test]
fn candidate_encoder_retrieval_consumes_actual_pair_cosines_and_validates_scores() {
    let a_content = format!("alpha secretmarker {}", filler("aa", 3));
    let b_content = filler("bb", 3);
    let specs = vec![
        ("a", vec![text_file("f1", a_content.as_bytes())]),
        ("b", vec![text_file("f1", b_content.as_bytes())]),
    ];
    let pair_id = pair_id_for(&specs, "a", "b");
    let encoder_policy = policy(
        &[
            CandidateSignal::EncoderRetrieval,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(encoder_policy.clone()),
    );

    let mut scores: BTreeMap<String, f64> = BTreeMap::new();
    scores.insert(pair_id.clone(), 0.75);
    let plan = run
        .candidate_plan(&encoder_policy, Some(&scores))
        .expect("candidate planning should succeed");
    let ab = pair_ref(&plan, "a", "b");
    assert_eq!(ab.status, PairStatus::Evaluated);
    assert!(!ab.diagnostics.mandatory_exact);
    assert_eq!(ab.diagnostics.encoder_retrieval, Some(0.75));
    assert_eq!(ab.diagnostics.lexical_fingerprint, None);
    assert_eq!(
        ab.diagnostics.nominated_by,
        vec![CandidateSignal::EncoderRetrieval]
    );
    assert!(ab.diagnostics.in_candidate_union);
    assert_eq!(
        ab.diagnostics.priority.as_ref().map(|key| key.signal_score),
        Some(0.75)
    );
    assert_eq!(plan.coverage.candidate_pairs, 1);
    assert_eq!(plan.coverage.evaluated_pairs, 1);

    let missing = run
        .candidate_plan(&encoder_policy, None)
        .expect_err("enabled encoder signal requires scores");
    assert_eq!(missing.code, "missing_encoder_scores");
    assert!(!missing.message.contains("secretmarker"));

    let mut nan_scores: BTreeMap<String, f64> = BTreeMap::new();
    nan_scores.insert(pair_id.clone(), f64::NAN);
    let invalid_nan = run
        .candidate_plan(&encoder_policy, Some(&nan_scores))
        .expect_err("non-finite cosine scores must fail");
    assert_eq!(invalid_nan.code, "invalid_encoder_scores");
    assert!(!invalid_nan.message.contains("secretmarker"));

    let mut range_scores: BTreeMap<String, f64> = BTreeMap::new();
    range_scores.insert(pair_id.clone(), 1.25);
    let invalid_range = run
        .candidate_plan(&encoder_policy, Some(&range_scores))
        .expect_err("out-of-range cosine scores must fail");
    assert_eq!(invalid_range.code, "invalid_encoder_scores");
    assert!(!invalid_range.message.contains("secretmarker"));

    let mut negative_scores: BTreeMap<String, f64> = BTreeMap::new();
    negative_scores.insert(pair_id.clone(), -0.25);
    let negative_plan = run
        .candidate_plan(&encoder_policy, Some(&negative_scores))
        .expect("candidate planning should succeed");
    let ab = pair_ref(&negative_plan, "a", "b");
    assert_eq!(ab.status, PairStatus::NotEvaluated);
    assert_eq!(ab.reason_codes, vec![CoverageReason::Blocking]);
    assert_eq!(ab.diagnostics.encoder_retrieval, None);
    assert!(!ab.diagnostics.in_candidate_union);
    assert_eq!(negative_plan.coverage.candidate_pairs, 0);

    // Disabled encoder signal must ignore supplied score maps entirely.
    let no_encoder_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        None,
        false,
    );
    let no_encoder_run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(no_encoder_policy.clone()),
    );
    let no_encoder_plan = no_encoder_run
        .candidate_plan(&no_encoder_policy, Some(&nan_scores))
        .expect("disabled encoder signal ignores scores");
    assert_eq!(
        pair_ref(&no_encoder_plan, "a", "b").status,
        PairStatus::NotEvaluated
    );
}

#[test]
fn candidate_plan_is_permutation_invariant_and_rejects_requested_approximate_index() {
    let shared = filler("aa", 4);
    let specs = vec![
        ("a", vec![text_file("f1", shared.as_bytes())]),
        ("b", vec![text_file("f1", shared.as_bytes())]),
        (
            "c",
            vec![text_file(
                "f1",
                format!("{}{}", filler("aa", 2), filler("cc", 4)).as_bytes(),
            )],
        ),
        (
            "d",
            vec![text_file(
                "f1",
                format!("{}{}", filler("aa", 2), filler("dd", 4)).as_bytes(),
            )],
        ),
    ];
    let candidate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        Some(3),
        false,
    );
    let run_a = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(candidate_policy.clone()),
    );
    let plan_a = run_a
        .candidate_plan(&candidate_policy, None)
        .expect("candidate planning should succeed");

    let mut reversed = specs.clone();
    reversed.reverse();
    let run_b = build_prepared(
        &reversed,
        ComparisonMode::Candidate,
        Some(candidate_policy.clone()),
    );
    let plan_b = run_b
        .candidate_plan(&candidate_policy, None)
        .expect("candidate planning should succeed");
    assert_eq!(plan_a, plan_b);

    assert!(plan_a.coverage.approximation.is_none());
    match &plan_a.coverage.recall {
        CandidateRecall::Unknown {
            method_version,
            blind_spots,
        } => {
            assert_eq!(method_version, "candidate-nomination-v1");
            assert!(blind_spots.len() >= 2);
            assert!(
                blind_spots
                    .iter()
                    .any(|item| item.contains("non-nominated"))
            );
            assert!(
                blind_spots
                    .iter()
                    .any(|item| item.contains("budget-dropped"))
            );
            assert!(
                blind_spots
                    .iter()
                    .all(|item| !item.contains("approximate index"))
            );
        }
        other => panic!("candidate recall must remain unknown: {other:?}"),
    }

    let approximate_policy = policy(
        &[
            CandidateSignal::ExactHash,
            CandidateSignal::LexicalFingerprint,
        ],
        Some(3),
        true,
    );
    let approximate_run = build_prepared(
        &specs,
        ComparisonMode::Candidate,
        Some(approximate_policy.clone()),
    );
    let approximate_error = approximate_run
        .candidate_plan(&approximate_policy, None)
        .expect_err("requested approximate index must be rejected on the exact path");
    assert_eq!(approximate_error.code, "unsupported_approximation");
    assert!(!approximate_error.message.contains("approx-index-1"));
    assert_eq!(
        approximate_run
            .retrieval_plan(Some(&approximate_policy), None)
            .expect_err("candidate dispatch must reject approximate index")
            .code,
        "unsupported_approximation"
    );
    assert!(!plan_a.coverage.complete);
    assert!(
        plan_a
            .coverage
            .inclusion_rules
            .contains("candidate-nomination-v1")
    );
    assert!(plan_a.coverage.enumeration_rule.is_some());

    let coverage = &plan_a.coverage;
    assert_eq!(coverage.eligible_pairs, 6);
    assert_eq!(
        coverage.eligible_pairs,
        coverage.evaluated_pairs + coverage.not_evaluated_pairs
    );
    let reason_total: u64 = coverage
        .not_evaluated_by_reason
        .iter()
        .map(|entry| entry.count)
        .sum();
    assert_eq!(reason_total, coverage.not_evaluated_pairs);
    let mut reasons = coverage.not_evaluated_by_reason.clone();
    reasons.sort_by_key(|entry| match entry.reason {
        CoverageReason::Blocking => 0,
        CoverageReason::Budget => 1,
        CoverageReason::InvalidContent => 2,
        CoverageReason::ExcludedScope => 3,
        CoverageReason::UnsupportedMedia => 4,
        CoverageReason::Other => 5,
    });
    assert_eq!(reasons, coverage.not_evaluated_by_reason);

    // Candidate pair identifiers must match the existing exhaustive pair
    // identity derivation for the same prepared snapshot and scope.
    let exhaustive_run = build_prepared(&specs, ComparisonMode::Exhaustive, None);
    let exhaustive_plan = exhaustive_run
        .exhaustive_plan()
        .expect("exhaustive planning should succeed");
    let mut candidate_ids: Vec<&str> = plan_a
        .pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect();
    let mut exhaustive_ids: Vec<&str> = exhaustive_plan
        .pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect();
    candidate_ids.sort_unstable();
    exhaustive_ids.sort_unstable();
    assert_eq!(candidate_ids, exhaustive_ids);
}
