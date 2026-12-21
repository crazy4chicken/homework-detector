use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::openapi::schema::{AdditionalProperties, ObjectBuilder, Schema, SchemaType, Type};
use utoipa::openapi::RefOr;
use utoipa::{PartialSchema, ToSchema};

/// 服务健康状态响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthResponse {
    pub status: String,
}

impl PartialSchema for HealthResponse {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("服务健康状态响应。"))
            .additional_properties(Some(AdditionalProperties::<Schema>::FreeForm(false)))
            .required("status")
            .property(
                "status",
                ObjectBuilder::new()
                    .schema_type(SchemaType::Type(Type::String))
                    .description(Some("健康状态，固定为 `ok`。"))
                    .enum_values(Some(vec![serde_json::json!("ok")])),
            )
            .into()
    }
}

impl ToSchema for HealthResponse {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("HealthResponse")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenApiInfo {
    pub title: String,
    pub version: String,
    #[serde(flatten)]
    pub additional_properties: BTreeMap<String, Value>,
}

/// OpenAPI 3.1 文档。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenApiDocument {
    pub openapi: String,
    pub info: OpenApiInfo,
    pub paths: BTreeMap<String, Value>,
    #[serde(flatten)]
    pub additional_properties: BTreeMap<String, Value>,
}

impl PartialSchema for OpenApiDocument {
    fn schema() -> RefOr<Schema> {
        let string_schema = || {
            ObjectBuilder::new().schema_type(SchemaType::Type(Type::String))
        };

        let info_schema = ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("API 元信息。"))
            .required("title")
            .required("version")
            .property(
                "title",
                string_schema().description(Some("API 标题。")),
            )
            .property(
                "version",
                string_schema().description(Some("API 版本。")),
            )
            .additional_properties(Some(AdditionalProperties::<Schema>::FreeForm(true)));

        let path_item_schema = ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("路径项对象。"))
            .additional_properties(Some(AdditionalProperties::<Schema>::FreeForm(true)));

        let paths_schema = ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("按路径组织的路径项映射。"))
            .additional_properties(Some(path_item_schema));

        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::Object))
            .description(Some("OpenAPI 3.1 文档。"))
            .required("openapi")
            .required("info")
            .required("paths")
            .property(
                "openapi",
                string_schema()
                    .description(Some("OpenAPI 语义版本。"))
                    .pattern(Some("^3\\.1\\.[0-9]+$")),
            )
            .property("info", info_schema)
            .property("paths", paths_schema)
            .additional_properties(Some(AdditionalProperties::<Schema>::FreeForm(true)))
            .into()
    }
}

impl ToSchema for OpenApiDocument {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("OpenApiDocument")
    }
}
