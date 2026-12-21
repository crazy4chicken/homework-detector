//! Frozen v1 risk features, calibration/threshold policy application, and
//! deterministic review-priority ranking.
//!
//! Core never fits calibration or threshold artifacts and never calls a model.
//! Feature construction uses only supplied observations and a supplied scorer
//! compatibility record: required signals that are unavailable are never
//! replaced with a silent zero, and an unavailable cohort anomaly is
//! represented as `0.0` with a `missingness_flag` of `1.0` only when a
//! compatible scorer accepts that schema. Calibration, review-priority bands,
//! `FullyExplained` suppression, uncalibrated fallbacks, and the total ranking
//! order follow the frozen v1 protocol decisions.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::lexical::LexicalMatch;
use crate::risk::{
    ApplicabilityDomain, CalibratedRisk, ExplanationStatus, RiskAssessment, RiskBand, RiskEstimate,
    SupportScope, UncalibratedRisk, Uncertainty,
};
use crate::{DetectionError, Id, MediaType};

/// Fixed v1 feature name: deduplicated bilateral raw matched coverage.
pub const FEATURE_BILATERAL_MIN_COVERAGE: &str = "bilateral_min_coverage";
/// Fixed v1 feature name: maximum chunk-pair nonspace 5-gram Jaccard.
pub const FEATURE_MAX_CHAR5_JACCARD: &str = "max_char5_jaccard";
/// Fixed v1 feature name: maximum chunk-pair embedding cosine.
pub const FEATURE_MAX_COSINE: &str = "max_cosine";
/// Fixed v1 feature name: robust median/MAD cohort anomaly.
pub const FEATURE_ROBUST_COHORT_ANOMALY: &str = "robust_cohort_anomaly";
/// Fixed v1 feature name: `1.0` when the robust cohort anomaly is unavailable.
pub const FEATURE_MISSINGNESS_FLAG: &str = "missingness_flag";

/// Exact five-feature v1 scorer schema, declaration-order independent.
pub const V1_FEATURE_NAMES: [&str; 5] = [
    FEATURE_BILATERAL_MIN_COVERAGE,
    FEATURE_MAX_CHAR5_JACCARD,
    FEATURE_MAX_COSINE,
    FEATURE_MISSINGNESS_FLAG,
    FEATURE_ROBUST_COHORT_ANOMALY,
];

/// Model calibration artifact schema accepted by core application code.
pub const CALIBRATION_ARTIFACT_SCHEMA: &str = "homework-model.calibration-artifact/2";
/// The fixed calibration target for v1.
pub const CALIBRATION_TARGET: &str = "copying_positive";
/// Deterministic caveat when no calibration version is declared.
pub const CALIBRATION_ABSENT_CAVEAT: &str = "calibration_absent";
/// Confidence level reported on calibrated risk intervals.
pub const CALIBRATION_CONFIDENCE_LEVEL: f64 = 0.95;
/// Deterministic caveat when support counts do not meet the artifact minima.
pub const CALIBRATION_SUPPORT_THRESHOLD_CAVEAT: &str = "calibration_support_threshold_not_met";

fn fail(code: &str, message: &str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn media_type_label(media_type: MediaType) -> &'static str {
    match media_type {
        MediaType::Text => "text",
        MediaType::Code => "code",
        MediaType::Mixed => "mixed",
    }
}

fn cmp_f64_desc(left: f64, right: f64) -> Ordering {
    match right.partial_cmp(&left) {
        Some(ordering) => ordering,
        None => Ordering::Equal,
    }
}

fn validate_feature_range(
    value: Option<f64>,
    lower: f64,
    upper: f64,
) -> Result<Option<f64>, DetectionError> {
    match value {
        None => Ok(None),
        Some(value) if value.is_finite() && value >= lower && value <= upper => Ok(Some(value)),
        Some(_) => Err(fail(
            "invalid_feature_value",
            "feature observation is non-finite or outside its valid range",
        )),
    }
}

/// Scorer-artifact compatibility facts needed before any score call.
///
/// The loader/owner verifies artifact identity and SHA-256 against the
/// manifest and supplies the declared feature schema and missingness rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScorerFeatureCompatibility {
    /// Scorer artifact identifier equals the manifest's declared scorer identity.
    pub artifact_identity_matches_manifest: bool,
    /// Loaded scorer artifact SHA-256 equals the manifest's declared scorer hash.
    pub artifact_sha256_matches_manifest: bool,
    /// Scorer artifact schema version is compatible with the v1 boundary.
    pub schema_version_compatible: bool,
    /// Feature names declared by the scorer artifact, in artifact order.
    pub declared_features: Vec<String>,
    /// Whether the scorer's missingness rule accepts the unavailable-anomaly
    /// representation (`robust_cohort_anomaly = 0.0`, `missingness_flag = 1.0`).
    pub accepts_unavailable_anomaly: bool,
}

impl ScorerFeatureCompatibility {
    /// Compatibility record for the v1 five-feature schema with matched
    /// identity and hash.
    pub fn v1(accepts_unavailable_anomaly: bool) -> Self {
        Self {
            artifact_identity_matches_manifest: true,
            artifact_sha256_matches_manifest: true,
            schema_version_compatible: true,
            declared_features: V1_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            accepts_unavailable_anomaly,
        }
    }

    /// No compatible scorer artifact is loaded.
    pub fn incompatible() -> Self {
        Self {
            artifact_identity_matches_manifest: false,
            artifact_sha256_matches_manifest: false,
            schema_version_compatible: false,
            declared_features: Vec::new(),
            accepts_unavailable_anomaly: false,
        }
    }

    /// True when the declared feature names are exactly the five v1 names.
    pub fn feature_schema_matches_v1(&self) -> bool {
        v1_feature_schema_matches(&self.declared_features)
    }

