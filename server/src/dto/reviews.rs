use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::coverage::CoverageLedger;
use super::enums::*;
use super::errors::ErrorResponse;
use super::evidence::VerifiedEvidenceMatch;
use super::inputs::{ExclusionLedger, ManifestSummary};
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
    /// 支撑该结论的证据标识符列表，各项唯一；检测请求中每个值按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`。
    pub supporting_evidence_ids: Vec<Id>,
    /// 标签定义版本，必须等于本地存储的现行权威版本；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`。
    pub definition_version: Id,
}

/// 已记录的提交对审核。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairReview {
    /// 审核记录标识符；响应保留完整输出值，不截断或改写。
    pub review_id: Id,
    /// 运行标识符；响应保留完整输出值，不截断或改写。
    pub run_id: Id,
    /// 提交对标识符；响应保留完整输出值，不截断或改写。
    pub pair_id: Id,
    /// 审核处置结论。
    pub disposition: Disposition,
    /// 非空审核理由，最长 4000 个字符。
    #[schema(min_length = 1, max_length = 4000)]
    pub rationale: String,
    /// 支撑该结论的证据标识符列表，各项唯一。
    pub supporting_evidence_ids: Vec<Id>,
    /// 现行标签定义权威版本；响应保留请求校验后的完整值，不截断或改写。
    pub definition_version: Id,
    /// 认证账号的 user_id 审核者标识符；响应保留完整输出值，不截断或改写。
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
    /// Core 计算且原样复制的提交对标识符；响应保留完整输出值，不因 128 字节输入上限截断或改写。
    pub pair_id: Id,
    /// 左侧提交标识符（Core 规范升序）。
    pub left_submission_id: Id,
    /// 右侧提交标识符。
    pub right_submission_id: Id,
    /// 运行模式。
    pub mode: Mode,
    /// 提交对状态。
    pub status: PairStatus,
    /// 未评估或部分评估的原因代码列表，各项唯一。
    pub reason_codes: Vec<ReasonCode>,
    /// 原始相似度指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub raw_similarity: Option<RawSimilarity>,
    /// 队列相对位置指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cohort_relative: Option<CohortRelative>,
    /// 已校准或未校准风险评估；Core 未产出时为 null。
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
}

/// 提交对详情，包含已验证证据与审核历史。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PairDetail {
    /// Core 计算且原样复制的提交对标识符；响应保留完整输出值，不因 128 字节输入上限截断或改写。
    pub pair_id: Id,
    /// 左侧提交标识符（Core 规范升序）。
    pub left_submission_id: Id,
    /// 右侧提交标识符。
    pub right_submission_id: Id,
    /// 运行模式。
    pub mode: Mode,
    /// 提交对状态。
    pub status: PairStatus,
    /// 未评估或部分评估的原因代码列表，各项唯一。
    pub reason_codes: Vec<ReasonCode>,
    /// 原始相似度指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub raw_similarity: Option<RawSimilarity>,
    /// 队列相对位置指标；未评估时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cohort_relative: Option<CohortRelative>,
    /// 已校准或未校准风险评估；Core 未产出时为 null。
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
    /// 已验证且已授权的证据匹配列表，保持 Core 顺序。
    pub evidence: Vec<VerifiedEvidenceMatch>,
    /// 已记录的审核历史列表，按时间升序。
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
    /// 当前页提交对列表，不含证据、审核或摘录字节。
    pub items: Vec<PairRecord>,
    /// 从 1 开始的页码，原样回显请求值。
    #[schema(minimum = 1)]
    pub page: u64,
    /// 分页大小，取值范围 1 到 200，原样回显请求值。
    #[schema(minimum = 1, maximum = 200)]
    pub limit: u64,
    /// 分页前匹配提交对总数。
    #[schema(minimum = 0)]
    pub total: u64,
    /// 请求的列表视图。
    pub view: View,
    #[schema(inline)]
    pub ordering: PairPageOrdering,
    /// 覆盖范围注意事项列表，每页均提供。
    pub coverage_caveats: Vec<String>,
}

/// 运行详情。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunDetail {
    /// 运行标识符；响应保留完整输出值，不截断或改写。
    pub run_id: Id,
    #[schema(inline)]
    pub state: RunState,
    /// 响应专用清单汇总。
    pub manifest: ManifestSummary,
    /// 覆盖范围账本；运行待处理时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub coverage: Option<CoverageLedger>,
    /// 文件排除账本。
    pub exclusions: ExclusionLedger,
    /// 版本清单。
    pub versions: VersionManifest,
    /// 运行失败详情；运行失败时提供。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ErrorResponse>,
    /// 创建时间。
    pub created_at: Timestamp,
    /// 更新时间。
    pub updated_at: Timestamp,
}
