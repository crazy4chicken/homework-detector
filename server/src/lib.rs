use std::path::PathBuf;

use axum::{
    body::Body,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Json, Router,
};
use tower_http::services::ServeDir;
use utoipa::OpenApi;

use crate::dto::{HealthResponse, OpenApiDocument};

pub mod dto;
pub mod foundation;
pub mod identity;
pub mod policy;
pub mod queue;
mod declared;

/// Assemble a fresh OpenAPI 3.1 document from the live declarations and the
/// contract-only declarations.
pub fn openapi() -> utoipa::openapi::OpenApi {
    let mut doc = LiveApi::openapi();
    declared::extend(&mut doc);
    doc
}

/// Serialize a freshly generated OpenAPI 3.1 document as compact JSON.
pub fn openapi_json() -> String {
    openapi()
        .to_json()
        .expect("OpenAPI document must serialize to JSON")
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "作业相似性检测服务",
        version = "0.1.0",
        description = "文本与代码作业相似性检测系统的后端 HTTP 服务接口。"
    ),
    paths(get_health, get_openapi_document),
    components(schemas(HealthResponse, OpenApiDocument))
)]
struct LiveApi;

/// 检查服务健康状态。
///
/// 返回当前服务的健康状态，无需身份验证。
#[utoipa::path(
    get,
    path = "/api/v1/health",
    operation_id = "getHealth",
    responses(
        (status = 200, description = "服务运行正常", body = HealthResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn get_health(method: Method) -> Response {
    if method != Method::GET {
        return method_not_allowed();
    }
    Json(HealthResponse {
        status: "ok".into(),
    })
    .into_response()
}

/// 获取 OpenAPI 3.1 接口契约文档。
///
/// 每次请求都会在内存中重新生成规范的 OpenAPI 3.1 文档并原样返回，无需身份验证。
#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    operation_id = "getOpenApiDocument",
    responses(
        (
            status = 200,
            description = "重新生成的规范 OpenAPI 3.1 文档",
            body = OpenApiDocument,
            content_type = "application/json",
            headers(
                ("Cache-Control", description = "禁止缓存，每次请求均重新生成最新文档。")
            )
        )
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn get_openapi_document(method: Method) -> Response {
    if method != Method::GET {
        return method_not_allowed();
    }
    let body = openapi_json();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .expect("OpenAPI JSON response must be valid")
}

fn method_not_allowed() -> Response {
    let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET"));
    response
}

async fn api_not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Build the live Axum application.
///
/// Only the two live operations are mounted. Unmatched `/api` paths are refused
/// before any optional static WebUI fallback is consulted, and static assets are
/// served only when `--web-dir` is supplied.
pub fn router(web_dir: Option<PathBuf>) -> Router {
    let mut app = Router::new()
        .route("/api/v1/health", any(get_health))
        .route("/api/v1/openapi.json", any(get_openapi_document))
        .route("/api", any(api_not_found))
        .route("/api/", any(api_not_found))
        .route("/api/{*rest}", any(api_not_found));

    if let Some(web_dir) = web_dir {
        let static_assets = ServeDir::new(web_dir).append_index_html_on_directories(true);
        app = app.fallback_service(static_assets);
    }

    app
}