    /// A scorer is compatible only when identity, hash, schema version,
    /// exact five-feature schema, and missingness rule are all compatible.
    pub fn is_compatible(&self) -> bool {
        self.artifact_identity_matches_manifest
            && self.artifact_sha256_matches_manifest
            && self.schema_version_compatible
            && self.feature_schema_matches_v1()
    }
}

/// True when declared feature names are exactly the five v1 names, in any order.
pub fn v1_feature_schema_matches(declared_features: &[String]) -> bool {
    if declared_features.len() != V1_FEATURE_NAMES.len() {
        return false;
    }
    let declared: BTreeSet<&str> = declared_features.iter().map(String::as_str).collect();
    declared.len() == V1_FEATURE_NAMES.len()
        && V1_FEATURE_NAMES.iter().all(|name| declared.contains(name))
}

/// Content-derived observations supplied for one pair. Side order is not an
/// input: every field is already symmetric over the pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeatureObservations {
    pub bilateral_min_coverage: Option<f64>,
    pub max_char5_jaccard: Option<f64>,
    pub max_cosine: Option<f64>,
    pub robust_cohort_anomaly: Option<f64>,
}

impl FeatureObservations {
    /// Take the canonical lexical signals from a prepared pair match and pair
    /// them with supplied embedding-cosine and cohort-anomaly observations.
    pub fn from_lexical_match(
        lexical: &LexicalMatch,
        max_cosine: Option<f64>,
        robust_cohort_anomaly: Option<f64>,
    ) -> Self {
        Self {
            bilateral_min_coverage: lexical.bilateral_min_coverage,
            max_char5_jaccard: lexical.max_char5_jaccard,
            max_cosine,
            robust_cohort_anomaly,
        }
    }
}

/// A scoring signal that was unavailable or not representable for a compatible
/// scorer. Unavailable required signals are never silently replaced by zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MissingSignal {
    BilateralMinCoverage,
    MaxChar5Jaccard,
    MaxCosine,
    RobustCohortAnomaly,
}

impl MissingSignal {
    /// Feature name associated with the missing signal.
    pub fn feature_name(self) -> &'static str {
        match self {
            Self::BilateralMinCoverage => FEATURE_BILATERAL_MIN_COVERAGE,
            Self::MaxChar5Jaccard => FEATURE_MAX_CHAR5_JACCARD,
            Self::MaxCosine => FEATURE_MAX_COSINE,
            Self::RobustCohortAnomaly => FEATURE_ROBUST_COHORT_ANOMALY,
        }
    }
}

/// Outcome of v1 feature construction.
///
/// `features` is present only when a compatible scorer is loaded and every
/// required signal is available or explicitly representable. When it is
/// `None`, no `ModelBoundary::score` call may be made.
#[derive(Clone, Debug, PartialEq)]
pub struct FeatureEvaluation {
    pub features: Option<BTreeMap<String, f64>>,
    /// Signals unavailable or not representable, in fixed feature order.
    pub missing_required: Vec<MissingSignal>,
    /// Whether the supplied scorer compatibility declares the v1 schema.
    pub scorer_compatible: bool,
    /// True only when the built feature map represents an unavailable cohort
    /// anomaly explicitly as `0.0` with `missingness_flag = 1.0`.
    pub anomaly_flagged_unavailable: bool,
}

impl FeatureEvaluation {
    /// True when the feature map may be passed to a compatible scorer.
    pub fn is_scorable(&self) -> bool {
        self.features.is_some()
    }
}

/// Construct the symmetric five-feature v1 scoring map.
///
/// `bilateral_min_coverage`, `max_char5_jaccard`, and `max_cosine` are
/// required and unavailable values are never silently zeroed. An unavailable
/// `robust_cohort_anomaly` is represented as `0.0` with `missingness_flag =
/// 1.0` only when a compatible scorer declares support for that missingness
/// schema; otherwise no feature map is produced.
pub fn build_v1_features(
    observations: &FeatureObservations,
    scorer: &ScorerFeatureCompatibility,
) -> Result<FeatureEvaluation, DetectionError> {
    let bilateral = validate_feature_range(observations.bilateral_min_coverage, 0.0, 1.0)?;
    let jaccard = validate_feature_range(observations.max_char5_jaccard, 0.0, 1.0)?;
    let cosine = validate_feature_range(observations.max_cosine, -1.0, 1.0)?;
    let anomaly = match observations.robust_cohort_anomaly {
        Some(value) if !value.is_finite() => {
            return Err(fail(
                "invalid_feature_value",
                "robust cohort anomaly must be finite when available",
            ));
        }
        other => other,
    };

    let scorer_compatible = scorer.is_compatible();
    let mut missing_required = Vec::new();
    if bilateral.is_none() {
        missing_required.push(MissingSignal::BilateralMinCoverage);
    }
    if jaccard.is_none() {
        missing_required.push(MissingSignal::MaxChar5Jaccard);
    }
    if cosine.is_none() {
        missing_required.push(MissingSignal::MaxCosine);
    }
    let anomaly_missing = anomaly.is_none();
    let flagged_anomaly =
        anomaly_missing && scorer_compatible && scorer.accepts_unavailable_anomaly;
    if anomaly_missing && !flagged_anomaly {
        missing_required.push(MissingSignal::RobustCohortAnomaly);
    }

    if !scorer_compatible || !missing_required.is_empty() {
        return Ok(FeatureEvaluation {
            features: None,
            missing_required,
            scorer_compatible,
            anomaly_flagged_unavailable: false,
        });
    }

    let (Some(bilateral), Some(jaccard), Some(cosine)) = (bilateral, jaccard, cosine) else {
        return Err(fail(
            "invalid_feature_value",
            "required feature observation is unavailable",
        ));
    };

    let mut features = BTreeMap::new();
    features.insert(FEATURE_BILATERAL_MIN_COVERAGE.to_owned(), bilateral);
    features.insert(FEATURE_MAX_CHAR5_JACCARD.to_owned(), jaccard);
    features.insert(FEATURE_MAX_COSINE.to_owned(), cosine);
    features.insert(
        FEATURE_ROBUST_COHORT_ANOMALY.to_owned(),
        if flagged_anomaly {
            0.0
        } else {
            anomaly.unwrap_or(0.0)
        },
    );
    features.insert(
        FEATURE_MISSINGNESS_FLAG.to_owned(),
        if flagged_anomaly { 1.0 } else { 0.0 },
    );

    Ok(FeatureEvaluation {
        features: Some(features),
        missing_required,
        scorer_compatible,
        anomaly_flagged_unavailable: flagged_anomaly,
    })
}

