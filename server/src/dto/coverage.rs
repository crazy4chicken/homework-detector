use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::inputs::CandidateIndexSpec;
use super::primitives::*;
use super::risk::UncertaintyInterval;

/// 未评估提交对的原因分布。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageBreakdown {
    /// 被阻断策略排除的数量。
    pub blocking: u64,
    /// 超出候选预算的数量。
    pub budget: u64,
    /// 内容无效的数量。
    pub invalid_content: u64,
    /// 被比较范围排除的数量。
    pub excluded_scope: u64,
    /// 媒体类型不受支持的数量。
    pub unsupported_media: u64,
    /// 其他原因的数量。
    pub other: u64,
}

/// 枚举未评估提交对的查询条件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageEnumerationQuery {
    #[schema(inline)]
    pub status: CoverageEnumerationStatus,
}

/// 枚举未评估提交对的入口说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageEnumeration {
    #[schema(inline)]
    pub endpoint: CoverageInclusionEndpoint,
    #[schema(inline)]
    pub query: CoverageEnumerationQuery,
}

/// 覆盖范围纳入规则说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageInclusion {
    /// 纳入规则版本。
    pub rule_version: Id,
    /// 纳入规则说明列表。
    #[schema(min_items = 1)]
    pub rules: Vec<String>,
    #[schema(inline)]
    pub enumeration: CoverageEnumeration,
}

/// 候选召回估计。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidateRecall {
    #[schema(inline)]
    pub status: CandidateRecallStatus,
    /// 估计方法版本；status 为 estimated 时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub method_version: Option<Id>,
    /// 候选召回率估计值；status 为 unknown 时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub estimate: Option<Unit>,
    /// 估计值的不确定区间；status 为 unknown 时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub uncertainty: Option<UncertaintyInterval>,
    /// 已知召回盲区列表；status 为 estimated 时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub blind_spots: Option<Vec<String>>,
}

/// 覆盖范围账本。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverageLedger {
    /// 运行模式。
    pub mode: Mode,
    /// 覆盖范围是否完整。
    pub coverage_complete: bool,
    /// 覆盖范围是否不完整。
    pub incomplete_coverage: bool,
    /// 符合条件的提交对总数。
    pub eligible_pairs: u64,
    /// 候选提交对总数。
    pub candidate_pairs: u64,
    /// 已评估提交对总数，包含部分评估的提交对。
    pub evaluated_pairs: u64,
    /// 部分评估的提交对数量，是已评估提交对的子集。
    pub partial_pairs: u64,
    /// 未评估的提交对数量。
    pub not_evaluated_pairs: u64,
    /// 按原因划分的未评估提交对数量。
    pub not_evaluated_by_reason: CoverageBreakdown,
    /// 未评估提交对的纳入规则说明。
    pub inclusion: CoverageInclusion,
    /// 候选召回估计。
    pub candidate_recall: CandidateRecall,
    /// 使用的近似索引配置；未使用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub approximate_index: Option<CandidateIndexSpec>,
}
