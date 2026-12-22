//! Policy and risk-classification tests for the versioned calibration and
//! threshold artifacts described in the M0-L1 lead decision record
//! (`core/decisions/M0-L1-lead-decisions.md`): fixture-only inputs with no
//! model substitute and no persistence. Version-change tests below keep
//! earlier outcomes intact while binding new calibration or threshold versions.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::prepared;
use homework_core::MediaType;
use homework_core::lexical::{LexicalMatch, PreparedSubmission, compare_prepared};
use homework_core::policy::{
    ApplicabilityRange, ArtifactProvenance, CALIBRATION_ABSENT_CAVEAT, CALIBRATION_ARTIFACT_SCHEMA,
    CALIBRATION_SUPPORT_THRESHOLD_CAVEAT, CalibrationArtifact, CalibrationInput,
    CalibrationOutcome, CalibrationStratum, CalibrationSupportRecord,
    FEATURE_BILATERAL_MIN_COVERAGE, FEATURE_MAX_CHAR5_JACCARD, FEATURE_MAX_COSINE,
    FEATURE_MISSINGNESS_FLAG, FEATURE_ROBUST_COHORT_ANOMALY, FeatureObservations, MissingSignal,
    PlattParameters, RankingObservation, RiskPolicyRequest, RiskScale, ScorerFeatureCompatibility,
    ThresholdBand, ThresholdPolicyArtifact, ThresholdPolicyInput, V1_FEATURE_NAMES,
    apply_calibration, apply_risk_policy, build_v1_features, rank_observations, ranking_key,
    v1_feature_schema_matches, validate_calibration_binding, validate_threshold_policy_binding,
};
use homework_core::risk::{
    ApplicabilityDomain, ExplanationStatus, RiskBand, RiskEstimate, Uncertainty,
};

fn lexical_pairs() -> Vec<(String, LexicalMatch)> {
    let run = prepared(&[
        ("a", "shared passage alpha beta gamma delta epsilon zeta"),
        ("b", "shared passage alpha beta gamma delta epsilon zeta"),
        ("c", "different topic omega psi chi phi upsilon tau"),
        ("d", "another unrelated text sigma rho theta lambda mu"),
    ]);
    let mut pairs: Vec<(String, LexicalMatch)> = run
        .exhaustive_pairs()
        .expect("exhaustive pairs")
        .map(|pair| {
            let left = PreparedSubmission::new(pair.left);
            let right = PreparedSubmission::new(pair.right);
            let lexical = compare_prepared(&left, &right).expect("lexical comparison");
            (pair.pair_id, lexical)
        })
        .collect();
    pairs.sort_by(|left, right| left.0.cmp(&right.0));
    pairs
}

fn support_record(key: &str, supported: bool, reason: Option<&str>) -> CalibrationSupportRecord {
    CalibrationSupportRecord {
        key: key.to_owned(),
        fit_positives: if supported { 25 } else { 2 },
        fit_negatives: if supported { 25 } else { 2 },
        fit_groups: if supported { 6 } else { 2 },
        check_positives: if supported { 22 } else { 1 },
        check_negatives: if supported { 22 } else { 1 },
        check_groups: if supported { 5 } else { 1 },
        supported,
        reason: reason.map(|value| value.to_owned()),
    }
}

/// Mirrors the committed calibrator artifact shape with every stratum
/// unsupported.
fn unsupported_artifact() -> CalibrationArtifact {
    CalibrationArtifact {
        schema: CALIBRATION_ARTIFACT_SCHEMA.to_owned(),
        artifact_id: "homework-model-platt-calibrator@1.1.0".to_owned(),
        version: "1.1.0".to_owned(),
        target: "copying_positive".to_owned(),
        reference_population: "authorized calibration fit partition".to_owned(),
        base_rate: 1.0 / 3.0,
        global_params: None,
        strata_params: BTreeMap::new(),
        support_records: vec![
            support_record("global", false, Some("insufficient_fit_support")),
            support_record("language=en", false, Some("insufficient_fit_support")),
        ],
        stratum_names: vec![
            "assignment_family".to_owned(),
            "cohort_size".to_owned(),
            "language".to_owned(),
            "length".to_owned(),
            "modality".to_owned(),
        ],
        applicability: BTreeMap::new(),
        min_positives: 20,
        min_negatives: 20,
        min_groups: 5,
        uncertainty_z: 1.96,
    }
}

fn supported_artifact() -> CalibrationArtifact {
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
        artifact_id: "homework-model-platt-calibrator@2.0.0".to_owned(),
        version: "2.0.0".to_owned(),
        target: "copying_positive".to_owned(),
        reference_population: "synthetic test calibration population".to_owned(),
        base_rate: 0.4,
        global_params: Some(PlattParameters {
            slope: 1.5,
            intercept: -0.2,
        }),
        strata_params,
        support_records: vec![
            support_record("global", true, None),
            support_record("language=en", true, None),
            support_record("modality=text", true, None),
        ],
        stratum_names: vec!["language".to_owned(), "modality".to_owned()],
        applicability,
        min_positives: 20,
        min_negatives: 20,
        min_groups: 5,
        uncertainty_z: 1.96,
    }
}

fn provenance(artifact_id: &str, version: &str, seed: &[u8]) -> ArtifactProvenance {
    ArtifactProvenance {
        artifact_id: artifact_id.to_owned(),
        version: version.to_owned(),
        artifact_sha256: common::sha256_hex(seed),
    }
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
    provenance(&policy.artifact_id, &policy.version, b"threshold-policy")
}