/// Logistic calibration parameters: `p = sigmoid(slope * raw_score + intercept)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlattParameters {
    pub slope: f64,
    pub intercept: f64,
}

impl PlattParameters {
    /// Validate finite parameters with a strictly positive slope.
    pub fn validate(&self) -> Result<(), DetectionError> {
        if !self.slope.is_finite() || self.slope <= 0.0 || !self.intercept.is_finite() {
            return Err(fail(
                "invalid_calibration_artifact",
                "calibration parameters must be finite with a positive slope",
            ));
        }
        Ok(())
    }

    /// Apply the artifact's calibration function to a supplied raw score.
    pub fn probability(&self, raw_score: f64) -> f64 {
        let logit = self.slope * raw_score + self.intercept;
        if logit >= 0.0 {
            1.0 / (1.0 + (-logit).exp())
        } else {
            let exp_value = logit.exp();
            exp_value / (1.0 + exp_value)
        }
    }
}

/// Supported raw-score applicability interval for one calibration stratum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ApplicabilityRange {
    pub lower: f64,
    pub upper: f64,
}

impl ApplicabilityRange {
    fn validate(&self) -> Result<(), DetectionError> {
        if !self.lower.is_finite() || !self.upper.is_finite() || self.lower > self.upper {
            return Err(fail(
                "invalid_calibration_artifact",
                "calibration applicability bounds must be finite and ordered",
            ));
        }
        Ok(())
    }

    fn contains(&self, value: f64) -> bool {
        value >= self.lower && value <= self.upper
    }
}

/// Fit/check support counts for one calibration stratum or `global`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationSupportRecord {
    pub key: String,
    pub fit_positives: u64,
    pub fit_negatives: u64,
    pub fit_groups: u64,
    pub check_positives: u64,
    pub check_negatives: u64,
    pub check_groups: u64,
    pub supported: bool,
    pub reason: Option<String>,
}

/// Typed versioned calibration artifact applied without fitting in core.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationArtifact {
    pub schema: String,
    pub artifact_id: String,
    pub version: String,
    pub target: String,
    pub reference_population: String,
    pub base_rate: f64,
    pub global_params: Option<PlattParameters>,
    pub strata_params: BTreeMap<String, PlattParameters>,
    pub support_records: Vec<CalibrationSupportRecord>,
    pub stratum_names: Vec<String>,
    pub applicability: BTreeMap<String, ApplicabilityRange>,
    pub min_positives: u64,
    pub min_negatives: u64,
    pub min_groups: u64,
    pub uncertainty_z: f64,
}

impl CalibrationArtifact {
    /// Validate artifact structure, parameters, supported-stratum parameter
    /// coherence, and applicability bounds.
    pub fn validate(&self) -> Result<(), DetectionError> {
        if self.schema != CALIBRATION_ARTIFACT_SCHEMA
            || self.artifact_id.is_empty()
            || self.version.is_empty()
            || self.target != CALIBRATION_TARGET
            || self.reference_population.is_empty()
        {
            return Err(fail(
                "invalid_calibration_artifact",
                "calibration artifact schema, identity, or target is invalid",
            ));
        }
        if !self.base_rate.is_finite() || !(0.0..=1.0).contains(&self.base_rate) {
            return Err(fail(
                "invalid_calibration_artifact",
                "calibration base rate must be finite and within [0, 1]",
            ));
        }
        if !self.uncertainty_z.is_finite() || self.uncertainty_z <= 0.0 {
            return Err(fail(
                "invalid_calibration_artifact",
                "calibration uncertainty z-value must be finite and positive",
            ));
        }
        if let Some(global_params) = &self.global_params {
            global_params.validate()?;
        }
        for (key, params) in &self.strata_params {
            if key.is_empty() {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration stratum parameter keys must be non-empty",
                ));
            }
            params.validate()?;
        }
        for range in self.applicability.values() {
            range.validate()?;
        }

        let mut seen_records = BTreeSet::new();
        for record in &self.support_records {
            if record.key.is_empty() || !seen_records.insert(record.key.as_str()) {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration support record keys must be non-empty and unique",
                ));
            }
            if record.supported {
                if record.key == "global" {
                    if self.global_params.is_none() {
                        return Err(fail(
                            "invalid_calibration_artifact",
                            "supported global calibration support requires parameters",
                        ));
                    }
                } else if !self.strata_params.contains_key(&record.key) {
                    return Err(fail(
                        "invalid_calibration_artifact",
                        "supported calibration stratum requires parameters",
                    ));
                }
            }
        }
        if self.global_params.is_some() {
            let Some(record) = self
                .support_records
                .iter()
                .find(|record| record.key == "global")
            else {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration parameters require a global support record",
                ));
            };
            if !record.supported {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "global calibration parameters require supported global support",
                ));
            }
        }
        for key in self.strata_params.keys() {
            let Some(record) = self
                .support_records
                .iter()
                .find(|record| &record.key == key)
            else {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration parameters require a matching support record",
                ));
            };
            if !record.supported {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration parameters require supported stratum support",
                ));
            }
        }

        let mut seen_names = BTreeSet::new();
        for name in &self.stratum_names {
            if name.is_empty() || !seen_names.insert(name.as_str()) {
                return Err(fail(
                    "invalid_calibration_artifact",
                    "calibration stratum names must be non-empty and unique",
                ));
            }
        }
        Ok(())
    }
}

