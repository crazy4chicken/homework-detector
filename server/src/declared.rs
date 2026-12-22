use utoipa::OpenApi;
use utoipa::openapi::content::Content;
use utoipa::openapi::extensions::{Extensions, ExtensionsBuilder};
use utoipa::openapi::header::HeaderBuilder;
use utoipa::openapi::path::{
    HttpMethod, Operation, OperationBuilder, Parameter, ParameterBuilder, ParameterIn, PathItemBuilder, Paths,
    PathsBuilder,
};
use utoipa::openapi::request_body::RequestBodyBuilder;
use utoipa::openapi::response::{ResponseBuilder, ResponsesBuilder};
use utoipa::openapi::schema::ObjectBuilder;
use utoipa::openapi::security::{
    HttpAuthScheme, HttpBuilder, SecurityRequirement, SecurityScheme,
};
use utoipa::openapi::{Components, Ref, Required, Type};

use crate::dto::*;

/// Registers every schema reachable from the six contract-only operations.
/// Nested schemas are collected recursively by the utoipa `OpenApi` derive.
#[derive(OpenApi)]
#[openapi(components(schemas(
    Id,
    View,
    PairStatus,
    ErrorResponse,
    RunCreateRequest,
    RunAccepted,
    RunDetail,
    CoverageLedger,
    PairPage,
    PairDetail,
    PairReviewRequest,
    PairReview,
    EvidenceMatch,
)))]
struct ContractOnlySchemas;

/// Add the unmounted contract-only operations and their schema/security
/// declarations to the freshly generated live OpenAPI document.
pub(crate) fn extend(doc: &mut utoipa::openapi::OpenApi) {
    doc.paths.merge(contract_paths());
    doc.merge(ContractOnlySchemas::openapi());
    doc.components
        .get_or_insert_with(Components::new)
        .add_security_scheme("bearerAuth", bearer_auth());
}

fn contract_paths() -> Paths {
    PathsBuilder::new()
        .path(
            "/api/v1/runs",
            PathItemBuilder::new()
                .operation(HttpMethod::Post, create_run())
                .build(),
        )
        .path(
            "/api/v1/runs/{run_id}",
            PathItemBuilder::new()
                .operation(HttpMethod::Get, get_run())
                .build(),
        )
        .path(
            "/api/v1/runs/{run_id}/coverage",
            PathItemBuilder::new()
                .operation(HttpMethod::Get, get_run_coverage())
                .build(),
        )
        .path(
            "/api/v1/runs/{run_id}/pairs",
            PathItemBuilder::new()
                .operation(HttpMethod::Get, list_run_pairs())
                .build(),
        )
        .path(
            "/api/v1/runs/{run_id}/pairs/{pair_id}",
            PathItemBuilder::new()
                .operation(HttpMethod::Get, get_run_pair())
                .build(),
        )
        .path(
            "/api/v1/runs/{run_id}/pairs/{pair_id}/reviews",
            PathItemBuilder::new()
                .operation(HttpMethod::Post, create_pair_review())
                .build(),
        )
        .build()
}