#[test]
fn v1_features_from_real_pair_are_symmetric_and_complete() {
    let run = prepared(&[
        ("a", "shared passage alpha beta gamma delta epsilon zeta"),
        ("b", "shared passage alpha beta gamma delta epsilon zeta"),
    ]);
    let pairs: Vec<_> = run.exhaustive_pairs().expect("exhaustive pairs").collect();
    let pair = &pairs[0];
    let left = PreparedSubmission::new(pair.left);
    let right = PreparedSubmission::new(pair.right);
    let forward = compare_prepared(&left, &right).expect("forward lexical comparison");
    let reverse = compare_prepared(&right, &left).expect("reverse lexical comparison");
    assert_eq!(forward, reverse);
    assert_eq!(forward.bilateral_min_coverage, Some(1.0));
    assert_eq!(forward.max_char5_jaccard, Some(1.0));

    let observations = FeatureObservations::from_lexical_match(&forward, Some(0.25), Some(1.5));
    let reverse_observations =
        FeatureObservations::from_lexical_match(&reverse, Some(0.25), Some(1.5));
    assert_eq!(observations, reverse_observations);

    let evaluation = build_v1_features(&observations, &ScorerFeatureCompatibility::v1(true))
        .expect("feature construction succeeds");
    let reverse_evaluation =
        build_v1_features(&reverse_observations, &ScorerFeatureCompatibility::v1(true))
            .expect("feature construction succeeds");
    assert_eq!(evaluation, reverse_evaluation);
    assert!(evaluation.is_scorable());
    assert!(evaluation.missing_required.is_empty());
    assert!(!evaluation.anomaly_flagged_unavailable);

    let features = evaluation.features.expect("features are present");
    assert_eq!(features.len(), V1_FEATURE_NAMES.len());
    let names: BTreeSet<&str> = features.keys().map(String::as_str).collect();
    let expected_names: BTreeSet<&str> = V1_FEATURE_NAMES.into_iter().collect();
    assert_eq!(names, expected_names);
    assert_eq!(features[FEATURE_BILATERAL_MIN_COVERAGE], 1.0);
    assert_eq!(features[FEATURE_MAX_CHAR5_JACCARD], 1.0);
    assert_eq!(features[FEATURE_MAX_COSINE], 0.25);
    assert_eq!(features[FEATURE_ROBUST_COHORT_ANOMALY], 1.5);
    assert_eq!(features[FEATURE_MISSINGNESS_FLAG], 0.0);
    assert!(features.values().all(|value| value.is_finite()));
}

#[test]
fn required_signal_unavailability_is_never_silently_zeroed() {
    let run = prepared(&[("empty", ""), ("text", "some real content here")]);
    let pair = run
        .exhaustive_pairs()
        .expect("exhaustive pairs")
        .next()
        .expect("pair exists");
    let left = PreparedSubmission::new(pair.left);
    let right = PreparedSubmission::new(pair.right);
    let lexical = compare_prepared(&left, &right).expect("lexical comparison");
    assert_eq!(lexical.bilateral_min_coverage, None);
    assert_eq!(lexical.max_char5_jaccard, None);

    let observations = FeatureObservations::from_lexical_match(&lexical, Some(0.5), Some(0.0));
    let evaluation = build_v1_features(&observations, &ScorerFeatureCompatibility::v1(true))
        .expect("feature construction succeeds");
    assert!(evaluation.features.is_none());
    assert!(!evaluation.is_scorable());
    assert!(evaluation.scorer_compatible);
    assert_eq!(
        evaluation.missing_required,
        vec![
            MissingSignal::BilateralMinCoverage,
            MissingSignal::MaxChar5Jaccard
        ]
    );
    assert!(!evaluation.anomaly_flagged_unavailable);

    let missing_cosine = FeatureObservations {
        bilateral_min_coverage: Some(0.25),
        max_char5_jaccard: Some(0.5),
        max_cosine: None,
        robust_cohort_anomaly: None,
    };
    let evaluation = build_v1_features(&missing_cosine, &ScorerFeatureCompatibility::v1(true))
        .expect("feature construction succeeds");
    assert!(evaluation.features.is_none());
    assert_eq!(evaluation.missing_required, vec![MissingSignal::MaxCosine]);
    assert!(evaluation.scorer_compatible);
}

#[test]
fn unavailable_anomaly_is_flagged_only_for_compatible_missingness() {
    let observations = FeatureObservations {
        bilateral_min_coverage: Some(0.4),
        max_char5_jaccard: Some(0.6),
        max_cosine: Some(0.3),
        robust_cohort_anomaly: None,
    };

    let accepted = build_v1_features(&observations, &ScorerFeatureCompatibility::v1(true))
        .expect("feature construction succeeds");
    let features = accepted.features.expect("features are present");
    assert!(accepted.missing_required.is_empty());
    assert!(accepted.anomaly_flagged_unavailable);
    assert_eq!(features[FEATURE_ROBUST_COHORT_ANOMALY], 0.0);
    assert_eq!(features[FEATURE_MISSINGNESS_FLAG], 1.0);
    assert_eq!(features.len(), 5);

    let rejected = build_v1_features(&observations, &ScorerFeatureCompatibility::v1(false))
        .expect("feature construction succeeds");
    assert!(rejected.features.is_none());
    assert_eq!(
        rejected.missing_required,
        vec![MissingSignal::RobustCohortAnomaly]
    );
    assert!(!rejected.anomaly_flagged_unavailable);

    let with_anomaly = FeatureObservations {
        robust_cohort_anomaly: Some(-0.75),
        ..observations
    };
    let built = build_v1_features(&with_anomaly, &ScorerFeatureCompatibility::v1(false))
        .expect("feature construction succeeds");
    let features = built.features.expect("features are present");
    assert_eq!(features[FEATURE_ROBUST_COHORT_ANOMALY], -0.75);
    assert_eq!(features[FEATURE_MISSINGNESS_FLAG], 0.0);
    assert!(!built.anomaly_flagged_unavailable);

    let invalid = FeatureObservations {
        max_cosine: Some(1.5),
        ..observations
    };
    let error = build_v1_features(&invalid, &ScorerFeatureCompatibility::v1(true))
        .expect_err("out of range cosine is rejected");
    assert_eq!(error.code, "invalid_feature_value");
}

