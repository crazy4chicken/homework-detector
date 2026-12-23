use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::primitives::*;

/// 统一错误响应信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ErrorResponse {
    #[schema(inline)]
    pub error: ErrorDetail,
}

/// 已脱敏的错误详情。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ErrorDetail {
    /// snake_case 错误代码。
    pub code: Code,
    /// 已脱敏的错误消息，最长 512 个字符。
    #[schema(max_length = 512)]
    pub message: String,
    /// 请求标识符。
    pub request_id: Id,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(inline, nullable = false)]
    pub field_errors: Option<Vec<FieldError>>,
    /// 仅检测操作 `500` 与持久化失败运行携带的允许列表诊断信息；其他响应省略。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub diagnostic: Option<ErrorDiagnostic>,
}

/// 字段级错误详情。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldError {
    /// 出错的字段标识符。
    pub field: Id,
    /// snake_case 字段错误代码。
    pub code: Code,
    /// 已脱敏的字段错误消息，最长 256 个字符。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false, max_length = 256)]
    pub message: Option<String>,
}

/// 检测内部失败阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticStage {
    /// 配置阶段。
    Configuration,
    /// 队列阶段。
    Queue,
    /// 持久化阶段。
    Persistence,
    /// 执行阶段。
    Execution,
    /// 原生 Core 或模型执行阶段。
    CoreExecution,
    /// Core 或模型输出校验阶段。
    CoreOutputValidation,
    /// 响应投影阶段。
    ResponseProjection,
    /// 服务器通用阶段。
    Server,
}

impl DiagnosticStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::Queue => "queue",
            Self::Persistence => "persistence",
            Self::Execution => "execution",
            Self::CoreExecution => "core_execution",
            Self::CoreOutputValidation => "core_output_validation",
            Self::ResponseProjection => "response_projection",
            Self::Server => "server",
        }
    }
}

impl FromStr for DiagnosticStage {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "configuration" => Ok(Self::Configuration),
            "queue" => Ok(Self::Queue),
            "persistence" => Ok(Self::Persistence),
            "execution" => Ok(Self::Execution),
            "core_execution" => Ok(Self::CoreExecution),
            "core_output_validation" => Ok(Self::CoreOutputValidation),
            "response_projection" => Ok(Self::ResponseProjection),
            "server" => Ok(Self::Server),
            _ => Err(()),
        }
    }
}

/// 检测内部失败原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCause {
    /// 配置缺失、不可读取或无效。
    InvalidConfiguration,
    /// 存储打开或读取不可用。
    StorageUnavailable,
    /// 数据库损坏或持久化的已接受作业无效。
    StorageCorrupt,
    /// 事务在确认或提交前失败。
    TransactionFailed,
    /// 队列持久化或入队 I/O 在确认前失败。
    QueueIoFailed,
    /// 重启时发现已接受运行仍处于运行中。
    WorkerInterrupted,
    /// 原生 Core 或模型执行失败。
    CoreExecutionFailed,
    /// Core 或模型输出违反 DTO 或证据不变式。
    CoreOutputInvariantFailed,
    /// 响应投影或序列化失败。
    SerializationFailed,
    /// 读取时证据片段校验失败。
    EvidenceVerificationFailed,
    /// 未分类的内部失败。
    UnexpectedFailure,
}