/// Pair stratum supplied for calibration applicability lookup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CalibrationStratum {
    pub modality: Option<MediaType>,
    pub language: Option<String>,
    pub length: Option<String>,
    pub cohort_size: Option<String>,
    pub assignment_family: Option<String>,
}

impl CalibrationStratum {
    /// True when no stratum dimension is declared; lookup then uses `global`.
    pub fn is_empty(&self) -> bool {
        self.modality.is_none()
            && self.language.is_none()
            && self.length.is_none()
            && self.cohort_size.is_none()
            && self.assignment_family.is_none()
    }

    /// Canonical `name -> value` map in ascending name order.
    pub fn key_map(&self) -> BTreeMap<String, String> {
        let mut keys = BTreeMap::new();
        if let Some(modality) = self.modality {
            keys.insert("modality".to_owned(), media_type_label(modality).to_owned());
        }
        if let Some(language) = &self.language {
            keys.insert("language".to_owned(), language.clone());
        }
        if let Some(length) = &self.length {
            keys.insert("length".to_owned(), length.clone());
        }
        if let Some(cohort_size) = &self.cohort_size {
            keys.insert("cohort_size".to_owned(), cohort_size.clone());
        }
        if let Some(assignment_family) = &self.assignment_family {
            keys.insert("assignment_family".to_owned(), assignment_family.clone());
        }
        keys
    }

    /// Typed support scope describing this stratum with the given support count.
    pub fn support_scope(&self, support_count: u64) -> SupportScope {
        SupportScope {
            modality: self.modality.into_iter().collect(),
            languages: self.language.iter().cloned().collect(),
            length_regime: self.length.clone(),
            cohort_size_regime: self.cohort_size.clone(),
            assignment_family: self.assignment_family.clone(),
            support_count,
        }
    }
}

/// Calibration result for a supplied raw score; never a misconduct probability
/// label and never fitted in core.
#[derive(Clone, Debug, PartialEq)]
pub enum CalibrationOutcome {
    Calibrated(CalibratedRisk),
    Uncalibrated(UncalibratedRisk),
}

fn support_thresholds_met(
    artifact: &CalibrationArtifact,
    record: &CalibrationSupportRecord,
) -> bool {
    record.fit_positives >= artifact.min_positives
        && record.fit_negatives >= artifact.min_negatives
        && record.fit_groups >= artifact.min_groups
        && record.check_positives >= artifact.min_positives
        && record.check_negatives >= artifact.min_negatives
        && record.check_groups >= artifact.min_groups
}

fn support_unavailable_caveat(
    artifact: &CalibrationArtifact,
    record: &CalibrationSupportRecord,
) -> Option<String> {
    if !record.supported {
        return Some(
            record
                .reason
                .as_deref()
                .filter(|reason| !reason.is_empty())
                .unwrap_or(CALIBRATION_SUPPORT_THRESHOLD_CAVEAT)
                .to_owned(),
        );
    }
    if !support_thresholds_met(artifact, record) {
        return Some(CALIBRATION_SUPPORT_THRESHOLD_CAVEAT.to_owned());
    }
    None
}

fn uncalibrated(
    ordinal_score: f64,
    caveat: impl Into<String>,
    small_cohort_caveat: bool,
) -> CalibrationOutcome {
    CalibrationOutcome::Uncalibrated(UncalibratedRisk {
        ordinal_score,
        caveat: caveat.into(),
        small_cohort_caveat,
    })
}

/// Apply a validated calibration artifact's support and applicability rules to
/// a supplied raw ordinal score without fitting.
///
/// A stratum with supported parameters, met support thresholds, and a raw
/// score within the applicability interval yields `Calibrated`; every other
/// condition yields `Uncalibrated` with a deterministic content-free caveat.
pub fn apply_calibration(
    artifact: &CalibrationArtifact,
    raw_score: f64,
    stratum: &CalibrationStratum,
    small_cohort_caveat: bool,
) -> Result<CalibrationOutcome, DetectionError> {
    artifact.validate()?;
    if !raw_score.is_finite() {
        return Err(fail("invalid_raw_score", "raw model score must be finite"));
    }

    let stratum_keys = stratum.key_map();
    let (selected_key, params, support) = if stratum_keys.is_empty() {
        let Some(record) = artifact
            .support_records
            .iter()
            .find(|record| record.key == "global")
        else {
            return Ok(uncalibrated(
                raw_score,
                CALIBRATION_SUPPORT_THRESHOLD_CAVEAT,
                small_cohort_caveat,
            ));
        };
        if let Some(caveat) = support_unavailable_caveat(artifact, record) {
            return Ok(uncalibrated(raw_score, caveat, small_cohort_caveat));
        }
        let Some(params) = artifact.global_params else {
            return Ok(uncalibrated(
                raw_score,
                "missing_calibration_parameters",
                small_cohort_caveat,
            ));
        };
        (
            "global".to_owned(),
            params,
            record.fit_positives.saturating_add(record.fit_negatives),
        )
    } else {
        let keys: Vec<String> = stratum_keys
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        for key in &keys {
            let Some(record) = artifact
                .support_records
                .iter()
                .find(|record| &record.key == key)
            else {
                return Ok(uncalibrated(
                    raw_score,
                    format!("unsupported_stratum:{key}"),
                    small_cohort_caveat,
                ));
            };
            if let Some(caveat) = support_unavailable_caveat(artifact, record) {
                return Ok(uncalibrated(raw_score, caveat, small_cohort_caveat));
            }
        }

        let mut sorted_keys = keys;
        sorted_keys.sort();
        let Some(selected_key) = sorted_keys
            .into_iter()
            .find(|key| artifact.strata_params.contains_key(key))
        else {
            return Ok(uncalibrated(
                raw_score,
                "missing_calibration_parameters",
                small_cohort_caveat,
            ));
        };
        let Some(params) = artifact.strata_params.get(&selected_key).copied() else {
            return Ok(uncalibrated(
                raw_score,
                "missing_calibration_parameters",
                small_cohort_caveat,
            ));
        };
        let Some(record) = artifact
            .support_records
            .iter()
            .find(|record| record.key == selected_key)
        else {
            return Ok(uncalibrated(
                raw_score,
                CALIBRATION_SUPPORT_THRESHOLD_CAVEAT,
                small_cohort_caveat,
            ));
        };
        (
            selected_key,
            params,
            record.fit_positives.saturating_add(record.fit_negatives),
        )
    };

    let Some(range) = artifact.applicability.get(&selected_key) else {
        return Ok(uncalibrated(
            raw_score,
            "missing_applicability_domain",
            small_cohort_caveat,
        ));
    };
    if !range.contains(raw_score) {
        return Ok(uncalibrated(
            raw_score,
            "raw_score_outside_calibration_range",
            small_cohort_caveat,
        ));
    }

    let probability = params.probability(raw_score);
    let support_denominator = (support.max(1)) as f64;
    let standard_error =
        ((probability * (1.0 - probability)).max(0.0) / support_denominator).sqrt();
    let lower = (probability - artifact.uncertainty_z * standard_error).clamp(0.0, 1.0);
    let upper = (probability + artifact.uncertainty_z * standard_error).clamp(0.0, 1.0);

    Ok(CalibrationOutcome::Calibrated(CalibratedRisk {
        target: artifact.target.clone(),
        reference_population: artifact.reference_population.clone(),
        base_rate: artifact.base_rate,
        value: probability,
        uncertainty: Uncertainty::Interval {
            lower,
            upper,
            confidence_level: CALIBRATION_CONFIDENCE_LEVEL,
        },
        applicability: ApplicabilityDomain::InDomain,
        support: stratum.support_scope(support),
    }))
}

