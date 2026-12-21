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

/// 比较范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ComparisonScope {
    /// 参与比较的队列标识符列表。
    #[schema(min_items = 1)]
    pub cohort_ids: Vec<Id>,
    /// 是否声明已获跨队列比较授权；服务端仍以可信记录为准。
    pub cross_cohort_authorized: bool,
}

/// 共享来源注册表范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryScope {
    /// 适用的作业标识符列表。
    #[schema(min_items = 1)]
    pub assignment_ids: Vec<Id>,
    /// 适用的队列标识符列表。
    #[schema(min_items = 1)]
    pub cohort_ids: Vec<Id>,
}

/// 提交文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubmissionFile {
    /// 文件标识符。
    pub file_id: Id,
    /// 文件相对路径。
    pub path: SafePath,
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
    /// 提交标识符。
    pub submission_id: Id,
    /// 匿名化的作者分组键，仅用于分组、划分与审计。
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
    /// 索引配置版本。
    pub version: Id,
    /// 索引参数映射。
    pub parameters: ScalarMap,
}

/// 候选生成策略。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidatePolicy {
    #[schema(inline, min_items = 2)]
    pub signals: Vec<CandidateSignal>,
    /// 候选对预算上限；null 表示不设上限。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub budget_pair_ceiling: Option<u64>,
    /// 阻断策略版本。
    pub blocking_policy_version: Id,
    /// 近似索引配置；null 表示不使用近似索引。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub approximate_index: Option<CandidateIndexSpec>,
}

/// 共享来源条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharedSource {
    /// 共享来源注册表标识符。
    pub registry_id: Id,
    #[schema(inline)]
    pub provenance: SharedSourceProvenance,
    /// 共享来源适用范围。
    pub scope: RegistryScope,
    /// 共享来源文件列表。
    #[schema(min_items = 1)]
    pub files: Vec<SubmissionFile>,
}

/// 允许的协作分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PermittedCollaboration {
    /// 协作分组标识符。
    pub group_id: Id,
    /// 属于该协作分组的提交标识符列表。
    #[schema(min_items = 2)]
    pub submission_ids: Vec<Id>,
}

/// 运行清单。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunManifest {
    /// 清单 schema 版本。
    pub schema_version: Id,
    /// 策略版本。
    pub policy_version: Id,
    /// 运行标识符。
    pub run_id: Id,
    /// 所属队列标识符。
    pub cohort_id: Id,
    /// 所属作业标识符。
    pub assignment_id: Id,
    /// 比较范围。
    pub scope: ComparisonScope,
    /// 运行模式。
    pub mode: Mode,
    /// 候选策略；candidate 模式为对象，exhaustive 模式为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_policy: Option<CandidatePolicy>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(inline, nullable = false)]
    pub languages: Option<Vec<NonEmptyString>>,
    /// 声明的共享来源条目列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub shared_sources: Option<Vec<SharedSource>>,
    /// 声明的允许协作分组列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub permitted_collaboration: Option<Vec<PermittedCollaboration>>,
}

/// 共享来源汇总。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharedSourceSummary {
    /// 共享来源注册表标识符。
    pub registry_id: Id,
    #[schema(inline)]
    pub provenance: SharedSourceProvenance,
    /// 共享来源适用范围。
    pub scope: RegistryScope,
    /// 共享来源文件数量。
    #[schema(minimum = 1)]
    pub file_count: u64,
}

/// 响应专用清单汇总，不包含共享来源文件或原始字节。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifestSummary {
    /// 清单 schema 版本。
    pub schema_version: Id,
    /// 策略版本。
    pub policy_version: Id,
    /// 运行标识符。
    pub run_id: Id,
    /// 所属队列标识符。
    pub cohort_id: Id,
    /// 所属作业标识符。
    pub assignment_id: Id,
    /// 比较范围。
    pub scope: ComparisonScope,
    /// 运行模式。
    pub mode: Mode,
    /// 候选策略；candidate 模式为对象，exhaustive 模式为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub candidate_policy: Option<CandidatePolicy>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(inline, nullable = false)]
    pub languages: Option<Vec<NonEmptyString>>,
    /// 共享来源汇总列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub shared_sources: Option<Vec<SharedSourceSummary>>,
    /// 允许协作分组列表。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_non_null",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub permitted_collaboration: Option<Vec<PermittedCollaboration>>,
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
    /// 运行标识符。
    pub run_id: Id,
    #[schema(inline)]
    pub status: RunAcceptedStatus,
}

/// 排除账本条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionEntry {
    /// 提交标识符。
    pub submission_id: Id,
    /// 被排除的文件标识符；整个提交被排除时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub file_id: Option<Id>,
    /// 被排除的文件路径；整个提交被排除时为 null。
    #[serde(deserialize_with = "deserialize_required_nullable")]
    #[schema(required)]
    pub path: Option<SafePath>,
    /// 排除原因。
    pub reason: ExclusionReason,
    /// 已脱敏的机器可读细节代码。
    pub code: Code,
}

/// 已脱敏的文件排除账本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionLedger {
    /// 排除条目列表。
    pub items: Vec<ExclusionEntry>,
    /// 排除条目总数。
    pub total: u64,
}