#[test]
fn scorer_schema_and_identity_gate_feature_construction() {
    let names: Vec<String> = V1_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert!(v1_feature_schema_matches(&names));
    let mut reversed = names.clone();
    reversed.reverse();
    assert!(v1_feature_schema_matches(&reversed));

    let mut wrong = names.clone();
    wrong[0] = "whole_document_jaccard".to_owned();
    assert!(!v1_feature_schema_matches(&wrong));
    let mut extra = names.clone();
    extra.push("chunk_count".to_owned());
    assert!(!v1_feature_schema_matches(&extra));
    assert!(!v1_feature_schema_matches(&vec![
        FEATURE_BILATERAL_MIN_COVERAGE.to_owned();
        5
    ]));

    let observations = FeatureObservations {
        bilateral_min_coverage: Some(0.5),
        max_char5_jaccard: Some(0.5),
        max_cosine: Some(0.0),
        robust_cohort_anomaly: Some(1.0),
    };
    let mut compatibility = ScorerFeatureCompatibility::v1(true);
    assert!(compatibility.is_compatible());
    compatibility.artifact_identity_matches_manifest = false;
    assert!(!compatibility.is_compatible());
    let evaluation =
        build_v1_features(&observations, &compatibility).expect("feature construction succeeds");
    assert!(evaluation.features.is_none());
    assert!(!evaluation.scorer_compatible);

    let incompatible =
        build_v1_features(&observations, &ScorerFeatureCompatibility::incompatible())
            .expect("feature construction succeeds");
    assert!(incompatible.features.is_none());
    assert!(!incompatible.scorer_compatible);
}

#[test]
fn calibration_artifact_and_binding_must_match_provenance() {
    let artifact = supported_artifact();
    assert!(artifact.validate().is_ok());
    let artifact_prov = provenance(
        &artifact.artifact_id,
        &artifact.version,
        b"calibration-supported",
    );
    let supplied = CalibrationInput::Supplied {
        artifact: &artifact,
        provenance: &artifact_prov,
    };
    assert_eq!(
        validate_calibration_binding(Some("2.0.0"), supplied),
        Ok(())
    );
    assert_eq!(
        validate_calibration_binding(None, CalibrationInput::Absent),
        Ok(())
    );
    assert_eq!(
        validate_calibration_binding(None, supplied)
            .expect_err("artifact without declared version is refused")
            .code,
        "calibration_version_mismatch"
    );
    assert_eq!(
        validate_calibration_binding(Some("2.0.0"), CalibrationInput::Absent)
            .expect_err("declared version without artifact is refused")
            .code,
        "missing_calibration_artifact"
    );

    let wrong_version = provenance(&artifact.artifact_id, "9.9.9", b"calibration-supported");
    assert_eq!(
        validate_calibration_binding(
            Some("2.0.0"),
            CalibrationInput::Supplied {
                artifact: &artifact,
                provenance: &wrong_version,
            }
        )
        .expect_err("provenance version mismatch")
        .code,
        "calibration_version_mismatch"
    );
    let wrong_id = provenance(
        "other-artifact",
        &artifact.version,
        b"calibration-supported",
    );
    assert_eq!(
        validate_calibration_binding(
            Some("2.0.0"),
            CalibrationInput::Supplied {
                artifact: &artifact,
                provenance: &wrong_id,
            }
        )
        .expect_err("provenance identity mismatch")
        .code,
        "calibration_provenance_mismatch"
    );
    let bad_hash = ArtifactProvenance {
        artifact_id: artifact.artifact_id.clone(),
        version: artifact.version.clone(),
        artifact_sha256: "not-a-sha".to_owned(),
    };
    assert_eq!(
        validate_calibration_binding(
            Some("2.0.0"),
            CalibrationInput::Supplied {
                artifact: &artifact,
                provenance: &bad_hash,
            }
        )
        .expect_err("invalid provenance hash")
        .code,
        "invalid_artifact_provenance"
    );

    let mut bad_schema = supported_artifact();
    bad_schema.schema = "other-schema".to_owned();
    assert_eq!(
        bad_schema
            .validate()
            .expect_err("wrong schema is rejected")
            .code,
        "invalid_calibration_artifact"
    );
    let mut bad_slope = supported_artifact();
    bad_slope.global_params = Some(PlattParameters {
        slope: 0.0,
        intercept: 0.0,
    });
    assert!(bad_slope.validate().is_err());
    let mut missing_params = supported_artifact();
    missing_params.strata_params.remove("language=en");
    assert!(missing_params.validate().is_err());
    assert!(unsupported_artifact().validate().is_ok());
}

#[test]
fn unsupported_calibration_artifact_yields_only_uncalibrated_with_caveats() {
    let artifact = unsupported_artifact();
    let global = CalibrationStratum::default();
    let outcome = apply_calibration(&artifact, 0.7, &global, true).expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.ordinal_score, 0.7);
            assert_eq!(risk.caveat, "insufficient_fit_support");
            assert!(risk.small_cohort_caveat);
        }
        CalibrationOutcome::Calibrated(_) => panic!("unsupported artifact must not calibrate"),
    }

    let stratified = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let outcome =
        apply_calibration(&artifact, 0.7, &stratified, false).expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.caveat, "insufficient_fit_support");
            assert!(!risk.small_cohort_caveat);
        }
        CalibrationOutcome::Calibrated(_) => panic!("unsupported stratum must not calibrate"),
    }

    let unknown = CalibrationStratum {
        language: Some("fr".to_owned()),
        ..CalibrationStratum::default()
    };
    let outcome = apply_calibration(&artifact, 0.7, &unknown, false).expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.caveat, "unsupported_stratum:language=fr");
        }
        CalibrationOutcome::Calibrated(_) => panic!("unknown stratum must not calibrate"),
    }
}

