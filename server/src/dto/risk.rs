use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::primitives::*;

/// 校准支持范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SupportScope {
    /// 是否位于校准支持的定义域内。
    pub in_domain: bool,
    /// 匹配层级的校准支持样本数量。
    pub support_count: u64,
    /// 内容模态。
    pub modality: Id,
    /// 语言。
    pub language: Id,
    /// 长度区间。
    pub length_regime: Id,
    /// 队列规模区间。
    pub cohort_size_regime: Id,
    /// 作业家族。
    pub assignment_family: Id,
}

/// 数值不确定区间。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UncertaintyInterval {
    /// 区间下界。
    pub lower: Unit,
    /// 区间上界。
    pub upper: Unit,
    /// 置信水平，取值大于 0 且不超过 1。
    #[schema(exclusive_minimum = 0, maximum = 1)]
    pub level: f64,
}

/// 不确定分带。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UncertaintyBand {
    /// 分带标签。
    pub label: Id,
}

/// 风险不确定性，取数值区间或分带。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum RiskUncertainty {
    /// 数值不确定区间。
    Interval(UncertaintyInterval),
    /// 不确定分带。
    Band(UncertaintyBand),
}

/// 已校准风险评估。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CalibratedRiskAssessment {
    #[schema(inline)]
    pub status: CalibratedStatus,
    /// 审核优先级序数分数，不是概率。
    pub ordinal_score: Unit,
    #[schema(inline)]
    pub review_priority_band: RiskPriorityBand,
    /// 校准版本。
    pub calibration_version: Id,
    /// 阈值版本。
    pub threshold_version: Id,
    /// 校准后的抄袭阳性可能性。
    pub copying_positive_likelihood: Unit,
    /// 风险不确定性。
    pub uncertainty: RiskUncertainty,
    #[schema(inline)]
    pub target: CopyingPositiveTarget,
    /// 参考人群标识符。
    pub reference_population: Id,
    /// 基准发生率。
    pub base_rate: Unit,
    /// 校准支持范围。
    pub support_scope: SupportScope,
    /// 风险说明与注意事项列表。
    pub caveats: Vec<String>,
}

/// 未校准风险评估，仅提供序数分数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UncalibratedRiskAssessment {
    #[schema(inline)]
    pub status: UncalibratedStatus,
    /// 审核优先级序数分数，不是概率。
    pub ordinal_score: Unit,
    #[schema(inline)]
    pub review_priority_band: RiskPriorityBand,
    /// 校准版本。
    pub calibration_version: Id,
    /// 阈值版本。
    pub threshold_version: Id,
    #[schema(inline)]
    pub copying_positive_likelihood: NullValue,
    #[schema(inline)]
    pub uncertainty: NullValue,
    #[schema(inline)]
    pub target: NullValue,
    #[schema(inline)]
    pub reference_population: NullValue,
    #[schema(inline)]
    pub base_rate: NullValue,
    /// 校准支持范围。
    pub support_scope: SupportScope,
    /// 未校准原因说明列表。
    #[schema(min_items = 1)]
    pub caveats: Vec<String>,
}

/// 已完全解释的风险评估，不提供风险分数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FullyExplainedRiskAssessment {
    #[schema(inline)]
    pub status: FullyExplainedStatus,
    #[schema(inline)]
    pub ordinal_score: NullValue,
    #[schema(inline)]
    pub review_priority_band: FullyExplainedPriorityBand,
    /// 校准版本。
    pub calibration_version: Id,
    /// 阈值版本。
    pub threshold_version: Id,
    #[schema(inline)]
    pub copying_positive_likelihood: NullValue,
    #[schema(inline)]
    pub uncertainty: NullValue,
    #[schema(inline)]
    pub target: NullValue,
    #[schema(inline)]
    pub reference_population: NullValue,
    #[schema(inline)]
    pub base_rate: NullValue,
    /// 校准支持范围；无支持范围时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub support_scope: Option<SupportScope>,
    /// 已完全解释的原因说明列表。
    #[schema(min_items = 1)]
    pub caveats: Vec<String>,
}

/// 风险评估，按 status 区分已校准、未校准与已完全解释三种形态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
#[schema(discriminator(
    property_name = "status",
    mapping(
        ("calibrated" = "#/components/schemas/CalibratedRiskAssessment"),
        ("uncalibrated" = "#/components/schemas/UncalibratedRiskAssessment"),
        ("fully_explained" = "#/components/schemas/FullyExplainedRiskAssessment")
    )
))]
pub enum RiskAssessment {
    /// 已校准风险评估。
    Calibrated(CalibratedRiskAssessment),
    /// 未校准风险评估。
    Uncalibrated(UncalibratedRiskAssessment),
    /// 已完全解释风险评估。
    FullyExplained(FullyExplainedRiskAssessment),
}

/// 原始相似度指标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RawSimilarity {
    /// 总体相似度。
    pub overall: Unit,
    /// 局部匹配强度。
    pub localized_strength: Unit,
    /// 左侧提交的匹配覆盖率。
    pub matched_coverage_left: Unit,
    /// 右侧提交的匹配覆盖率。
    pub matched_coverage_right: Unit,
    /// 度量方法版本。
    pub measure_version: Id,
}

/// 队列相对位置指标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CohortRelative {
    /// 基线标识符。
    pub baseline_id: Id,
    #[schema(inline)]
    pub baseline_kind: BaselineKind,
    /// 稳健 z 分数；不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub robust_z: Option<f64>,
    /// 百分位数值，取值范围 0 到 100；不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 0, maximum = 100)]
    pub percentile: Option<f64>,
    /// 是否存在小队列注意事项。
    pub small_cohort_caveat: bool,
    /// 是否回退到受污染基线。
    pub contaminated_fallback: bool,
    /// 说明与注意事项列表。
    pub caveats: Vec<String>,
}

/// 替代解释。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AlternativeExplanation {
    #[schema(inline)]
    pub flag: ExplanationFlag,
    /// 该解释的置信度。
    pub confidence: Unit,
    /// 引用的注册表标识符；未引用注册表条目时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cited_registry_id: Option<Id>,
    /// 解释摘要标识符。
    pub summary: Id,
}