fn create_run() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("createRun"))
        .summary(Some("创建异步比对运行"))
        .description(Some(
            "接收运行清单与提交内容以进行异步处理。校验在评分前完成；请求级失败会被直接拒绝，单文件缺陷则记录在已脱敏的排除清单中。",
        ))
        .security(bearer_requirement())
        .request_body(Some(
            RequestBodyBuilder::new()
                .description(Some("待比对的运行清单与提交内容"))
                .required(Some(Required::True))
                .content(
                    "application/json",
                    json_content("RunCreateRequest"),
                )
                .build(),
        ))
        .responses(
            ResponsesBuilder::new()
                .response(
                    "202",
                    ResponseBuilder::new()
                        .description("运行已被接受，将进行异步处理")
                        .header(
                            "Location",
                            HeaderBuilder::new()
                                .schema(ObjectBuilder::new().schema_type(Type::String))
                                .description(Some("已接受运行资源的规范位置"))
                                .build(),
                        )
                        .content("application/json", json_content("RunAccepted"))
                        .build(),
                )
                .response("400", error("JSON 格式错误或请求语法无效"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、群组或比对范围"),
                )
                .response("409", error("清单中 run_id 对应的运行已存在"))
                .response(
                    "422",
                    error("请求级校验失败，已在评分前拒绝"),
                )
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn get_run() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("getRun"))
        .summary(Some("获取异步运行详情"))
        .description(Some(
            "返回运行生命周期状态、已脱敏的清单摘要、覆盖情况、排除清单与版本清单。",
        ))
        .security(bearer_requirement())
        .parameters(Some([run_id_path_param()]))
        .responses(
            ResponsesBuilder::new()
                .response("200", json_response("运行详情", "RunDetail"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、群组或比对范围"),
                )
                .response("404", error("在授权范围内未找到该运行"))
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn get_run_coverage() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("getRunCoverage"))
        .summary(Some("获取运行覆盖情况清单"))
        .description(Some(
            "返回覆盖完整性、配对计数、未评估原因分布、纳入规则与候选召回情况。",
        ))
        .security(bearer_requirement())
        .parameters(Some([run_id_path_param()]))
        .responses(
            ResponsesBuilder::new()
                .response("200", json_response("运行覆盖情况清单", "CoverageLedger"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、群组或比对范围"),
                )
                .response("404", error("在授权范围内未找到该运行"))
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn list_run_pairs() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("listRunPairs"))
        .summary(Some("列出运行中的配对"))
        .description(Some(
            "列出已评估、部分评估与未评估的配对，并提供确定性的审查排序与覆盖情况说明。",
        ))
        .security(bearer_requirement())
        .parameters(Some([
            run_id_path_param(),
            query_param(
                "view",
                "View",
                "默认值为 `all`。`review_queue` 按校准后的审查优先级排序列出已评估与部分评估的配对，并以 `pair_id` 作为并列时的排序依据，不包含 `not_evaluated` 与已有完整解释的配对，同时附带覆盖情况说明。",
            ),
            query_param(
                "status",
                "PairStatus",
                "按配对状态筛选。`status=not_evaluated` 是枚举缺失覆盖情况的授权入口。",
            ),
            query_param(
                "submission_id",
                "Id",
                "筛选出任意一侧包含该提交的配对；不会改变配对标识、排序或左右侧标记。",
            ),
            query_param(
                "cursor",
                "Id",
                "上一页以 `next_cursor` 返回的不透明游标。",
            ),
            limit_param(),
        ]))
        .responses(
            ResponsesBuilder::new()
                .response("200", json_response("配对分页结果", "PairPage"))
                .response("400", error("请求语法错误或查询参数无效"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、群组或比对范围"),
                )
                .response("404", error("在授权范围内未找到该运行"))
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn get_run_pair() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("getRunPair"))
        .summary(Some("获取包含已验证证据的配对详情"))
        .description(Some(
            "返回配对详情，包括经过验证且已授权的证据片段、其他可能解释以及审查历史。",
        ))
        .security(bearer_requirement())
        .parameters(Some([run_id_path_param(), pair_id_path_param()]))
        .responses(
            ResponsesBuilder::new()
                .response("200", json_response("配对详情", "PairDetail"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、配对、群组或比对范围"),
                )
                .response("404", error("在授权范围内未找到该配对"))
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn create_pair_review() -> Operation {
    OperationBuilder::new()
        .operation_id(Some("createPairReview"))
        .summary(Some("记录配对审查处置"))
        .description(Some(
            "在审计轨迹中登记带有理由与支持证据引用的咨询性审查处置。审查操作不会附带任何自动后果，单次审查也不会触发模型即时在线更新。",
        ))
        .security(bearer_requirement())
        .parameters(Some([run_id_path_param(), pair_id_path_param()]))
        .request_body(Some(
            RequestBodyBuilder::new()
                .description(Some("审查处置、理由与支持证据引用"))
                .required(Some(Required::True))
                .content("application/json", json_content("PairReviewRequest"))
                .build(),
        ))
        .responses(
            ResponsesBuilder::new()
                .response(
                    "201",
                    json_response("审查已记录到审计轨迹中", "PairReview"),
                )
                .response("400", error("JSON 格式错误或请求语法无效"))
                .response("401", unauthorized())
                .response(
                    "403",
                    error("令牌无权访问所请求的运行、配对、群组或比对范围"),
                )
                .response("404", error("在授权范围内未找到该配对"))
                .response(
                    "422",
                    error("处置或证据引用无效，已在评分前拒绝"),
                )
                .response("500", error("服务器发生意外故障；错误消息已脱敏"))
                .build(),
        )
        .extensions(Some(contract_only()))
        .build()
}

fn bearer_requirement() -> SecurityRequirement {
    SecurityRequirement::new("bearerAuth", Vec::<String>::new())
}

fn bearer_auth() -> SecurityScheme {
    SecurityScheme::Http(
        HttpBuilder::new()
            .scheme(HttpAuthScheme::Bearer)
            .description(Some("带作用域的不透明 Bearer 令牌"))
            .build(),
    )
}

fn contract_only() -> Extensions {
    ExtensionsBuilder::new()
        .add("x-availability", "contract-only")
        .build()
}

fn json_content(schema: &str) -> Content {
    Content::new(Some(Ref::from_schema_name(schema)))
}

fn json_response(description: &str, schema: &str) -> utoipa::openapi::Response {
    ResponseBuilder::new()
        .description(description)
        .content("application/json", json_content(schema))
        .build()
}

fn error(description: &str) -> utoipa::openapi::Response {
    json_response(description, "ErrorResponse")
}

fn unauthorized() -> utoipa::openapi::Response {
    ResponseBuilder::new()
        .description("未授权：缺少或无效的 Bearer 令牌")
        .header(
            "WWW-Authenticate",
            HeaderBuilder::new()
                .schema(ObjectBuilder::new().schema_type(Type::String))
                .description(Some("Bearer 身份认证质询"))
                .build(),
        )
        .content("application/json", json_content("ErrorResponse"))
        .build()
}

fn run_id_path_param() -> Parameter {
    path_param("run_id", "Id", "不透明的运行标识符。")
}

fn pair_id_path_param() -> Parameter {
    path_param(
        "pair_id",
        "Id",
        "由比对范围与无序提交标识符派生出的不透明确定性标识符。",
    )
}

fn path_param(name: &str, schema: &str, description: &str) -> Parameter {
    ParameterBuilder::new()
        .name(name)
        .parameter_in(ParameterIn::Path)
        .required(Required::True)
        .description(Some(description))
        .schema(Some(Ref::from_schema_name(schema)))
        .build()
}

fn query_param(name: &str, schema: &str, description: &str) -> Parameter {
    ParameterBuilder::new()
        .name(name)
        .parameter_in(ParameterIn::Query)
        .required(Required::False)
        .description(Some(description))
        .schema(Some(Ref::from_schema_name(schema)))
        .build()
}

fn limit_param() -> Parameter {
    ParameterBuilder::new()
        .name("limit")
        .parameter_in(ParameterIn::Query)
        .required(Required::False)
        .description(Some(
            "默认值为 `50`。在 `view=review_queue` 下表示审查员容量。",
        ))
        .schema(Some(
            ObjectBuilder::new()
                .schema_type(Type::Integer)
                .minimum(Some(1))
                .maximum(Some(200))
                .default(Some(serde_json::json!(50))),
        ))
        .build()
}
