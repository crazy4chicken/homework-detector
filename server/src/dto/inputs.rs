use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ObjectBuilder, Schema, SchemaType, Type};
use utoipa::openapi::RefOr;
use utoipa::{PartialSchema, ToSchema};

use super::enums::*;
use super::primitives::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScalarValue {
    Integer(i64),
    Number(f64),
    Boolean(bool),
    String(String),
}

/// 字符串到标量值的开放映射。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct ScalarMap(pub BTreeMap<String, ScalarValue>);

impl PartialSchema for ScalarMap {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("字符串到标量值的开放映射。"))
            .additional_properties(Some(
                ObjectBuilder::new()
                    .description(Some("字符串、数值、整数或布尔值。"))
                    .schema_type(SchemaType::from_iter([
                        Type::String,
                        Type::Number,
                        Type::Integer,
                        Type::Boolean,
                    ])),
            ))
            .into()
    }
}

impl ToSchema for ScalarMap {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("ScalarMap")
    }
}

/// 提交文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubmissionFile {
    /// 文件标识符；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`；响应保留完整输出值。
    pub file_id: Id,
    /// 文件相对路径。
    pub path: SafePath,
    /// 声明的文件媒体类型。
    #[schema(inline)]
    pub media_type: MediaType,
    /// base64 编码的原始文件字节。
    #[schema(min_length = 1)]
    pub content_base64: String,
    /// 原始文件内容的 SHA-256 哈希值。
    pub content_sha256: Sha256,
}

/// 提交输入。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubmissionInput {
    /// 提交标识符；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`。
    pub submission_id: Id,
    /// 不透明的作者分组键，仅用于分组与审计，绝不作为模型特征；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub author_key: Option<Id>,
    /// 该提交包含的文件列表。
    #[schema(min_items = 1)]
    pub files: Vec<SubmissionFile>,
}

/// 候选索引配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidateIndexSpec {
    /// 索引配置版本；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`；响应保留完整输出值。
    pub version: Id,
    /// 记录的索引参数。
    pub parameters: ScalarMap,
}

/// 候选生成策略。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidatePolicy {
    /// 候选检索信号列表；至少两项且唯一。
    #[schema(inline, min_items = 2)]
    pub signals: Vec<CandidateSignal>,
    /// 候选对预算上限；null 表示不设上限。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub budget_pair_ceiling: Option<u64>,
    /// 阻断策略版本；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`；响应保留完整输出值。
    pub blocking_policy_version: Id,
    /// 近似索引配置；null 表示不使用近似索引。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub approximate_index: Option<CandidateIndexSpec>,
}

/// 批次内局部共享来源条目；仅限声明它的运行，不跨运行共享。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharedSource {
    /// 批次内共享来源的注册表标识符；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`；响应保留完整输出值。
    pub registry_id: Id,
    /// 调用方提供的来源类别。
    #[schema(inline)]
    pub provenance: SharedSourceProvenance,
    /// 共享来源文件列表。
    #[schema(min_items = 1)]
    pub files: Vec<SubmissionFile>,
}

/// 运行清单。
///
/// 一个运行即一个比较批次，不包含队列、作业、跨队列或协作审批字段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunManifest {
    /// 不透明的批次/运行标识符；检测请求中按 UTF-8 字节测量，最多 128 字节，超出时返回 `422` `validation_failed`。
    pub run_id: Id,
    /// 运行模式。
    pub mode: Mode,
    /// 候选策略；candidate 模式为对象，exhaustive 模式为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_policy: Option<CandidatePolicy>,
    /// 声明的语言标签列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(inline, nullable = false)]
    pub languages: Option<Vec<NonEmptyString>>,
    /// 调用方提供的批次内参考/模板内容列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub shared_sources: Option<Vec<SharedSource>>,
}

/// 共享来源汇总。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharedSourceSummary {
    /// 批次内共享来源的注册表标识符；响应保留完整输出值，不截断或改写。
    pub registry_id: Id,
    /// 调用方提供的来源类别。
    #[schema(inline)]
    pub provenance: SharedSourceProvenance,
    /// 共享来源文件数量，仅汇总，不含文件或内容字节。
    #[schema(minimum = 1)]
    pub file_count: u64,
}

/// 响应专用清单汇总，不包含共享来源文件或原始字节。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifestSummary {
    /// 服务端可信部署的清单 schema 版本。
    pub schema_version: Id,
    /// 服务端可信部署的策略版本。
    pub policy_version: Id,
    /// 运行标识符；响应保留完整输出值，不截断或改写。
    pub run_id: Id,
    /// 运行模式。
    pub mode: Mode,
    /// 候选策略；candidate 模式为对象，exhaustive 模式为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_policy: Option<CandidatePolicy>,
    /// 声明的语言标签列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(inline, nullable = false)]
    pub languages: Option<Vec<NonEmptyString>>,
    /// 参考/模板摘要列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub shared_sources: Option<Vec<SharedSourceSummary>>,
}

/// 创建运行请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunCreateRequest {
    /// 运行清单。
    pub manifest: RunManifest,
    /// 待比较的提交列表。
    #[schema(min_items = 1)]
    pub submissions: Vec<SubmissionInput>,
}

/// 运行已接受响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAccepted {
    /// 运行标识符；响应保留完整输出值，不截断或改写。
    pub run_id: Id,
    #[schema(inline)]
    pub status: RunAcceptedStatus,
}

/// 排除账本条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionEntry {
    /// 被排除条目的所属类型。
    #[schema(inline)]
    pub owner_kind: ExclusionOwnerKind,
    /// 提交标识符或批次内共享来源注册表标识符；响应保留完整输出值，不截断或改写。
    pub owner_id: Id,
    /// 被排除的文件标识符；整个所属对象被排除时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub file_id: Option<Id>,
    /// 被排除的文件路径；整个所属对象被排除时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub path: Option<SafePath>,
    /// 排除类别。
    pub reason: ExclusionReason,
    /// 机器可读细节代码。
    pub code: Code,
}

/// 文件排除账本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionLedger {
    /// 排除条目列表。
    pub items: Vec<ExclusionEntry>,
    /// 排除条目总数。
    pub total: u64,
}
