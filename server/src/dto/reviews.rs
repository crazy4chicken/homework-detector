use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::coverage::CoverageLedger;
use super::enums::*;
use super::errors::ErrorResponse;
use super::evidence::{EvidenceMatch, VerifiedEvidenceMatch};
use super::inputs::{ComparisonScope, ExclusionLedger, ManifestSummary};
use super::primitives::*;
use super::risk::{AlternativeExplanation, CohortRelative, RawSimilarity, RiskAssessment};
use super::versions::VersionManifest;

/// 创建提交对审核请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairReviewRequest {
    /// 审核处置结论。
    pub disposition: Disposition,
    /// 非空审核理由，最长 4000 个字符。
    #[schema(min_length = 1, max_length = 4000)]
    pub rationale: String,
    /// 支撑该结论的证据标识符列表。
    pub supporting_evidence_ids: Vec<Id>,
    /// 标签定义版本。
    pub definition_version: Id,
}

/// 已记录的提交对审核。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairReview {
    /// 审核记录标识符。
    pub review_id: Id,
    /// 运行标识符。
    pub run_id: Id,
    /// 提交对标识符。
    pub pair_id: Id,
    /// 审核处置结论。
    pub disposition: Disposition,
    /// 非空审核理由，最长 4000 个字符。
    #[schema(min_length = 1, max_length = 4000)]
    pub rationale: String,
    /// 支撑该结论的证据标识符列表。
    pub supporting_evidence_ids: Vec<Id>,
    /// 标签定义版本。
    pub definition_version: Id,
    /// 来自认证 Bearer 令牌的审核者标识符。
    pub reviewer_id: Id,
    /// 审核记录时间。
    pub reviewed_at: Timestamp,
    #[schema(value_type = TrueValue, inline)]
    pub advisory_only: bool,
}

/// 提交对记录，用于列表页，不包含证据详情与审核历史。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairRecord {
    /// 提交对标识符。
    pub pair_id: Id,
    /// 左侧提交标识符。
    pub left_submission_id: Id,
    /// 右侧提交标识符。
    pub right_submission_id: Id,
    /// 比较范围。
    pub scope: ComparisonScope,
    /// 运行模式。
    pub mode: Mode,
    /// 提交对状态。
    pub status: PairStatus,
    /// 未评估或部分评估的原因代码列表。
    pub reason_codes: Vec<ReasonCode>,
    /// 原始相似度指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub raw_similarity: Option<RawSimilarity>,
    /// 队列相对位置指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cohort_relative: Option<CohortRelative>,
    /// 校准风险评估；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub calibrated_risk: Option<RiskAssessment>,
    /// 替代解释列表。
    pub alternative_explanations: Vec<AlternativeExplanation>,
    /// 是否已完全解释。
    pub fully_explained: bool,
    /// 证据数量。
    pub evidence_count: u64,
    #[schema(inline)]
    pub review_status: ReviewStatus,
    /// 版本清单。
    pub versions: VersionManifest,
    /// 证据匹配列表；列表页省略。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub evidence: Option<Vec<EvidenceMatch>>,
    /// 审核历史列表；列表页省略。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub reviews: Option<Vec<PairReview>>,
}

/// 提交对详情，包含已验证证据与审核历史。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairDetail {
    /// 提交对标识符。
    pub pair_id: Id,
    /// 左侧提交标识符。
    pub left_submission_id: Id,
    /// 右侧提交标识符。
    pub right_submission_id: Id,
    /// 比较范围。
    pub scope: ComparisonScope,
    /// 运行模式。
    pub mode: Mode,
    /// 提交对状态。
    pub status: PairStatus,
    /// 未评估或部分评估的原因代码列表。
    pub reason_codes: Vec<ReasonCode>,
    /// 原始相似度指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub raw_similarity: Option<RawSimilarity>,
    /// 队列相对位置指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cohort_relative: Option<CohortRelative>,
    /// 校准风险评估；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub calibrated_risk: Option<RiskAssessment>,
    /// 替代解释列表。
    pub alternative_explanations: Vec<AlternativeExplanation>,
    /// 是否已完全解释。
    pub fully_explained: bool,
    /// 证据数量。
    pub evidence_count: u64,
    #[schema(inline)]
    pub review_status: ReviewStatus,
    /// 版本清单。
    pub versions: VersionManifest,
    /// 已验证证据匹配列表。
    pub evidence: Vec<VerifiedEvidenceMatch>,
    /// 审核历史列表。
    pub reviews: Vec<PairReview>,
}

/// 提交对列表排序说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairPageOrdering {
    #[schema(inline)]
    pub by: PairOrderingBy,
    #[schema(inline)]
    pub tie_breaker: PairOrderingTieBreaker,
}

/// 分页的提交对列表。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairPage {
    /// 当前页提交对列表。
    pub items: Vec<PairRecord>,
    /// 下一页游标；无下一页时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub next_cursor: Option<Id>,
    /// 分页大小，取值范围 1 到 200。
    #[schema(minimum = 1, maximum = 200)]
    pub page_size: u64,
    /// 列表视图。
    pub view: View,
    #[schema(inline)]
    pub ordering: PairPageOrdering,
    /// 覆盖范围注意事项列表。
    pub coverage_caveats: Vec<String>,
}

/// 运行详情。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunDetail {
    /// 运行标识符。
    pub run_id: Id,
    #[schema(inline)]
    pub state: RunState,
    /// 响应专用清单汇总。
    pub manifest: ManifestSummary,
    /// 覆盖范围账本；运行尚未完成时可能为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub coverage: Option<CoverageLedger>,
    /// 已脱敏的文件排除账本。
    pub exclusions: ExclusionLedger,
    /// 版本清单。
    pub versions: VersionManifest,
    /// 运行失败详情；成功或未失败时为 null。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ErrorResponse>,
    /// 创建时间。
    pub created_at: Timestamp,
    /// 更新时间。
    pub updated_at: Timestamp,
}
