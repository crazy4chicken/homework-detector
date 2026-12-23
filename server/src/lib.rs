use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Json, Router,
};
use utoipa::OpenApi;

use crate::dto::{
    ChangePasswordRequest, DiagnosticCause, DiagnosticInvariant, DiagnosticStage, ErrorDiagnostic,
    ErrorResponse, HealthResponse, LoginRequest, LoginResponse, OpenApiDocument,
    ResetPasswordRequest, Role, User, UserCreateRequest, UserListResponse, UserUpdateRequest,
};

pub mod accounts_api;
pub mod dto;
pub mod foundation;
pub mod identity;
pub mod mapping;
pub mod policy;
pub mod queue;
pub mod results;
pub mod reviews;
pub mod runs;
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
        version = "0.3.0",
        description = "文本与代码作业相似性检测系统的后端 HTTP 服务接口，定义健康检查、接口契约、账号管理与检测工作流接口。"
    ),
    paths(
        get_health,
        get_openapi_document,
        accounts_api::login,
        accounts_api::logout,
        accounts_api::get_current_user,
        accounts_api::change_password,
        accounts_api::create_user,
        accounts_api::list_users,
        accounts_api::get_user,
        accounts_api::update_user,
        accounts_api::delete_user,
        accounts_api::reset_password
    ),
    components(schemas(
        HealthResponse,
        OpenApiDocument,
        User,
        Role,
        LoginRequest,
        LoginResponse,
        ChangePasswordRequest,
        UserCreateRequest,
        UserUpdateRequest,
        UserListResponse,
        ResetPasswordRequest,
        ErrorResponse,
        ErrorDiagnostic,
        DiagnosticStage,
        DiagnosticCause,
        DiagnosticInvariant
    ))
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
/// Mounts the two public live operations and the ten live account operations.
/// Unmatched `/api` paths, including the unmounted detection operations, are
/// refused before any optional static WebUI fallback is consulted, and static
/// assets are served only when `--web-dir` is supplied.
pub fn router(web_dir: Option<PathBuf>, store: foundation::Store) -> Router {
    let state = accounts_api::AppState::new(store, web_dir);
    Router::new()
        .route("/api/v1/health", any(get_health))
        .route("/api/v1/openapi.json", any(get_openapi_document))
        .route("/api/v1/auth/login", any(accounts_api::route_login))
        .route("/api/v1/auth/logout", any(accounts_api::route_logout))
        .route("/api/v1/auth/me", any(accounts_api::route_current_user))
        .route("/api/v1/auth/password", any(accounts_api::route_change_password))
        .route("/api/v1/users", any(accounts_api::route_users))
        .route("/api/v1/users/{user_id}", any(accounts_api::route_user))
        .route(
            "/api/v1/users/{user_id}/reset-password",
            any(accounts_api::route_reset_password),
        )
        .route("/api", any(api_not_found))
        .route("/api/", any(api_not_found))
        .route("/api/{*rest}", any(api_not_found))
        .fallback(serve_static)
        .with_state(state)
}

struct StaticAsset {
    bytes: Vec<u8>,
    content_type: &'static str,
}

async fn serve_static(
    State(state): State<accounts_api::AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(root) = state.web_dir().map(|path| path.to_path_buf()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let raw_path = request.uri().path().to_owned();
    let is_head = method == Method::HEAD;
    match tokio::task::spawn_blocking(move || read_static_asset(&root, &raw_path)).await {
        Ok(Some(asset)) => {
            let content_type = asset.content_type;
            let body = if is_head {
                Body::empty()
            } else {
                Body::from(asset.bytes)
            };
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type)
                .header("x-content-type-options", "nosniff")
                .body(body)
                .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return None;
                }
                let high = hex_value(bytes[index + 1])?;
                let low = hex_value(bytes[index + 2])?;
                let byte = (high << 4) | low;
                if byte == 0 {
                    return None;
                }
                decoded.push(byte);
                index += 3;
            }
            byte => {
                if byte == 0 {
                    return None;
                }
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

fn static_segments(decoded: &str) -> Option<Vec<String>> {
    if !decoded.starts_with('/') {
        return None;
    }
    if decoded == "/" {
        return Some(vec!["index.html".to_owned()]);
    }
    let rest = &decoded[1..];
    let (rest, directory_request) = match rest.strip_suffix('/') {
        Some(stripped) => (stripped, true),
        None => (rest, false),
    };
    if rest.is_empty() {
        return None;
    }
    let mut segments = Vec::new();
    for segment in rest.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\\')
            || segment.contains('\0')
        {
            return None;
        }
        segments.push(segment.to_owned());
    }
    if segments
        .first()
        .is_some_and(|segment| segment.eq_ignore_ascii_case("api"))
    {
        return None;
    }
    if directory_request {
        segments.push("index.html".to_owned());
    }
    Some(segments)
}

fn is_protected_static_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains(".bootstrap")
        || lower.starts_with(".homework-server-")
        || lower.ends_with("-wal")
        || lower.ends_with("-shm")
        || lower.ends_with("-journal")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite3")
        || lower.ends_with(".db")
}