impl DiagnosticCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidConfiguration => "invalid_configuration",
            Self::StorageUnavailable => "storage_unavailable",
            Self::StorageCorrupt => "storage_corrupt",
            Self::TransactionFailed => "transaction_failed",
            Self::QueueIoFailed => "queue_io_failed",
            Self::WorkerInterrupted => "worker_interrupted",
            Self::CoreExecutionFailed => "core_execution_failed",
            Self::CoreOutputInvariantFailed => "core_output_invariant_failed",
            Self::SerializationFailed => "serialization_failed",
            Self::EvidenceVerificationFailed => "evidence_verification_failed",
            Self::UnexpectedFailure => "unexpected_failure",
        }
    }

    const fn stage(self) -> DiagnosticStage {
        match self {
            Self::InvalidConfiguration => DiagnosticStage::Configuration,
            Self::StorageUnavailable
            | Self::StorageCorrupt
            | Self::TransactionFailed => DiagnosticStage::Persistence,
            Self::QueueIoFailed => DiagnosticStage::Queue,
            Self::WorkerInterrupted => DiagnosticStage::Execution,
            Self::CoreExecutionFailed => DiagnosticStage::CoreExecution,
            Self::CoreOutputInvariantFailed => DiagnosticStage::CoreOutputValidation,
            Self::SerializationFailed | Self::EvidenceVerificationFailed => {
                DiagnosticStage::ResponseProjection
            }
            Self::UnexpectedFailure => DiagnosticStage::Server,
        }
    }

    const fn retryable(self) -> bool {
        matches!(
            self,
            Self::StorageUnavailable | Self::TransactionFailed | Self::QueueIoFailed
        )
    }
}

impl FromStr for DiagnosticCause {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "invalid_configuration" => Ok(Self::InvalidConfiguration),
            "storage_unavailable" => Ok(Self::StorageUnavailable),
            "storage_corrupt" => Ok(Self::StorageCorrupt),
            "transaction_failed" => Ok(Self::TransactionFailed),
            "queue_io_failed" => Ok(Self::QueueIoFailed),
            "worker_interrupted" => Ok(Self::WorkerInterrupted),
            "core_execution_failed" => Ok(Self::CoreExecutionFailed),
            "core_output_invariant_failed" => Ok(Self::CoreOutputInvariantFailed),
            "serialization_failed" => Ok(Self::SerializationFailed),
            "evidence_verification_failed" => Ok(Self::EvidenceVerificationFailed),
            "unexpected_failure" => Ok(Self::UnexpectedFailure),
            _ => Err(()),
        }
    }
}

/// Core 或模型输出违反的不变式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticInvariant {
    /// 提交对标识与提交对内容不一致。
    PairIdentity,
    /// 提交对左右侧方向不一致。
    PairOrientation,
    /// 同一提交对重复出现。
    DuplicatePair,
    /// 原始相似度数值无效。
    RawSimilarityInvalid,
    /// 队列相对基线数值无效。
    CohortRelativeInvalid,
    /// 风险评估变体无效。
    RiskVariantInvalid,
    /// 完全解释标记无效。
    FullyExplainedInvalid,
    /// 证据跨度边界无效。
    EvidenceSpanBounds,
    /// 证据跨度无效。
    EvidenceSpanInvalid,
    /// 证据哈希不匹配。
    EvidenceHashMismatch,
    /// 证据长度不匹配。
    EvidenceLengthMismatch,
    /// 证据位置信息无效。
    EvidenceLocationInvalid,
    /// 证据标识不唯一。
    EvidenceUniqueness,
    /// 证据匹配无效。
    EvidenceMatchInvalid,
    /// 覆盖范围账本不一致。
    CoverageMismatch,
    /// 清单摘要无效。
    ManifestSummaryInvalid,
    /// 排除项无效。
    ExclusionInvalid,
    /// 版本信息不完整。
    VersionIncomplete,
    /// 排序无效。
    OrderingInvalid,
    /// 模型输出无效。
    ModelOutputInvalid,
    /// 持久化负载不变式无效。
    PayloadInvariantInvalid,
}