#[test]
fn supported_calibration_emits_calibrated_risk_with_uncertainty_and_support() {
    let artifact = supported_artifact();
    let stratum = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let outcome = apply_calibration(&artifact, 0.5, &stratum, true).expect("application succeeds");
    let CalibrationOutcome::Calibrated(risk) = outcome else {
        panic!("expected calibrated risk");
    };
    let value = risk.value;
    let expected_logit: f64 = 2.0 * 0.5 - 0.5;
    let expected_probability = 1.0 / (1.0 + (-expected_logit).exp());
    assert!((value - expected_probability).abs() < 1e-12);
    assert_eq!(risk.target, "copying_positive");
    assert_eq!(
        risk.reference_population,
        "synthetic test calibration population"
    );
    assert_eq!(risk.base_rate, 0.4);
    assert_eq!(risk.applicability, ApplicabilityDomain::InDomain);
    assert_eq!(risk.support.support_count, 50);
    assert_eq!(risk.support.languages, vec!["en".to_owned()]);
    assert!(risk.support.modality.is_empty());
    match &risk.uncertainty {
        Uncertainty::Interval {
            lower,
            upper,
            confidence_level,
        } => {
            assert_eq!(*confidence_level, 0.95);
            assert!(*lower <= value && value <= *upper);
            let standard_error = (expected_probability * (1.0 - expected_probability) / 50.0)
                .sqrt()
                .max(0.0);
            let expected_lower = (expected_probability - 1.96 * standard_error).clamp(0.0, 1.0);
            let expected_upper = (expected_probability + 1.96 * standard_error).clamp(0.0, 1.0);
            assert!((*lower - expected_lower).abs() < 1e-12);
            assert!((*upper - expected_upper).abs() < 1e-12);
        }
        other => panic!("expected interval uncertainty, got {other:?}"),
    }

    let global = apply_calibration(&artifact, 0.5, &CalibrationStratum::default(), false)
        .expect("global application succeeds");
    let CalibrationOutcome::Calibrated(global_risk) = global else {
        panic!("expected global calibrated risk");
    };
    let global_logit: f64 = 1.5 * 0.5 - 0.2;
    let expected_global = 1.0 / (1.0 + (-global_logit).exp());
    assert!((global_risk.value - expected_global).abs() < 1e-12);
    assert_eq!(global_risk.support.support_count, 50);

    let both = CalibrationStratum {
        modality: Some(MediaType::Text),
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let combined = apply_calibration(&artifact, 0.5, &both, false).expect("application succeeds");
    let CalibrationOutcome::Calibrated(combined_risk) = combined else {
        panic!("expected combined-stratum calibrated risk");
    };
    assert_eq!(combined_risk.support.modality, vec![MediaType::Text]);
    assert_eq!(combined_risk.support.languages, vec!["en".to_owned()]);
}

#[test]
fn calibration_applicability_fallbacks_use_deterministic_caveats() {
    let artifact = supported_artifact();
    let stratum = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };

    let out_of_range =
        apply_calibration(&artifact, 1.75, &stratum, true).expect("application succeeds");
    match out_of_range {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.ordinal_score, 1.75);
            assert_eq!(risk.caveat, "raw_score_outside_calibration_range");
            assert!(risk.small_cohort_caveat);
        }
        CalibrationOutcome::Calibrated(_) => panic!("out-of-range score must be uncalibrated"),
    }

    let unknown = CalibrationStratum {
        language: Some("fr".to_owned()),
        ..CalibrationStratum::default()
    };
    let outcome = apply_calibration(&artifact, 0.5, &unknown, false).expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.caveat, "unsupported_stratum:language=fr");
        }
        CalibrationOutcome::Calibrated(_) => panic!("unknown stratum must be uncalibrated"),
    }

    let mut missing_applicability = supported_artifact();
    missing_applicability.applicability.remove("language=en");
    let outcome = apply_calibration(&missing_applicability, 0.5, &stratum, false)
        .expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.caveat, "missing_applicability_domain");
        }
        CalibrationOutcome::Calibrated(_) => {
            panic!("missing applicability must be uncalibrated")
        }
    }

    let mut insufficient_support = supported_artifact();
    for record in &mut insufficient_support.support_records {
        if record.key == "language=en" {
            record.fit_positives = 3;
        }
    }
    let outcome = apply_calibration(&insufficient_support, 0.5, &stratum, false)
        .expect("application succeeds");
    match outcome {
        CalibrationOutcome::Uncalibrated(risk) => {
            assert_eq!(risk.caveat, CALIBRATION_SUPPORT_THRESHOLD_CAVEAT);
        }
        CalibrationOutcome::Calibrated(_) => {
            panic!("insufficient support must be uncalibrated")
        }
    }
}

#[test]
fn risk_policy_applies_uncalibrated_fallback_and_threshold_bands() {
    let threshold = threshold_policy("threshold-1");
    let threshold_prov = threshold_provenance(&threshold);
    let stratum = CalibrationStratum::default();
    let request = RiskPolicyRequest {
        explanation_status: ExplanationStatus::Unexplained,
        raw_score: Some(2.1),
        stratum: &stratum,
        calibration_version: None,
        calibration: CalibrationInput::Absent,
        threshold_policy_version: "threshold-1",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &threshold,
            provenance: &threshold_prov,
        },
        small_cohort_caveat: true,
    };
    let outcome = apply_risk_policy(&request).expect("policy application succeeds");
    assert_eq!(outcome.scale, RiskScale::UncalibratedOrdinal);
    assert_eq!(outcome.band().expect("band is present").label, "high");
    let assessment = outcome.assessment.as_ref().expect("assessment is present");
    assert_eq!(assessment.threshold_policy_version, "threshold-1");
    assert!(assessment.small_cohort_caveat);
    assert_eq!(assessment.calibration_version, None);
    match &assessment.estimate {
        RiskEstimate::Uncalibrated(risk) => {
            assert_eq!(risk.ordinal_score, 2.1);
            assert_eq!(risk.caveat, CALIBRATION_ABSENT_CAVEAT);
            assert!(risk.small_cohort_caveat);
        }
        RiskEstimate::Calibrated(_) => panic!("absence of calibration must not calibrate"),
    }

    let below_thresholds = RiskPolicyRequest {
        raw_score: Some(0.5),
        ..request
    };
    let outcome = apply_risk_policy(&below_thresholds).expect("policy application succeeds");
    assert_eq!(outcome.scale, RiskScale::UncalibratedOrdinal);
    assert!(outcome.band().is_none());

    let no_policy = RiskPolicyRequest {
        raw_score: Some(2.1),
        threshold_policy: ThresholdPolicyInput::Absent,
        ..request
    };
    let outcome = apply_risk_policy(&no_policy).expect("policy application succeeds");
    assert!(outcome.band().is_none());
    assert_eq!(
        outcome
            .assessment
            .expect("assessment is present")
            .threshold_policy_version,
        "threshold-1"
    );

    let unscored = RiskPolicyRequest {
        raw_score: None,
        ..request
    };
    let outcome = apply_risk_policy(&unscored).expect("policy application succeeds");
    assert_eq!(outcome.scale, RiskScale::UnscoredMissingRequiredSignal);
    assert!(outcome.assessment.is_none());
    assert!(outcome.band().is_none());
    assert_eq!(outcome.risk_value(), None);
}

