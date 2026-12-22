use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::inputs::ScalarMap;
use super::primitives::*;

/// 有效分析上下文来源信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalysisContextProvenance {
    /// 有效分析上下文摘要域标识符。
    pub version: Id,
    /// 有效分析上下文的域分隔框架 SHA-256 哈希值。
    pub sha256: Sha256,
}

/// 已加载产物信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoadedArtifact {
    /// 已加载产物角色。
    #[schema(inline)]
    pub role: LoadedArtifactRole,
    /// 已加载产物标识符。
    pub artifact_id: Id,
    /// 已加载产物 SHA-256 哈希值。
    pub artifact_sha256: Sha256,
    /// 已加载产物版本。
    pub version: Id,
}

/// 回放来源信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplayProvenance {
    /// 有效分析上下文来源信息。
    pub context: AnalysisContextProvenance,
    /// 按规范角色顺序排列的已加载产物列表，可能为空。
    pub artifacts: Vec<LoadedArtifact>,
    /// 回放来源信息自身的域分隔框架 SHA-256 哈希值。
    pub replay_provenance_sha256: Sha256,
    /// 绑定的可选运行环境标识符；未绑定时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub runtime: Option<Id>,
}

/// 版本清单，镜像 Core 的扁平版本字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionManifest {
    /// Core 输入快照内容哈希。
    pub input_snapshot_sha256: Sha256,
    /// 流水线版本。
    pub pipeline_version: Id,
    /// 规范化视图版本列表。
    #[schema(min_items = 1)]
    pub normalization_versions: Vec<Id>,
    /// 分块版本。
    pub chunking_version: Id,
    /// 候选索引版本；不适用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_index_version: Option<Id>,
    /// 候选索引参数映射；允许为空映射。
    pub candidate_index_parameters: ScalarMap,
    /// 编码器产物标识符。
    pub encoder_artifact_id: Id,
    /// 编码器产物 SHA-256 哈希值。
    pub encoder_artifact_sha256: Sha256,
    /// 分词器修订版本。
    pub tokenizer_revision: Id,
    /// 声明的校准版本；缺失时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub calibration_version: Option<Id>,
    /// 阈值策略版本。
    pub threshold_policy_version: Id,
    /// 配置版本。
    pub configuration_version: Id,
    /// 确定性随机种子。
    #[schema(minimum = 0)]
    pub random_seed: u64,
    /// 运行环境版本。
    pub runtime_version: Id,
    /// 交接版本；必须与 Core 交接版本一致。
    pub handoff_version: Id,
    /// 已完成的回放来源信息；待处理运行与交接前失败运行仍为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub replay_provenance: Option<ReplayProvenance>,
}
