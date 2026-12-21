use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// 运行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// 穷举符合条件的全部提交对。
    Exhaustive,
    /// 通过候选策略筛选提交对。
    Candidate,
}

/// 提交对状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairStatus {
    /// 已完成评估。
    Evaluated,
    /// 部分内容已评估，其余内容因排除项未评估。
    Partial,
    /// 未评估。
    NotEvaluated,
}

/// 提交对列表视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// 全部提交对。
    All,
    /// 审核队列。
    ReviewQueue,
}

/// 审核处置结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// 存在抄袭风险。
    CopyingPositive,
    /// 归因于共享来源，非抄袭。
    SharedSourceNegative,
    /// 属于允许的协作，非抄袭。
    PermittedCollaborationNegative,
    /// 与抄袭无关。
    UnrelatedNegative,
    /// 无法确定。
    Uncertain,
}

/// 未评估原因代码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    /// 被阻断策略排除。
    Blocking,
    /// 超出候选预算。
    Budget,
    /// 内容无效。
    InvalidContent,
    /// 被比较范围排除。
    ExcludedScope,
    /// 媒体类型不受支持。
    UnsupportedMedia,
    /// 其他原因。
    Other,
}

/// 排除原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    /// 内容无效。
    InvalidContent,
    /// 媒体类型不受支持。
    UnsupportedMedia,
    /// 被比较范围排除。
    ExcludedScope,
    /// 其他原因。
    Other,
}

/// 提交文件媒体类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    /// 文本。
    Text,
    /// 代码。
    Code,
    /// 文本与代码混合。
    Mixed,
}

/// 共享来源来源类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SharedSourceProvenance {
    /// 起始文件。
    StarterFile,
    /// 模板。
    Template,
    /// 获得许可的代码片段。
    LicensedSnippet,
    /// 公共库。
    CommonLibrary,
    /// 经批准的既往示例。
    ApprovedPriorExample,
}

/// 候选检索信号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSignal {
    /// 精确哈希匹配。
    ExactHash,
    /// 词法指纹匹配。
    LexicalFingerprint,
    /// 编码器检索匹配。
    EncoderRetrieval,
}

/// 校准目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CopyingPositiveTarget {
    /// 以抄袭阳性为目标。
    CopyingPositive,
}

/// 已校准风险评估状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalibratedStatus {
    /// 已校准。
    Calibrated,
}

/// 未校准风险评估状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UncalibratedStatus {
    /// 未校准。
    Uncalibrated,
}

/// 已完全解释风险评估状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FullyExplainedStatus {
    /// 已完全解释。
    FullyExplained,
}

/// 审核优先级分带。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RiskPriorityBand {
    /// 高。
    High,
    /// 中。
    Medium,
    /// 低。
    Low,
}

/// 已完全解释提交对的优先级分带。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FullyExplainedPriorityBand {
    /// 已完全解释，不提供抄袭风险分带。
    Explained,
}

/// 队列相对基线类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BaselineKind {
    /// 队列经验基线。
    CohortEmpirical,
    /// 合并先验基线。
    PooledPrior,
    /// 模板感知先验基线。
    TemplateAwarePrior,
}

/// 替代解释类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExplanationFlag {
    /// 共享来源。
    SharedSource,
    /// 模板或起始文件。
    TemplateOrStarter,
    /// 公共库。
    CommonLibrary,
    /// 样板代码。
    Boilerplate,
    /// 允许的协作。
    PermittedCollaboration,
    /// 在队列中重复出现。
    RepeatedAcrossCohort,
}

/// 证据跨度所在侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSide {
    /// 左侧提交。
    Left,
    /// 右侧提交。
    Right,
}

/// 位置信息可用状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocationStatus {
    /// 位置信息可用。
    Available,
    /// 位置信息不可用。
    Unavailable,
}

/// 样板或共享来源标注。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoilerplateAnnotation {
    /// 无标注。
    None,
    /// 共享来源。
    SharedSource,
    /// 模板或起始文件。
    TemplateOrStarter,
    /// 公共库。
    CommonLibrary,
    /// 样板代码。
    Boilerplate,
}

/// 提交对审核状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    /// 未审核。
    Unreviewed,
    /// 已审核。
    Reviewed,
}

/// 运行生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// 已接受。
    Accepted,
    /// 运行中。
    Running,
    /// 已完成。
    Completed,
    /// 已失败。
    Failed,
}

/// 运行已接受状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunAcceptedStatus {
    /// 已接受。
    Accepted,
}

/// 提交对排序字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairOrderingBy {
    /// 按校准后的审核优先级排序。
    ReviewPriority,
    /// 按提交对标识排序。
    PairId,
}

/// 提交对排序并列时的决胜字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairOrderingTieBreaker {
    /// 使用提交对标识作为决胜字段。
    PairId,
}

/// 覆盖范围枚举端点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum CoverageInclusionEndpoint {
    /// 提交对列表端点。
    #[serde(rename = "/api/v1/runs/{run_id}/pairs")]
    RunsPairs,
}

/// 覆盖范围枚举查询状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverageEnumerationStatus {
    /// 未评估状态。
    NotEvaluated,
}

/// 候选召回估计状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateRecallStatus {
    /// 不适用。
    NotApplicable,
    /// 已估计。
    Estimated,
    /// 未知。
    Unknown,
}