#[test]
fn fully_explained_pairs_skip_model_risk_and_copying_positive_bands() {
    let artifact = supported_artifact();
    let calibration_prov = provenance(
        &artifact.artifact_id,
        &artifact.version,
        b"calibration-supported",
    );
    let threshold = threshold_policy("threshold-1");
    let threshold_prov = threshold_provenance(&threshold);
    let stratum = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let request = RiskPolicyRequest {
        explanation_status: ExplanationStatus::FullyExplained,
        raw_score: Some(0.5),
        stratum: &stratum,
        calibration_version: Some("2.0.0"),
        calibration: CalibrationInput::Supplied {
            artifact: &artifact,
            provenance: &calibration_prov,
        },
        threshold_policy_version: "threshold-1",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &threshold,
            provenance: &threshold_prov,
        },
        small_cohort_caveat: true,
    };
    let outcome = apply_risk_policy(&request).expect("policy application succeeds");
    assert_eq!(outcome.scale, RiskScale::FullyExplained);
    assert!(outcome.assessment.is_none());
    assert!(outcome.band().is_none());
    assert_eq!(outcome.risk_value(), None);

    let mismatched = RiskPolicyRequest {
        calibration_version: Some("9.9.9"),
        ..request
    };
    assert_eq!(
        apply_risk_policy(&mismatched)
            .expect_err("binding mismatch is refused")
            .code,
        "calibration_version_mismatch"
    );
}

#[test]
fn threshold_policy_validation_binding_and_inclusive_bands() {
    let artifact = threshold_policy("threshold-1");
    assert!(artifact.validate().is_ok());
    let policy_prov = threshold_provenance(&artifact);
    let supplied = ThresholdPolicyInput::Supplied {
        artifact: &artifact,
        provenance: &policy_prov,
    };
    assert_eq!(
        validate_threshold_policy_binding("threshold-1", supplied),
        Ok(())
    );
    assert_eq!(
        validate_threshold_policy_binding("threshold-1", ThresholdPolicyInput::Absent),
        Ok(())
    );
    assert_eq!(
        validate_threshold_policy_binding("threshold-2", supplied)
            .expect_err("version mismatch is refused")
            .code,
        "threshold_policy_version_mismatch"
    );
    assert_eq!(
        validate_threshold_policy_binding("", ThresholdPolicyInput::Absent)
            .expect_err("missing declared version is refused")
            .code,
        "missing_version"
    );
    let wrong_id = provenance("other-artifact", "threshold-1", b"threshold-policy");
    assert_eq!(
        validate_threshold_policy_binding(
            "threshold-1",
            ThresholdPolicyInput::Supplied {
                artifact: &artifact,
                provenance: &wrong_id,
            }
        )
        .expect_err("identity mismatch is refused")
        .code,
        "threshold_policy_provenance_mismatch"
    );

    assert_eq!(
        artifact
            .band_for(RiskScale::CalibratedRisk, 0.8)
            .expect("inclusive high boundary")
            .label,
        "high"
    );
    assert_eq!(
        artifact
            .band_for(RiskScale::CalibratedRisk, 0.799)
            .expect("medium band")
            .label,
        "medium"
    );
    assert_eq!(
        artifact
            .band_for(RiskScale::CalibratedRisk, 0.5)
            .expect("inclusive medium boundary")
            .label,
        "medium"
    );
    assert_eq!(
        artifact
            .band_for(RiskScale::CalibratedRisk, 0.49)
            .expect("low band")
            .label,
        "low"
    );
    assert_eq!(
        artifact
            .band_for(RiskScale::UncalibratedOrdinal, 2.0)
            .expect("inclusive uncalibrated high boundary")
            .label,
        "high"
    );
    assert_eq!(
        artifact
            .band_for(RiskScale::UncalibratedOrdinal, 1.0)
            .expect("inclusive uncalibrated medium boundary")
            .label,
        "medium"
    );
    assert!(
        artifact
            .band_for(RiskScale::UncalibratedOrdinal, 0.99)
            .is_none()
    );
    assert!(artifact.band_for(RiskScale::FullyExplained, 0.9).is_none());
    assert!(
        artifact
            .band_for(RiskScale::UnscoredMissingRequiredSignal, 2.5)
            .is_none()
    );
    assert_eq!(artifact.band_priority("high"), Some(0));
    assert_eq!(artifact.band_priority("medium"), Some(1));
    assert_eq!(artifact.band_priority("low"), Some(2));
    assert_eq!(artifact.band_priority("missing"), None);

    let mut duplicate = threshold_policy("threshold-1");
    duplicate.bands[1].label = "high".to_owned();
    assert_eq!(
        duplicate
            .validate()
            .expect_err("duplicate labels are rejected")
            .code,
        "invalid_threshold_policy_artifact"
    );
    let mut blank_label = threshold_policy("threshold-1");
    blank_label.bands[0].label = " ".to_owned();
    assert!(blank_label.validate().is_err());
    let mut no_threshold = threshold_policy("threshold-1");
    no_threshold.bands[2].calibrated_risk_min = None;
    assert!(no_threshold.validate().is_err());
    let mut out_of_range = threshold_policy("threshold-1");
    out_of_range.bands[0].calibrated_risk_min = Some(1.5);
    assert!(out_of_range.validate().is_err());
    let mut no_bands = threshold_policy("threshold-1");
    no_bands.bands.clear();
    assert!(no_bands.validate().is_err());
}