/// Identity provenance for a loaded versioned policy artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactProvenance {
    pub artifact_id: String,
    pub version: String,
    pub artifact_sha256: String,
}

impl ArtifactProvenance {
    /// Validate non-empty identity/version and lowercase SHA-256 format.
    pub fn validate(&self) -> Result<(), DetectionError> {
        if self.artifact_id.is_empty()
            || self.version.is_empty()
            || !is_lowercase_sha256(&self.artifact_sha256)
        {
            return Err(fail(
                "invalid_artifact_provenance",
                "artifact provenance requires non-empty identity/version and a lowercase SHA-256",
            ));
        }
        Ok(())
    }
}

/// Calibration selection supplied for a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationInput<'a> {
    /// The manifest declares no calibration version; output is uncalibrated only.
    Absent,
    /// A loaded calibration artifact with its verified identity provenance.
    Supplied {
        artifact: &'a CalibrationArtifact,
        provenance: &'a ArtifactProvenance,
    },
}

impl<'a> CalibrationInput<'a> {
    /// Supplied calibration artifact, if any.
    pub fn artifact(self) -> Option<&'a CalibrationArtifact> {
        match self {
            Self::Absent => None,
            Self::Supplied { artifact, .. } => Some(artifact),
        }
    }
}

/// Threshold-policy selection supplied for a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThresholdPolicyInput<'a> {
    /// No threshold-policy artifact is supplied; no band is invented.
    Absent,
    /// A loaded threshold-policy artifact with its verified identity provenance.
    Supplied {
        artifact: &'a ThresholdPolicyArtifact,
        provenance: &'a ArtifactProvenance,
    },
}

impl<'a> ThresholdPolicyInput<'a> {
    /// Supplied threshold-policy artifact, if any.
    pub fn artifact(self) -> Option<&'a ThresholdPolicyArtifact> {
        match self {
            Self::Absent => None,
            Self::Supplied { artifact, .. } => Some(artifact),
        }
    }
}

/// Validate calibration version/artifact/provenance coherence before scoring.
///
/// Declared calibration version with a missing or mismatched artifact or
/// provenance is refused; absence of a declared version is valid only with no
/// supplied calibration artifact.
pub fn validate_calibration_binding(
    declared_version: Option<&str>,
    input: CalibrationInput<'_>,
) -> Result<(), DetectionError> {
    match (declared_version, input) {
        (None, CalibrationInput::Absent) => Ok(()),
        (None, CalibrationInput::Supplied { .. }) => Err(fail(
            "calibration_version_mismatch",
            "calibration artifact supplied without a declared calibration version",
        )),
        (Some(version), CalibrationInput::Absent) => {
            if version.is_empty() {
                return Err(fail(
                    "missing_version",
                    "declared calibration version must be non-empty",
                ));
            }
            Err(fail(
                "missing_calibration_artifact",
                "declared calibration version requires a calibration artifact",
            ))
        }
        (
            Some(version),
            CalibrationInput::Supplied {
                artifact,
                provenance,
            },
        ) => {
            if version.is_empty() {
                return Err(fail(
                    "missing_version",
                    "declared calibration version must be non-empty",
                ));
            }
            artifact.validate()?;
            provenance.validate()?;
            if artifact.version != version || provenance.version != version {
                return Err(fail(
                    "calibration_version_mismatch",
                    "calibration artifact version does not match the declared calibration version",
                ));
            }
            if artifact.artifact_id != provenance.artifact_id {
                return Err(fail(
                    "calibration_provenance_mismatch",
                    "calibration artifact identity does not match provenance",
                ));
            }
            Ok(())
        }
    }
}

/// One ordered review-priority band with optional inclusive lower bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct ThresholdBand {
    pub label: String,
    pub calibrated_risk_min: Option<f64>,
    pub uncalibrated_ordinal_min: Option<f64>,
}

