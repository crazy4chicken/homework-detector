use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::primitives::*;

/// 证据跨度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceSpan {
    #[schema(inline)]
    pub side: EvidenceSide,
    /// 文件标识符。
    pub file_id: Id,
    /// 原始文件内容的 SHA-256 哈希值。
    pub content_sha256: Sha256,
    /// 跨度起始字节偏移。
    pub start_byte: u64,
    /// 跨度结束字节偏移。
    #[schema(minimum = 1)]
    pub end_byte: u64,
    /// 跨度字节长度。
    #[schema(minimum = 1)]
    pub byte_length: u64,
    /// 摘录字节的 SHA-256 哈希值。
    pub excerpt_sha256: Sha256,
    /// 摘录字节长度。
    #[schema(minimum = 1)]
    pub excerpt_length: u64,
    #[schema(inline)]
    pub location_status: LocationStatus,
    /// 起始行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_start: Option<u64>,
    /// 起始列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_start: Option<u64>,
    /// 结束行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_end: Option<u64>,
    /// 结束列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_end: Option<u64>,
    /// 规范化视图标识符。
    pub view_id: Id,
    /// 分块标识符。
    pub chunk_id: Id,
}

/// 证据匹配项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceMatch {
    /// 证据标识符。
    pub evidence_id: Id,
    /// 左侧证据跨度。
    pub left: EvidenceSpan,
    /// 右侧证据跨度。
    pub right: EvidenceSpan,
    /// 匹配强度。
    pub match_strength: Unit,
    #[schema(inline)]
    pub boilerplate_annotation: BoilerplateAnnotation,
    /// 引用的注册表标识符；未引用注册表条目时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cited_registry_id: Option<Id>,
    /// 是否为顶部证据。
    pub is_top_evidence: bool,
}

/// 经服务端校验并授权的证据跨度，附带原始摘录的 base64 字节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifiedEvidenceSpan {
    #[schema(inline)]
    pub side: EvidenceSide,
    /// 文件标识符。
    pub file_id: Id,
    /// 原始文件内容的 SHA-256 哈希值。
    pub content_sha256: Sha256,
    /// 跨度起始字节偏移。
    pub start_byte: u64,
    /// 跨度结束字节偏移。
    #[schema(minimum = 1)]
    pub end_byte: u64,
    /// 跨度字节长度。
    #[schema(minimum = 1)]
    pub byte_length: u64,
    /// 摘录字节的 SHA-256 哈希值。
    pub excerpt_sha256: Sha256,
    /// 摘录字节长度。
    #[schema(minimum = 1)]
    pub excerpt_length: u64,
    #[schema(inline)]
    pub location_status: LocationStatus,
    /// 起始行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_start: Option<u64>,
    /// 起始列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_start: Option<u64>,
    /// 结束行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_end: Option<u64>,
    /// 结束列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_end: Option<u64>,
    /// 规范化视图标识符。
    pub view_id: Id,
    /// 分块标识符。
    pub chunk_id: Id,
    /// 经校验的原始摘录字节的 base64 编码。
    #[schema(min_length = 1)]
    pub excerpt_base64: String,
}

/// 经服务端校验并授权的证据匹配项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifiedEvidenceMatch {
    /// 证据标识符。
    pub evidence_id: Id,
    /// 左侧已验证证据跨度。
    pub left: VerifiedEvidenceSpan,
    /// 右侧已验证证据跨度。
    pub right: VerifiedEvidenceSpan,
    /// 匹配强度。
    pub match_strength: Unit,
    #[schema(inline)]
    pub boilerplate_annotation: BoilerplateAnnotation,
    /// 引用的注册表标识符；未引用注册表条目时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub cited_registry_id: Option<Id>,
    /// 是否为顶部证据。
    pub is_top_evidence: bool,
}
