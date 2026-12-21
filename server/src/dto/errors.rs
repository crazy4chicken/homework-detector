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