/// Typed versioned review-priority threshold policy artifact; core applies it
/// without fitting.
#[derive(Clone, Debug, PartialEq)]
pub struct ThresholdPolicyArtifact {
    pub artifact_id: String,
    pub version: String,
    /// Ordered highest to lowest review priority.
    pub bands: Vec<ThresholdBand>,
}

impl ThresholdPolicyArtifact {
    /// Validate unique non-empty labels, threshold presence, and bounds.
    pub fn validate(&self) -> Result<(), DetectionError> {
        if self.artifact_id.is_empty() || self.version.is_empty() {
            return Err(fail(
                "invalid_threshold_policy_artifact",
                "threshold policy identity and version must be non-empty",
            ));
        }
        if self.bands.is_empty() {
            return Err(fail(
                "invalid_threshold_policy_artifact",
                "threshold policy must declare at least one band",
            ));
        }
        let mut labels = BTreeSet::new();
        for band in &self.bands {
            if band.label.trim().is_empty() || !labels.insert(band.label.as_str()) {
                return Err(fail(
                    "invalid_threshold_policy_artifact",
                    "threshold band labels must be non-empty and unique",
                ));
            }
            if band.calibrated_risk_min.is_none() && band.uncalibrated_ordinal_min.is_none() {
                return Err(fail(
                    "invalid_threshold_policy_artifact",
                    "threshold band must declare at least one lower bound",
                ));
            }
            if let Some(min) = band.calibrated_risk_min {
                if !min.is_finite() || !(0.0..=1.0).contains(&min) {
                    return Err(fail(
                        "invalid_threshold_policy_artifact",
                        "calibrated risk lower bound must be finite and within [0, 1]",
                    ));
                }
            }
            if let Some(min) = band.uncalibrated_ordinal_min {
                if !min.is_finite() {
                    return Err(fail(
                        "invalid_threshold_policy_artifact",
                        "uncalibrated ordinal lower bound must be finite",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Zero-based policy priority of a band label (`0` is highest priority).
    pub fn band_priority(&self, label: &str) -> Option<u64> {
        self.bands
            .iter()
            .position(|band| band.label == label)
            .map(|index| index as u64)
    }

    /// Assign the first band whose applicable threshold for the risk scale is
    /// met. A scale with no declared threshold, a fully explained pair, or a
    /// pair with no risk estimate receives no band.
    pub fn band_for(&self, scale: RiskScale, risk_value: f64) -> Option<RiskBand> {
        if !risk_value.is_finite() {
            return None;
        }
        for band in &self.bands {
            let threshold = match scale {
                RiskScale::CalibratedRisk => band.calibrated_risk_min,
                RiskScale::UncalibratedOrdinal => band.uncalibrated_ordinal_min,
                RiskScale::UnscoredMissingRequiredSignal | RiskScale::FullyExplained => None,
            };
            if let Some(minimum) = threshold {
                if risk_value >= minimum {
                    return Some(RiskBand {
                        label: band.label.clone(),
                    });
                }
            }
        }
        None
    }
}

/// Validate threshold-policy version/artifact/provenance coherence before
/// scoring. A mismatched supplied artifact is refused; no supplied artifact is
/// valid and yields no band even though the version string is recorded.
pub fn validate_threshold_policy_binding(
    declared_version: &str,
    input: ThresholdPolicyInput<'_>,
) -> Result<(), DetectionError> {
    if declared_version.is_empty() {
        return Err(fail(
            "missing_version",
            "declared threshold policy version must be non-empty",
        ));
    }
    match input {
        ThresholdPolicyInput::Absent => Ok(()),
        ThresholdPolicyInput::Supplied {
            artifact,
            provenance,
        } => {
            artifact.validate()?;
            provenance.validate()?;
            if artifact.version != declared_version || provenance.version != declared_version {
                return Err(fail(
                    "threshold_policy_version_mismatch",
                    "threshold policy artifact version does not match the declared version",
                ));
            }
            if artifact.artifact_id != provenance.artifact_id {
                return Err(fail(
                    "threshold_policy_provenance_mismatch",
                    "threshold policy artifact identity does not match provenance",
                ));
            }
            Ok(())
        }
    }
}

/// Explicit scale-safe risk classes in fixed protocol ranking order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskScale {
    CalibratedRisk,
    UncalibratedOrdinal,
    UnscoredMissingRequiredSignal,
    FullyExplained,
}

/// Inputs for applying calibration and threshold policy to one supplied
/// observation. No model call is made and no score is fabricated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiskPolicyRequest<'a> {
    pub explanation_status: ExplanationStatus,
    /// Raw ordinal score returned by a compatible scorer, or `None` when no
    /// score was produced (missing required signal or no compatible scorer).
    pub raw_score: Option<f64>,
    pub stratum: &'a CalibrationStratum,
    pub calibration_version: Option<&'a str>,
    pub calibration: CalibrationInput<'a>,
    pub threshold_policy_version: &'a str,
    pub threshold_policy: ThresholdPolicyInput<'a>,
    pub small_cohort_caveat: bool,
}

/// Risk policy result with its explicit ranking scale.
#[derive(Clone, Debug, PartialEq)]
pub struct RiskPolicyOutcome {
    pub scale: RiskScale,
    /// Present only when a risk estimate exists; `None` for `FullyExplained`
    /// and `UnscoredMissingRequiredSignal`.
    pub assessment: Option<RiskAssessment>,
}

impl RiskPolicyOutcome {
    /// Active review-priority band, if any.
    pub fn band(&self) -> Option<&RiskBand> {
        self.assessment
            .as_ref()
            .and_then(|assessment| assessment.band.as_ref())
    }

    /// Calibrated value or uncalibrated ordinal score, never compared across
    /// scales; `None` when no risk estimate exists.
    pub fn risk_value(&self) -> Option<f64> {
        match &self.assessment {
            Some(assessment) => match &assessment.estimate {
                RiskEstimate::Calibrated(risk) => Some(risk.value),
                RiskEstimate::Uncalibrated(risk) => Some(risk.ordinal_score),
            },
            None => None,
        }
    }

    /// Build a ranking observation with supplied lexical match observations.
    pub fn ranking_observation(&self, pair_id: &str, lexical: &LexicalMatch) -> RankingObservation {
        RankingObservation {
            pair_id: pair_id.to_owned(),
            scale: self.scale,
            risk_value: self.risk_value(),
            band: self.band().cloned(),
            localized_match_strength: lexical.localized_match_strength,
            bilateral_min_coverage: lexical.bilateral_min_coverage,
        }
    }
}

/// Apply typed calibration and threshold artifacts to supplied observations.
///
/// Validates artifact bindings before classification, suppresses risk and band
/// for a `FullyExplained` pair, produces no risk when no raw score was
/// supplied, falls back to uncalibrated ordinal risk when calibration is
/// absent or unsupported, and assigns a band only from a supplied policy.
pub fn apply_risk_policy(
    request: &RiskPolicyRequest<'_>,
) -> Result<RiskPolicyOutcome, DetectionError> {
    validate_calibration_binding(request.calibration_version, request.calibration)?;
    validate_threshold_policy_binding(request.threshold_policy_version, request.threshold_policy)?;

    if request.explanation_status == ExplanationStatus::FullyExplained {
        return Ok(RiskPolicyOutcome {
            scale: RiskScale::FullyExplained,
            assessment: None,
        });
    }

    let Some(raw_score) = request.raw_score else {
        return Ok(RiskPolicyOutcome {
            scale: RiskScale::UnscoredMissingRequiredSignal,
            assessment: None,
        });
    };
    if !raw_score.is_finite() {
        return Err(fail("invalid_raw_score", "raw model score must be finite"));
    }

    let threshold_policy = request.threshold_policy.artifact();
    let calibration_version = request
        .calibration_version
        .map(|version| version.to_owned());
    let (scale, estimate) = match request.calibration {
        CalibrationInput::Absent => {
            let estimate = RiskEstimate::Uncalibrated(UncalibratedRisk {
                ordinal_score: raw_score,
                caveat: CALIBRATION_ABSENT_CAVEAT.to_owned(),
                small_cohort_caveat: request.small_cohort_caveat,
            });
            (RiskScale::UncalibratedOrdinal, estimate)
        }
        CalibrationInput::Supplied { artifact, .. } => {
            match apply_calibration(
                artifact,
                raw_score,
                request.stratum,
                request.small_cohort_caveat,
            )? {
                CalibrationOutcome::Calibrated(risk) => {
                    (RiskScale::CalibratedRisk, RiskEstimate::Calibrated(risk))
                }
                CalibrationOutcome::Uncalibrated(risk) => (
                    RiskScale::UncalibratedOrdinal,
                    RiskEstimate::Uncalibrated(risk),
                ),
            }
        }
    };

    let risk_value = match &estimate {
        RiskEstimate::Calibrated(risk) => risk.value,
        RiskEstimate::Uncalibrated(risk) => risk.ordinal_score,
    };
    let band = threshold_policy.and_then(|policy| policy.band_for(scale, risk_value));
    let assessment = RiskAssessment {
        estimate,
        band,
        calibration_version,
        threshold_policy_version: request.threshold_policy_version.to_owned(),
        small_cohort_caveat: request.small_cohort_caveat,
    };
    Ok(RiskPolicyOutcome {
        scale,
        assessment: Some(assessment),
    })
}

/// One evaluated or partial pair's supplied ranking observations.
#[derive(Clone, Debug, PartialEq)]
pub struct RankingObservation {
    pub pair_id: Id,
    pub scale: RiskScale,
    /// Present only for calibrated and uncalibrated ordinal scales.
    pub risk_value: Option<f64>,
    pub band: Option<RiskBand>,
    pub localized_match_strength: f64,
    pub bilateral_min_coverage: Option<f64>,
}

impl RankingObservation {
    /// Validate scale/value consistency, band eligibility, and finite ranges.
    pub fn validate(&self) -> Result<(), DetectionError> {
        if self.pair_id.is_empty() {
            return Err(fail(
                "invalid_ranking_observation",
                "ranking observation requires a non-empty pair identifier",
            ));
        }
        match self.scale {
            RiskScale::CalibratedRisk => {
                let Some(value) = self.risk_value else {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "calibrated risk ranking requires a value",
                    ));
                };
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "calibrated risk value must be finite and within [0, 1]",
                    ));
                }
            }
            RiskScale::UncalibratedOrdinal => {
                let Some(value) = self.risk_value else {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "uncalibrated ordinal ranking requires a value",
                    ));
                };
                if !value.is_finite() {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "uncalibrated ordinal score must be finite",
                    ));
                }
            }
            RiskScale::UnscoredMissingRequiredSignal | RiskScale::FullyExplained => {
                if self.risk_value.is_some() {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "no-risk ranking classes cannot carry a risk value",
                    ));
                }
                if self.band.is_some() {
                    return Err(fail(
                        "invalid_ranking_observation",
                        "no-risk ranking classes cannot carry a review band",
                    ));
                }
            }
        }
        if let Some(band) = &self.band {
            if band.label.trim().is_empty() {
                return Err(fail(
                    "invalid_ranking_observation",
                    "ranking review band label must be non-empty",
                ));
            }
        }
        if !self.localized_match_strength.is_finite()
            || !(0.0..=1.0).contains(&self.localized_match_strength)
        {
            return Err(fail(
                "invalid_ranking_observation",
                "localized match strength must be finite and within [0, 1]",
            ));
        }
        if let Some(coverage) = self.bilateral_min_coverage {
            if !coverage.is_finite() || !(0.0..=1.0).contains(&coverage) {
                return Err(fail(
                    "invalid_ranking_observation",
                    "bilateral minimum coverage must be finite and within [0, 1]",
                ));
            }
        }
        Ok(())
    }
}

