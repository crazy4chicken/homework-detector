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
    #[schema(minimum = 0)]
    pub support_count: u64,
    /// 内容模态列表，原样复制，可能为空。
    #[schema(inline)]
    pub modality: Vec<MediaType>,
    /// 语言列表，原样复制，可能为空。
    pub languages: Vec<NonEmptyString>,
    /// 长度区间；缺失时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub length_regime: Option<Id>,
    /// 队列规模区间；缺失时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cohort_size_regime: Option<Id>,
    /// 作业家族标识符；缺失时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub assignment_family: Option<Id>,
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
    /// 审核优先级序数分数，来自同一提交对的原始分数，不是概率。
    pub ordinal_score: f64,
    /// 审核优先级分带标签；Core 未提供分带时省略或为 null。
    #[serde(default)]
    pub review_priority_band: Option<Id>,
    /// 校准版本。
    pub calibration_version: Id,
    /// 阈值策略版本。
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
    /// 从 Core 复制的校准支持范围。
    pub support_scope: SupportScope,
}

/// 未校准风险评估，仅提供序数分数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UncalibratedRiskAssessment {
    #[schema(inline)]
    pub status: UncalibratedStatus,
    /// 审核优先级序数分数，不是概率。
    pub ordinal_score: f64,
    /// 审核优先级分带标签；Core 未提供分带时省略或为 null。
    #[serde(default)]
    pub review_priority_band: Option<Id>,
    /// 校准版本；Core 未提供时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub calibration_version: Option<Id>,
    /// 阈值策略版本。
    pub threshold_version: Id,
    /// 未校准原因说明列表，仅包含 Core 的原始原因字符串。
    #[schema(min_items = 1)]
    pub caveats: Vec<String>,
}

/// 风险评估，按 status 区分已校准与未校准两种形态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
#[schema(discriminator(
    property_name = "status",
    mapping(
        ("calibrated" = "#/components/schemas/CalibratedRiskAssessment"),
        ("uncalibrated" = "#/components/schemas/UncalibratedRiskAssessment")
    )
))]
pub enum RiskAssessment {
    /// 已校准风险评估。
    Calibrated(CalibratedRiskAssessment),
    /// 未校准风险评估。
    Uncalibrated(UncalibratedRiskAssessment),
}

/// 原始相似度指标。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RawSimilarity {
    /// 局部匹配强度。
    pub localized_strength: Unit,
    /// 左侧提交的匹配覆盖率；Core 报告不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub matched_coverage_left: Option<Unit>,
    /// 右侧提交的匹配覆盖率；Core 报告不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub matched_coverage_right: Option<Unit>,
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
}

/// 替代解释。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AlternativeExplanation {
    #[schema(inline)]
    pub flag: ExplanationFlag,
    /// 该解释的置信度。
    pub confidence: Unit,
    /// 引用的批次内共享来源注册表标识符；未引用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cited_registry_id: Option<Id>,
    /// 非空的 Core 解释摘要。
    pub summary: Id,
}