#[test]
fn ranking_orders_banded_pairs_before_unbanded_by_band_priority() {
    let pairs = lexical_pairs();
    assert!(pairs.len() >= 3);
    let ids: Vec<String> = pairs.iter().map(|(id, _)| id.clone()).collect();
    let policy = threshold_policy("threshold-1");

    let high = RankingObservation {
        pair_id: ids[0].clone(),
        scale: RiskScale::CalibratedRisk,
        risk_value: Some(0.9),
        band: policy.band_for(RiskScale::CalibratedRisk, 0.9),
        localized_match_strength: 0.1,
        bilateral_min_coverage: Some(0.1),
    };
    let medium = RankingObservation {
        pair_id: ids[1].clone(),
        scale: RiskScale::CalibratedRisk,
        risk_value: Some(0.6),
        band: policy.band_for(RiskScale::CalibratedRisk, 0.6),
        localized_match_strength: 1.0,
        bilateral_min_coverage: Some(1.0),
    };
    let low = RankingObservation {
        pair_id: ids[2].clone(),
        scale: RiskScale::CalibratedRisk,
        risk_value: Some(0.1),
        band: policy.band_for(RiskScale::CalibratedRisk, 0.1),
        localized_match_strength: 1.0,
        bilateral_min_coverage: Some(1.0),
    };
    assert_eq!(high.band.as_ref().expect("high band").label, "high");
    assert_eq!(medium.band.as_ref().expect("medium band").label, "medium");
    assert_eq!(low.band.as_ref().expect("low band").label, "low");

    let ranked = rank_observations(&[low.clone(), medium.clone(), high.clone()], Some(&policy))
        .expect("ranking succeeds");
    assert_eq!(
        ranked.iter().map(|entry| entry.rank).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(ranked[0].observation.pair_id, high.pair_id);
    assert_eq!(ranked[1].observation.pair_id, medium.pair_id);
    assert_eq!(ranked[2].observation.pair_id, low.pair_id);
    let reordered = rank_observations(&[high.clone(), low.clone(), medium.clone()], Some(&policy))
        .expect("ranking succeeds");
    assert_eq!(reordered, ranked);

    let uncalibrated_only = ThresholdPolicyArtifact {
        artifact_id: "threshold-policy@uncalibrated-only".to_owned(),
        version: "uncalibrated-only".to_owned(),
        bands: vec![ThresholdBand {
            label: "priority".to_owned(),
            calibrated_risk_min: None,
            uncalibrated_ordinal_min: Some(1.0),
        }],
    };
    let banded_uncalibrated = RankingObservation {
        pair_id: ids[0].clone(),
        scale: RiskScale::UncalibratedOrdinal,
        risk_value: Some(1.2),
        band: uncalibrated_only.band_for(RiskScale::UncalibratedOrdinal, 1.2),
        localized_match_strength: 0.0,
        bilateral_min_coverage: None,
    };
    let unbanded_calibrated = RankingObservation {
        pair_id: ids[1].clone(),
        scale: RiskScale::CalibratedRisk,
        risk_value: Some(0.99),
        band: uncalibrated_only.band_for(RiskScale::CalibratedRisk, 0.99),
        localized_match_strength: 1.0,
        bilateral_min_coverage: Some(1.0),
    };
    assert!(banded_uncalibrated.band.is_some());
    assert!(unbanded_calibrated.band.is_none());
    let ranked = rank_observations(
        &[unbanded_calibrated.clone(), banded_uncalibrated.clone()],
        Some(&uncalibrated_only),
    )
    .expect("ranking succeeds");
    assert_eq!(ranked[0].observation.pair_id, banded_uncalibrated.pair_id);
    assert_eq!(ranked[1].observation.pair_id, unbanded_calibrated.pair_id);
}

#[test]
fn ranking_is_scale_safe_and_breaks_ties_by_strength_coverage_and_pair_id() {
    let pairs = lexical_pairs();
    assert!(pairs.len() >= 6);
    let ids: Vec<String> = pairs.iter().map(|(id, _)| id.clone()).collect();
    let make = |pair_id: &str,
                scale: RiskScale,
                risk_value: Option<f64>,
                strength: f64,
                coverage: Option<f64>| RankingObservation {
        pair_id: pair_id.to_owned(),
        scale,
        risk_value,
        band: None,
        localized_match_strength: strength,
        bilateral_min_coverage: coverage,
    };

    let calibrated_high = make(
        &ids[0],
        RiskScale::CalibratedRisk,
        Some(0.8),
        0.1,
        Some(0.1),
    );
    let calibrated_low = make(
        &ids[1],
        RiskScale::CalibratedRisk,
        Some(0.2),
        1.0,
        Some(1.0),
    );
    let uncalibrated_high = make(
        &ids[2],
        RiskScale::UncalibratedOrdinal,
        Some(100.0),
        1.0,
        Some(1.0),
    );
    let uncalibrated_low = make(
        &ids[3],
        RiskScale::UncalibratedOrdinal,
        Some(5.0),
        1.0,
        Some(1.0),
    );
    let unscored = make(
        &ids[4],
        RiskScale::UnscoredMissingRequiredSignal,
        None,
        1.0,
        Some(1.0),
    );
    let explained = make(&ids[5], RiskScale::FullyExplained, None, 1.0, Some(1.0));

    let ranked = rank_observations(
        &[
            explained.clone(),
            uncalibrated_high.clone(),
            unscored.clone(),
            calibrated_low.clone(),
            uncalibrated_low.clone(),
            calibrated_high.clone(),
        ],
        None,
    )
    .expect("ranking succeeds");
    let order: Vec<&str> = ranked
        .iter()
        .map(|entry| entry.observation.pair_id.as_str())
        .collect();
    assert_eq!(
        order,
        vec![
            calibrated_high.pair_id.as_str(),
            calibrated_low.pair_id.as_str(),
            uncalibrated_high.pair_id.as_str(),
            uncalibrated_low.pair_id.as_str(),
            unscored.pair_id.as_str(),
            explained.pair_id.as_str(),
        ]
    );
    assert_eq!(
        ranked.iter().map(|entry| entry.rank).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );

    let tie_a = make(
        &ids[0],
        RiskScale::CalibratedRisk,
        Some(0.5),
        0.8,
        Some(0.4),
    );
    let tie_b = make(
        &ids[1],
        RiskScale::CalibratedRisk,
        Some(0.5),
        0.8,
        Some(0.4),
    );
    let higher_strength = make(
        &ids[2],
        RiskScale::CalibratedRisk,
        Some(0.5),
        0.9,
        Some(0.1),
    );
    let higher_coverage = make(
        &ids[3],
        RiskScale::CalibratedRisk,
        Some(0.5),
        0.8,
        Some(0.9),
    );
    let unavailable_coverage = make(&ids[4], RiskScale::CalibratedRisk, Some(0.5), 0.8, None);
    let (first_tie, second_tie) = if tie_a.pair_id < tie_b.pair_id {
        (tie_a.pair_id.clone(), tie_b.pair_id.clone())
    } else {
        (tie_b.pair_id.clone(), tie_a.pair_id.clone())
    };
    let ranked = rank_observations(
        &[
            unavailable_coverage.clone(),
            tie_b.clone(),
            higher_coverage.clone(),
            tie_a.clone(),
            higher_strength.clone(),
        ],
        None,
    )
    .expect("ranking succeeds");
    let order: Vec<&str> = ranked
        .iter()
        .map(|entry| entry.observation.pair_id.as_str())
        .collect();
    assert_eq!(
        order,
        vec![
            higher_strength.pair_id.as_str(),
            higher_coverage.pair_id.as_str(),
            first_tie.as_str(),
            second_tie.as_str(),
            unavailable_coverage.pair_id.as_str(),
        ]
    );

    let duplicate = vec![tie_a.clone(), tie_a.clone()];
    assert_eq!(
        rank_observations(&duplicate, None)
            .expect_err("duplicate pair identifiers are rejected")
            .code,
        "duplicate_pair_id"
    );

    let policy = threshold_policy("threshold-1");
    let banded = RankingObservation {
        band: Some(RiskBand {
            label: "high".to_owned(),
        }),
        ..higher_strength.clone()
    };
    let key = ranking_key(&banded, Some(&policy)).expect("banded key builds");
    assert_eq!(key.band_priority(), Some(0));
    assert_eq!(
        ranking_key(&banded, None)
            .expect_err("band requires policy")
            .code,
        "unknown_review_band"
    );

    let mut bad_explained = explained.clone();
    bad_explained.band = Some(RiskBand {
        label: "high".to_owned(),
    });
    assert_eq!(
        ranking_key(&bad_explained, None)
            .expect_err("fully explained pairs cannot carry a band")
            .code,
        "invalid_ranking_observation"
    );
    let mut bad_unscored = unscored.clone();
    bad_unscored.risk_value = Some(0.1);
    assert_eq!(
        ranking_key(&bad_unscored, None)
            .expect_err("no-risk classes cannot carry a value")
            .code,
        "invalid_ranking_observation"
    );
    let mut missing_value = calibrated_high.clone();
    missing_value.risk_value = None;
    assert_eq!(
        ranking_key(&missing_value, None)
            .expect_err("calibrated scale requires a value")
            .code,
        "invalid_ranking_observation"
    );
}

#[test]
fn threshold_version_change_changes_only_bands_and_ranking() {
    let pairs = lexical_pairs();
    let (pair_one_id, lexical_one) = &pairs[0];
    let (pair_two_id, lexical_two) = &pairs[3];
    let raw_one = (
        lexical_one.localized_match_strength,
        lexical_one.left_matched_coverage,
        lexical_one.right_matched_coverage,
        lexical_one.max_char5_jaccard,
        lexical_one.evidence.clone(),
    );
    let raw_two = (
        lexical_two.localized_match_strength,
        lexical_two.left_matched_coverage,
        lexical_two.right_matched_coverage,
        lexical_two.max_char5_jaccard,
        lexical_two.evidence.clone(),
    );

    let artifact = supported_artifact();
    let calibration_prov = provenance(
        &artifact.artifact_id,
        &artifact.version,
        b"calibration-supported",
    );
    let stratum = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let global_stratum = CalibrationStratum::default();

    let policy_one = ThresholdPolicyArtifact {
        artifact_id: "threshold-policy@v1".to_owned(),
        version: "v1".to_owned(),
        bands: vec![ThresholdBand {
            label: "priority".to_owned(),
            calibrated_risk_min: Some(0.99),
            uncalibrated_ordinal_min: Some(1.0),
        }],
    };
    let policy_one_prov = threshold_provenance(&policy_one);
    let policy_two = ThresholdPolicyArtifact {
        artifact_id: "threshold-policy@v2".to_owned(),
        version: "v2".to_owned(),
        bands: vec![ThresholdBand {
            label: "priority".to_owned(),
            calibrated_risk_min: Some(0.5),
            uncalibrated_ordinal_min: Some(2.0),
        }],
    };
    let policy_two_prov = threshold_provenance(&policy_two);

    let calibrated_request_one = RiskPolicyRequest {
        explanation_status: ExplanationStatus::Unexplained,
        raw_score: Some(0.6),
        stratum: &stratum,
        calibration_version: Some("2.0.0"),
        calibration: CalibrationInput::Supplied {
            artifact: &artifact,
            provenance: &calibration_prov,
        },
        threshold_policy_version: "v1",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &policy_one,
            provenance: &policy_one_prov,
        },
        small_cohort_caveat: false,
    };
    let calibrated_one =
        apply_risk_policy(&calibrated_request_one).expect("policy application succeeds");
    assert_eq!(calibrated_one.scale, RiskScale::CalibratedRisk);
    let calibrated_value = calibrated_one.risk_value().expect("calibrated value");
    let expected_value = {
        let logit: f64 = 2.0 * 0.6 - 0.5;
        1.0 / (1.0 + (-logit).exp())
    };
    assert!((calibrated_value - expected_value).abs() < 1e-12);
    assert!(calibrated_value < 0.99);
    assert!(calibrated_one.band().is_none());

    let calibrated_request_two = RiskPolicyRequest {
        threshold_policy_version: "v2",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &policy_two,
            provenance: &policy_two_prov,
        },
        ..calibrated_request_one
    };
    let calibrated_two =
        apply_risk_policy(&calibrated_request_two).expect("policy application succeeds");
    assert_eq!(
        calibrated_two.band().expect("band is present").label,
        "priority"
    );
    assert_eq!(
        calibrated_one
            .assessment
            .as_ref()
            .expect("assessment is present")
            .estimate,
        calibrated_two
            .assessment
            .as_ref()
            .expect("assessment is present")
            .estimate
    );

    let uncalibrated_request_one = RiskPolicyRequest {
        explanation_status: ExplanationStatus::Unexplained,
        raw_score: Some(1.2),
        stratum: &global_stratum,
        calibration_version: None,
        calibration: CalibrationInput::Absent,
        threshold_policy_version: "v1",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &policy_one,
            provenance: &policy_one_prov,
        },
        small_cohort_caveat: false,
    };
    let uncalibrated_one =
        apply_risk_policy(&uncalibrated_request_one).expect("policy application succeeds");
    assert_eq!(
        uncalibrated_one.band().expect("band is present").label,
        "priority"
    );
    let uncalibrated_request_two = RiskPolicyRequest {
        threshold_policy_version: "v2",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &policy_two,
            provenance: &policy_two_prov,
        },
        ..uncalibrated_request_one
    };
    let uncalibrated_two =
        apply_risk_policy(&uncalibrated_request_two).expect("policy application succeeds");
    assert!(uncalibrated_two.band().is_none());
    assert_eq!(uncalibrated_one.risk_value(), uncalibrated_two.risk_value());

    let calibrated_observation_one = calibrated_one.ranking_observation(pair_one_id, lexical_one);
    let calibrated_observation_two = calibrated_two.ranking_observation(pair_one_id, lexical_one);
    let uncalibrated_observation_one =
        uncalibrated_one.ranking_observation(pair_two_id, lexical_two);
    let uncalibrated_observation_two =
        uncalibrated_two.ranking_observation(pair_two_id, lexical_two);

    let ranked_one = rank_observations(
        &[
            calibrated_observation_one.clone(),
            uncalibrated_observation_one.clone(),
        ],
        Some(&policy_one),
    )
    .expect("ranking succeeds");
    let ranked_two = rank_observations(
        &[
            calibrated_observation_two.clone(),
            uncalibrated_observation_two.clone(),
        ],
        Some(&policy_two),
    )
    .expect("ranking succeeds");
    assert_eq!(ranked_one[0].observation.pair_id, pair_two_id.as_str());
    assert_eq!(ranked_two[0].observation.pair_id, pair_one_id.as_str());

    assert_eq!(
        (
            lexical_one.localized_match_strength,
            lexical_one.left_matched_coverage,
            lexical_one.right_matched_coverage,
            lexical_one.max_char5_jaccard,
            lexical_one.evidence.clone(),
        ),
        raw_one
    );
    assert_eq!(
        (
            lexical_two.localized_match_strength,
            lexical_two.left_matched_coverage,
            lexical_two.right_matched_coverage,
            lexical_two.max_char5_jaccard,
            lexical_two.evidence.clone(),
        ),
        raw_two
    );
}

