use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};
use utoipa::openapi::{KnownFormat, RefOr, Schema, SchemaFormat};
use utoipa::{PartialSchema, ToSchema};

const SHA256_PATTERN: &str = "^[0-9a-f]{64}$";
const CODE_PATTERN: &str = "^[a-z][a-z0-9_]*$";
const SAFE_PATH_PATTERN: &str = r"^(?!/)(?!.*(?:^|/)\.\.(?:/|$)).+$";

fn string_schema() -> ObjectBuilder {
    ObjectBuilder::new().schema_type(SchemaType::Type(Type::String))
}

/// 不透明的非空标识符。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(pub String);

/// 小写十六进制 SHA-256 哈希值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sha256(pub String);

/// RFC 3339 日期时间字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(pub String);

/// snake_case 机器可读代码。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Code(pub String);

/// 不含前导斜杠且不含路径穿越段的相对路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SafePath(pub String);

impl PartialSchema for Id {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("不透明的非空标识符。"))
            .min_length(Some(1))
            .into()
    }
}

impl ToSchema for Id {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Id")
    }
}

impl PartialSchema for Sha256 {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("小写十六进制 SHA-256 哈希值。"))
            .pattern(Some(SHA256_PATTERN))
            .into()
    }
}

impl ToSchema for Sha256 {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Sha256")
    }
}

/// [0, 1] 区间内的数值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Unit(pub f64);

impl PartialSchema for Unit {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Number))
            .description(Some("[0, 1] 区间内的数值。"))
            .minimum(Some(0.0))
            .maximum(Some(1.0))
            .into()
    }
}

impl ToSchema for Unit {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Unit")
    }
}

impl PartialSchema for Timestamp {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("RFC 3339 日期时间字符串。"))
            .format(Some(SchemaFormat::KnownFormat(KnownFormat::DateTime)))
            .into()
    }
}

impl ToSchema for Timestamp {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Timestamp")
    }
}

impl PartialSchema for Code {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("snake_case 机器可读代码。"))
            .pattern(Some(CODE_PATTERN))
            .into()
    }
}

impl ToSchema for Code {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Code")
    }
}

impl PartialSchema for SafePath {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("不含前导斜杠且不含路径穿越段的相对路径。"))
            .pattern(Some(SAFE_PATH_PATTERN))
            .into()
    }
}

impl ToSchema for SafePath {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("SafePath")
    }
}

pub type RunId = Id;
pub type PairId = Id;
pub type SubmissionIdFilter = Id;
pub type Cursor = Id;

/// 分页大小限制，取值范围 1 到 200，默认 50。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Limit(pub u16);

impl Default for Limit {
    fn default() -> Self {
        Self(50)
    }
}

impl PartialSchema for Limit {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Integer))
            .description(Some("分页大小限制，取值范围 1 到 200，默认 50。"))
            .minimum(Some(1))
            .maximum(Some(200))
            .default(Some(serde_json::json!(50)))
            .into()
    }
}

impl ToSchema for Limit {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Limit")
    }
}

/// 非空字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NonEmptyString(pub String);

impl PartialSchema for NonEmptyString {
    fn schema() -> RefOr<Schema> {
        string_schema()
            .description(Some("非空字符串。"))
            .min_length(Some(1))
            .into()
    }
}

impl ToSchema for NonEmptyString {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("NonEmptyString")
    }
}

/// 固定为 null 的字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NullValue;

impl Serialize for NullValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit()
    }
}

impl<'de> Deserialize<'de> for NullValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NullVisitor;

        impl<'de> serde::de::Visitor<'de> for NullVisitor {
            type Value = NullValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("null")
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(NullValue)
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(NullValue)
            }
        }

        deserializer.deserialize_unit(NullVisitor)
    }
}

impl PartialSchema for NullValue {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Null))
            .description(Some("固定为 null 的字段。"))
            .into()
    }
}

impl ToSchema for NullValue {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("NullValue")
    }
}

/// 固定为 true 的字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrueValue;

impl PartialSchema for TrueValue {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Boolean))
            .description(Some("固定为 true 的字段。"))
            .enum_values(Some([serde_json::json!(true)]))
            .into()
    }
}

impl ToSchema for TrueValue {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("TrueValue")
    }
}

pub(crate) fn deserialize_required_nullable<'de, D, T>(
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

pub(crate) fn deserialize_optional_non_null<'de, D, T>(
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
