use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::inputs::{CandidateIndexSpec, ScalarMap};
use super::primitives::*;

/// 编码器版本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EncoderVersion {
    /// 编码器标识符。
    pub encoder_id: Id,
    /// 模型产物标识符；无产物时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub artifact_id: Option<Id>,
    /// 模型产物 SHA-256 哈希值；无产物时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub artifact_sha256: Option<Sha256>,
    /// 预处理版本。
    pub preprocessing_version: Id,
    /// 池化方式。
    pub pooling: Id,
    /// 编码器版本。
    pub version: Id,
}

/// 分词器版本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenizerVersion {
    /// 分词器标识符。
    pub tokenizer_id: Id,
    /// 分词器修订版本。
    pub revision: Id,
}

/// 规范化视图版本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NormalizationVersion {
    /// 规范化视图标识符。
    pub view_id: Id,
    /// 规范化版本。
    pub version: Id,
}

/// 分块版本信息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChunkingVersion {
    /// 分块版本。
    pub version: Id,
    /// 过滤器版本。
    pub filter_version: Id,
    /// 分块参数映射。
    pub parameters: ScalarMap,
}

/// 校准版本信息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CalibrationVersion {
    /// 校准标识符。
    pub calibration_id: Id,
    /// 校准版本。
    pub version: Id,
    #[schema(inline)]
    pub target: CopyingPositiveTarget,
    /// 参考人群标识符。
    pub reference_population: Id,
    /// 基准发生率；未提供时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub base_rate: Option<Unit>,
}

/// 阈值版本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ThresholdVersion {
    /// 阈值策略标识符。
    pub policy_id: Id,
    /// 阈值策略版本。
    pub version: Id,
}

/// 运行环境信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEnvironment {
    /// 运行环境摘要。
    pub summary: Id,
    /// 是否离线运行。
    pub offline: bool,
    /// 是否已授权外部处理。
    pub external_processing_authorized: bool,
}

/// 版本清单。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionManifest {
    /// 输入快照的 SHA-256 哈希值。
    pub input_snapshot_sha256: Sha256,
    /// 流水线版本。
    pub pipeline_version: Id,
    /// 编码器版本信息。
    pub encoder: EncoderVersion,
    /// 分词器版本信息。
    pub tokenizer: TokenizerVersion,
    /// 规范化视图版本列表。
    #[schema(min_items = 1)]
    pub normalization_versions: Vec<NormalizationVersion>,
    /// 分块版本信息。
    pub chunking_version: ChunkingVersion,
    /// 候选索引配置；未使用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_index: Option<CandidateIndexSpec>,
    /// 校准版本信息。
    pub calibration_version: CalibrationVersion,
    /// 阈值版本信息。
    pub threshold_version: ThresholdVersion,
    /// 配置版本。
    pub config_version: Id,
    /// 随机种子。
    pub random_seed: i64,
    /// 运行环境信息。
    pub runtime_environment: RuntimeEnvironment,
}