fn is_sqlite_content(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"SQLite format 3\0") {
        return true;
    }
    if bytes.len() >= 4 {
        let magic = (bytes[0], bytes[1], bytes[2], bytes[3]);
        let known_magic = matches!(
            magic,
            (0x37, 0x7f, 0x06, 0x82)
                | (0x37, 0x7f, 0x06, 0x83)
                | (0x82, 0x06, 0x7f, 0x37)
                | (0x83, 0x06, 0x7f, 0x37)
        );
        if known_magic {
            if bytes.len() < 8 {
                return true;
            }
            let version = (bytes[4], bytes[5], bytes[6], bytes[7]);
            if matches!(
                version,
                (0x00, 0x2d, 0xe2, 0x18) | (0x18, 0xe2, 0x2d, 0x00)
            ) {
                return true;
            }
        }
    }
    false
}

fn content_type_for(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, extension)| extension);
    match extension {
        Some("html") | Some("htm") => "text/html",
        Some("css") => "text/css",
        Some("js") | Some("mjs") => "text/javascript",
        Some("json") | Some("map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    }
}

#[cfg(unix)]
fn metadata_identity(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn metadata_identity(_metadata: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

#[cfg(unix)]
fn link_count(metadata: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink()
}

#[cfg(not(unix))]
fn link_count(_metadata: &fs::Metadata) -> u64 {
    1
}

fn read_static_asset(root: &Path, raw_path: &str) -> Option<StaticAsset> {
    let decoded = percent_decode_path(raw_path)?;
    let segments = static_segments(&decoded)?;
    if segments.is_empty() {
        return None;
    }
    let root_meta = fs::symlink_metadata(root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }
    let root_identity = metadata_identity(&root_meta);
    let mut directories = vec![(root.to_path_buf(), root_identity)];
    let mut current = root.to_path_buf();
    let last = segments.len() - 1;
    for (index, segment) in segments.iter().enumerate() {
        if is_protected_static_name(segment) {
            return None;
        }
        current.push(segment.as_str());
        let meta = fs::symlink_metadata(&current).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if index < last {
            if !meta.is_dir() {
                return None;
            }
            directories.push((current.clone(), metadata_identity(&meta)));
        } else {
            if !meta.is_file() || link_count(&meta) != 1 {
                return None;
            }
            let mut file = fs::File::open(&current).ok()?;
            let opened = file.metadata().ok()?;
            if !opened.is_file() || link_count(&opened) != 1 {
                return None;
            }
            let opened_identity = metadata_identity(&opened);
            if opened_identity != metadata_identity(&meta) {
                return None;
            }
            for (directory, expected) in &directories {
                let directory_meta = fs::symlink_metadata(directory).ok()?;
                if directory_meta.file_type().is_symlink()
                    || !directory_meta.is_dir()
                    || metadata_identity(&directory_meta) != *expected
                {
                    return None;
                }
            }
            let final_meta = fs::symlink_metadata(&current).ok()?;
            if final_meta.file_type().is_symlink()
                || !final_meta.is_file()
                || link_count(&final_meta) != 1
                || metadata_identity(&final_meta) != opened_identity
            {
                return None;
            }
            let mut prefix = [0u8; 16];
            let mut filled = 0;
            while filled < prefix.len() {
                let read = file.read(&mut prefix[filled..]).ok()?;
                if read == 0 {
                    break;
                }
                filled += read;
            }
            if is_sqlite_content(&prefix[..filled]) {
                return None;
            }
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&prefix[..filled]);
            file.read_to_end(&mut bytes).ok()?;
            return Some(StaticAsset {
                bytes,
                content_type: content_type_for(segment.as_str()),
            });
        }
    }
    None
}