impl DiagnosticInvariant {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PairIdentity => "pair_identity",
            Self::PairOrientation => "pair_orientation",
            Self::DuplicatePair => "duplicate_pair",
            Self::RawSimilarityInvalid => "raw_similarity_invalid",
            Self::CohortRelativeInvalid => "cohort_relative_invalid",
            Self::RiskVariantInvalid => "risk_variant_invalid",
            Self::FullyExplainedInvalid => "fully_explained_invalid",
            Self::EvidenceSpanBounds => "evidence_span_bounds",
            Self::EvidenceSpanInvalid => "evidence_span_invalid",
            Self::EvidenceHashMismatch => "evidence_hash_mismatch",
            Self::EvidenceLengthMismatch => "evidence_length_mismatch",
            Self::EvidenceLocationInvalid => "evidence_location_invalid",
            Self::EvidenceUniqueness => "evidence_uniqueness",
            Self::EvidenceMatchInvalid => "evidence_match_invalid",
            Self::CoverageMismatch => "coverage_mismatch",
            Self::ManifestSummaryInvalid => "manifest_summary_invalid",
            Self::ExclusionInvalid => "exclusion_invalid",
            Self::VersionIncomplete => "version_incomplete",
            Self::OrderingInvalid => "ordering_invalid",
            Self::ModelOutputInvalid => "model_output_invalid",
            Self::PayloadInvariantInvalid => "payload_invariant_invalid",
        }
    }
}

impl FromStr for DiagnosticInvariant {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pair_identity" => Ok(Self::PairIdentity),
            "pair_orientation" => Ok(Self::PairOrientation),
            "duplicate_pair" => Ok(Self::DuplicatePair),
            "raw_similarity_invalid" => Ok(Self::RawSimilarityInvalid),
            "cohort_relative_invalid" => Ok(Self::CohortRelativeInvalid),
            "risk_variant_invalid" => Ok(Self::RiskVariantInvalid),
            "fully_explained_invalid" => Ok(Self::FullyExplainedInvalid),
            "evidence_span_bounds" => Ok(Self::EvidenceSpanBounds),
            "evidence_span_invalid" => Ok(Self::EvidenceSpanInvalid),
            "evidence_hash_mismatch" => Ok(Self::EvidenceHashMismatch),
            "evidence_length_mismatch" => Ok(Self::EvidenceLengthMismatch),
            "evidence_location_invalid" => Ok(Self::EvidenceLocationInvalid),
            "evidence_uniqueness" => Ok(Self::EvidenceUniqueness),
            "evidence_match_invalid" => Ok(Self::EvidenceMatchInvalid),
            "coverage_mismatch" => Ok(Self::CoverageMismatch),
            "manifest_summary_invalid" => Ok(Self::ManifestSummaryInvalid),
            "exclusion_invalid" => Ok(Self::ExclusionInvalid),
            "version_incomplete" => Ok(Self::VersionIncomplete),
            "ordering_invalid" => Ok(Self::OrderingInvalid),
            "model_output_invalid" => Ok(Self::ModelOutputInvalid),
            "payload_invariant_invalid" => Ok(Self::PayloadInvariantInvalid),
            _ => Err(()),
        }
    }
}

/// 已脱敏的检测内部失败诊断信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ErrorDiagnostic {
    /// 允许列表中的失败阶段。
    pub stage: DiagnosticStage,
    /// 允许列表中的失败原因。
    pub cause: DiagnosticCause,
    /// 违反的输出不变式；仅当错误代码为 `core_output_invalid` 时出现。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub invariant: Option<DiagnosticInvariant>,
    /// 仅当失败是暂时性的且未产生已接受或已提交的状态变更时为 true；仅为诊断信息，绝不授权自动重试。
    pub retryable: bool,
    /// 已知时关联的运行标识符。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub run_id: Option<String>,
    /// 已知时关联的提交对标识符。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub pair_id: Option<String>,
}

impl ErrorDiagnostic {
    /// 按精确映射表从失败原因推导阶段与可重试标记。
    pub fn new(
        cause: DiagnosticCause,
        invariant: Option<DiagnosticInvariant>,
        run_id: Option<String>,
        pair_id: Option<String>,
    ) -> Self {
        let invariant = match cause {
            DiagnosticCause::CoreOutputInvariantFailed => invariant,
            _ => None,
        };
        Self {
            stage: cause.stage(),
            cause,
            invariant,
            retryable: cause.retryable(),
            run_id,
            pair_id,
        }
    }

    /// 与诊断对应的脱敏错误代码。
    pub const fn code(&self) -> &'static str {
        match self.cause {
            DiagnosticCause::CoreOutputInvariantFailed => "core_output_invalid",
            _ => "internal_error",
        }
    }
}