/// Deterministic lexicographic ranking key. `Ord` places higher review
/// priority first: `Less` means earlier in the ranked output.
#[derive(Clone, Debug)]
pub struct RankingKey {
    band_priority: Option<u64>,
    scale: RiskScale,
    risk_value: Option<f64>,
    localized_match_strength: f64,
    bilateral_min_coverage: Option<f64>,
    pair_id: Id,
}

impl RankingKey {
    pub fn band_priority(&self) -> Option<u64> {
        self.band_priority
    }

    pub fn scale(&self) -> RiskScale {
        self.scale
    }

    pub fn risk_value(&self) -> Option<f64> {
        self.risk_value
    }

    pub fn localized_match_strength(&self) -> f64 {
        self.localized_match_strength
    }

    pub fn bilateral_min_coverage(&self) -> Option<f64> {
        self.bilateral_min_coverage
    }

    pub fn pair_id(&self) -> &str {
        &self.pair_id
    }

    /// Compare review priority: banded before unbanded, band priority highest
    /// first, explicit risk scale order, value highest only within calibrated
    /// or uncalibrated scales, localized match strength descending, bilateral
    /// coverage descending with unavailable last, then canonical `pair_id`
    /// ascending.
    pub fn compare(&self, other: &Self) -> Ordering {
        let band = match (self.band_priority, other.band_priority) {
            (Some(left), Some(right)) => left.cmp(&right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        if band != Ordering::Equal {
            return band;
        }

        let scale = self.scale.cmp(&other.scale);
        if scale != Ordering::Equal {
            return scale;
        }

        if matches!(
            self.scale,
            RiskScale::CalibratedRisk | RiskScale::UncalibratedOrdinal
        ) {
            match (self.risk_value, other.risk_value) {
                (Some(left), Some(right)) => {
                    let risk = cmp_f64_desc(left, right);
                    if risk != Ordering::Equal {
                        return risk;
                    }
                }
                (Some(_), None) => return Ordering::Less,
                (None, Some(_)) => return Ordering::Greater,
                (None, None) => {}
            }
        }

        let strength = cmp_f64_desc(
            self.localized_match_strength,
            other.localized_match_strength,
        );
        if strength != Ordering::Equal {
            return strength;
        }

        let coverage = match (self.bilateral_min_coverage, other.bilateral_min_coverage) {
            (Some(left), Some(right)) => cmp_f64_desc(left, right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        if coverage != Ordering::Equal {
            return coverage;
        }

        self.pair_id.cmp(&other.pair_id)
    }
}

impl PartialEq for RankingKey {
    fn eq(&self, other: &Self) -> bool {
        self.band_priority == other.band_priority
            && self.scale == other.scale
            && self.risk_value == other.risk_value
            && self.localized_match_strength == other.localized_match_strength
            && self.bilateral_min_coverage == other.bilateral_min_coverage
            && self.pair_id == other.pair_id
    }
}

impl Eq for RankingKey {}

impl PartialOrd for RankingKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RankingKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.compare(other)
    }
}

fn build_ranking_key(
    observation: &RankingObservation,
    threshold_policy: Option<&ThresholdPolicyArtifact>,
) -> Result<RankingKey, DetectionError> {
    let band_priority = match &observation.band {
        Some(band) => {
            let Some(policy) = threshold_policy else {
                return Err(fail(
                    "unknown_review_band",
                    "a review-priority band requires a supplied threshold policy artifact",
                ));
            };
            let Some(priority) = policy.band_priority(&band.label) else {
                return Err(fail(
                    "unknown_review_band",
                    "review-priority band is not defined by the supplied threshold policy",
                ));
            };
            Some(priority)
        }
        None => None,
    };

    Ok(RankingKey {
        band_priority,
        scale: observation.scale,
        risk_value: observation.risk_value,
        localized_match_strength: observation.localized_match_strength,
        bilateral_min_coverage: observation.bilateral_min_coverage,
        pair_id: observation.pair_id.clone(),
    })
}

/// Build and validate the deterministic ranking key for one supplied
/// observation. When a band is present, it must exist in the supplied policy.
pub fn ranking_key(
    observation: &RankingObservation,
    threshold_policy: Option<&ThresholdPolicyArtifact>,
) -> Result<RankingKey, DetectionError> {
    observation.validate()?;
    if let Some(policy) = threshold_policy {
        policy.validate()?;
    }
    build_ranking_key(observation, threshold_policy)
}

/// One ranked observation in priority order; ranks are unique `1..N`.
#[derive(Clone, Debug, PartialEq)]
pub struct RankedObservation {
    pub rank: u64,
    pub observation: RankingObservation,
}

/// Rank supplied evaluated or partial pair observations by the frozen total
/// ranking order. Duplicate pair identifiers and invalid observations are
/// rejected; output is deterministic and ranks are assigned `1..N`.
pub fn rank_observations(
    observations: &[RankingObservation],
    threshold_policy: Option<&ThresholdPolicyArtifact>,
) -> Result<Vec<RankedObservation>, DetectionError> {
    if let Some(policy) = threshold_policy {
        policy.validate()?;
    }
    let mut seen = BTreeSet::new();
    let mut keyed = Vec::with_capacity(observations.len());
    for observation in observations {
        observation.validate()?;
        if !seen.insert(observation.pair_id.as_str()) {
            return Err(fail(
                "duplicate_pair_id",
                "ranking observations must have unique canonical pair identifiers",
            ));
        }
        keyed.push((
            build_ranking_key(observation, threshold_policy)?,
            observation.clone(),
        ));
    }
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(keyed
        .into_iter()
        .enumerate()
        .map(|(index, (_, observation))| RankedObservation {
            rank: index as u64 + 1,
            observation,
        })
        .collect())
}
