use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::enums::*;
use super::primitives::*;

/// 证据跨度元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceSpan {
    /// 证据跨度所在侧。
    #[schema(inline)]
    pub side: EvidenceSide,
    /// 证据跨度来源。
    #[schema(inline)]
    pub provenance: EvidenceProvenance,
    /// 文件标识符；响应保留完整输出值，不截断或改写。
    pub file_id: Id,
    /// 不可变原始文件字节的 SHA-256 哈希值（保留提交值）。
    pub content_sha256: Sha256,
    /// 零基包含性起始字节偏移。
    pub start_byte: u64,
    /// 零基排他性结束字节偏移。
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
    /// 行列位置信息是否可用。
    #[schema(inline)]
    pub location_status: LocationStatus,
    /// 一基起始行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_start: Option<u64>,
    /// 一基起始列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_start: Option<u64>,
    /// 一基结束行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_end: Option<u64>,
    /// 一基结束列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_end: Option<u64>,
    /// 规范化视图标识符；响应保留完整输出值，不截断或改写。
    pub view_id: Id,
    /// Core 分块标识符；provenance 为 chunk 时非空，exact_file 时为 null，响应保留完整输出值。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub chunk_id: Option<Id>,
}

/// 证据标注，完整映射 Core 证据标注。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceAnnotation {
    /// 证据标注类型。
    #[schema(inline)]
    pub kind: EvidenceAnnotationKind,
    /// 共享来源注册表标识符；仅当 kind 为 shared_source 时出现，响应保留完整输出值。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub registry_id: Option<Id>,
    /// 允许协作分组标识符；仅当 kind 为 permitted_collaboration 时出现，响应保留完整输出值。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub collaboration_id: Option<Id>,
}

/// 证据匹配项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceMatch {
    /// Core 计算且唯一于该提交对的证据标识符，原样复制；响应保留完整输出值，不因 128 字节输入上限截断或改写。
    pub evidence_id: Id,
    /// 左侧原始证据跨度。
    pub left: EvidenceSpan,
    /// 右侧原始证据跨度。
    pub right: EvidenceSpan,
    /// Core 规范顺序的证据标注列表，可为空。
    pub annotations: Vec<EvidenceAnnotation>,
}

/// 经服务端校验并授权的证据跨度，附带原始摘录的 base64 字节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifiedEvidenceSpan {
    /// 证据跨度所在侧。
    #[schema(inline)]
    pub side: EvidenceSide,
    /// 证据跨度来源。
    #[schema(inline)]
    pub provenance: EvidenceProvenance,
    /// 文件标识符；响应保留完整输出值，不截断或改写。
    pub file_id: Id,
    /// 不可变原始文件字节的 SHA-256 哈希值（保留提交值）。
    pub content_sha256: Sha256,
    /// 零基包含性起始字节偏移。
    pub start_byte: u64,
    /// 零基排他性结束字节偏移。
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
    /// 行列位置信息是否可用。
    #[schema(inline)]
    pub location_status: LocationStatus,
    /// 一基起始行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_start: Option<u64>,
    /// 一基起始列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_start: Option<u64>,
    /// 一基结束行号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub line_end: Option<u64>,
    /// 一基结束列号；位置不可用时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required, minimum = 1)]
    pub column_end: Option<u64>,
    /// 规范化视图标识符；响应保留完整输出值，不截断或改写。
    pub view_id: Id,
    /// Core 分块标识符；provenance 为 chunk 时非空，exact_file 时为 null，响应保留完整输出值。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub chunk_id: Option<Id>,
    /// 经校验的原始摘录字节的 base64 编码。
    #[schema(min_length = 1)]
    pub excerpt_base64: String,
}

/// 经服务端校验并授权的证据匹配项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifiedEvidenceMatch {
    /// Core 计算且唯一于该提交对的证据标识符，原样复制；响应保留完整输出值，不因 128 字节输入上限截断或改写。
    pub evidence_id: Id,
    /// 左侧已验证证据跨度。
    pub left: VerifiedEvidenceSpan,
    /// 右侧已验证证据跨度。
    pub right: VerifiedEvidenceSpan,
    /// Core 规范顺序的证据标注列表，可为空。
    pub annotations: Vec<EvidenceAnnotation>,
}