#[test]
fn calibration_version_change_preserves_historical_outcome_and_binds_new_version() {
    let calibration_one = supported_artifact();
    let calibration_one_prov = provenance(
        &calibration_one.artifact_id,
        &calibration_one.version,
        b"calibration-supported",
    );
    let threshold = threshold_policy("threshold-1");
    let threshold_prov = threshold_provenance(&threshold);
    let stratum = CalibrationStratum {
        language: Some("en".to_owned()),
        ..CalibrationStratum::default()
    };
    let base_request = RiskPolicyRequest {
        explanation_status: ExplanationStatus::Unexplained,
        raw_score: Some(0.6),
        stratum: &stratum,
        calibration_version: Some("2.0.0"),
        calibration: CalibrationInput::Supplied {
            artifact: &calibration_one,
            provenance: &calibration_one_prov,
        },
        threshold_policy_version: "threshold-1",
        threshold_policy: ThresholdPolicyInput::Supplied {
            artifact: &threshold,
            provenance: &threshold_prov,
        },
        small_cohort_caveat: false,
    };
    let outcome_one = apply_risk_policy(&base_request).expect("policy application succeeds");
    let preserved_one = outcome_one.clone();
    assert_eq!(outcome_one.scale, RiskScale::CalibratedRisk);
    let assessment_one = outcome_one
        .assessment
        .as_ref()
        .expect("assessment is present");
    assert_eq!(
        assessment_one.calibration_version.as_deref(),
        Some("2.0.0")
    );
    assert_eq!(assessment_one.threshold_policy_version, "threshold-1");
    let value_one = outcome_one.risk_value().expect("calibrated risk value");
    assert_eq!(outcome_one.band().expect("band is present").label, "medium");

    let mut calibration_two = supported_artifact();
    calibration_two.artifact_id = "homework-model-platt-calibrator@2.1.0".to_owned();
    calibration_two.version = "2.1.0".to_owned();
    let changed_params = PlattParameters {
        slope: 0.5,
        intercept: -1.0,
    };
    calibration_two.global_params = Some(changed_params);
    for params in calibration_two.strata_params.values_mut() {
        *params = changed_params;
    }
    let calibration_two_prov = provenance(
        &calibration_two.artifact_id,
        &calibration_two.version,
        b"calibration-supported-2.1.0",
    );
    let request_two = RiskPolicyRequest {
        calibration_version: Some("2.1.0"),
        calibration: CalibrationInput::Supplied {
            artifact: &calibration_two,
            provenance: &calibration_two_prov,
        },
        ..base_request
    };
    let outcome_two = apply_risk_policy(&request_two).expect("policy application succeeds");
    assert_eq!(
        outcome_one, preserved_one,
        "applying a newer calibration must not alter the retained earlier outcome"
    );
    let assessment_two = outcome_two
        .assessment
        .as_ref()
        .expect("assessment is present");
    assert_eq!(
        assessment_two.calibration_version.as_deref(),
        Some("2.1.0")
    );
    assert_eq!(assessment_two.threshold_policy_version, "threshold-1");
    let value_two = outcome_two.risk_value().expect("calibrated risk value");
    assert!(
        (value_one - value_two).abs() > 1e-6,
        "changed calibration parameters must change calibrated risk"
    );
    assert_eq!(outcome_one.band().expect("band is present").label, "medium");
    assert_eq!(outcome_two.band().expect("band is present").label, "low");
    assert_eq!(preserved_one.risk_value(), Some(value_one));

    let mismatched = RiskPolicyRequest {
        calibration_version: Some("2.0.0"),
        calibration: CalibrationInput::Supplied {
            artifact: &calibration_two,
            provenance: &calibration_two_prov,
        },
        ..base_request
    };
    assert_eq!(
        apply_risk_policy(&mismatched)
            .expect_err("declared version must match the calibration artifact")
            .code,
        "calibration_version_mismatch"
    );
}
