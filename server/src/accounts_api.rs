use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{FromRequestParts, Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{
    de::{self, Deserialize, Deserializer, MapAccess, Visitor},
    Serialize,
};
use crate::{
    dto::{
        ChangePasswordRequest, Code, ErrorDetail, ErrorResponse, Id, LoginRequest, LoginResponse,
        ResetPasswordRequest, Role, User, UserCreateRequest, UserListResponse, UserUpdateRequest,
    },
    foundation::{Error, Store},
    identity::Actor,
    policy::MAX_REQUEST_BODY_BYTES,
};

/// Shared router state holding the single local Store behind a process-local
/// mutex. Every database or password-hashing operation runs inside
/// `spawn_blocking` while holding this guard, so work is serialized and no
/// guard is ever held across an await.
#[derive(Clone)]
pub(crate) struct AppState {
    store: Arc<Mutex<Store>>,
    web_dir: Option<Arc<PathBuf>>,
}

impl AppState {
    pub(crate) fn new(store: Store, web_dir: Option<PathBuf>) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            web_dir: web_dir.map(Arc::new),
        }
    }

    pub(crate) fn web_dir(&self) -> Option<&Path> {
        self.web_dir.as_deref().map(|path| path.as_path())
    }
}

struct Failure {
    status: StatusCode,
    code: &'static str,
}

impl Failure {
    fn new(status: StatusCode, code: &'static str) -> Self {
        Self { status, code }
    }

    fn malformed() -> Self {
        Self::new(StatusCode::BAD_REQUEST, "malformed_request")
    }

    fn validation() -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "validation_failed")
    }

    fn request_too_large() -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large")
    }

    fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
    }

    fn from_error(error: Error) -> Self {
        match error {
            Error::InvalidInput => Self::validation(),
            Error::Storage | Error::InternalError => Self::internal(),
            Error::CoreOutputInvalid => {
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "core_output_invalid")
            }
            Error::Detection(_) => Self::internal(),
            Error::Denied(rejection) => {
                let status = StatusCode::from_u16(rejection.status())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                Self::new(status, rejection.code())
            }
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::from_error(error)
    }
}

fn message_for(code: &str) -> &'static str {
    match code {
        "malformed_request" => "请求格式无效。",
        "unauthenticated" => "身份认证失败或会话无效。",
        "insufficient_role" => "当前账号无权执行此操作。",
        "not_found" => "未找到目标账号。",
        "username_taken" => "该用户名已存在。",
        "last_admin" => "不能移除、降级或禁用最后一个已启用的管理员。",
        "validation_failed" => "请求参数校验失败。",
        "request_too_large" => "请求体超过大小限制。",
        "core_output_invalid" => "服务器内部结果校验失败。",
        _ => "服务器发生内部错误。",
    }
}

fn new_request_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        let mut out = String::with_capacity(32);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        return out;
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("req-{nanos:x}-{sequence:x}")
}

fn error_response(failure: Failure, request_id: &str) -> Response {
    let body = ErrorResponse {
        error: ErrorDetail {
            code: Code(failure.code.to_owned()),
            message: message_for(failure.code).to_owned(),
            request_id: Id(request_id.to_owned()),
            field_errors: None,
            diagnostic: None,
        },
    };
    let mut response = (failure.status, Json(body)).into_response();
    if failure.status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

fn json_result<T: Serialize>(
    status: StatusCode,
    result: Result<T, Failure>,
    request_id: &str,
) -> Response {
    match result {
        Ok(value) => (status, Json(value)).into_response(),
        Err(failure) => error_response(failure, request_id),
    }
}

fn no_content_result(result: Result<(), Failure>, request_id: &str) -> Response {
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(failure) => error_response(failure, request_id),
    }
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    response
}

fn bearer_token(headers: &HeaderMap) -> String {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return String::new();
    };
    if values.next().is_some() {
        return String::new();
    }
    let Ok(text) = value.to_str() else {
        return String::new();
    };
    let mut parts = text.split(' ');
    let Some(scheme) = parts.next() else {
        return String::new();
    };
    let Some(token) = parts.next() else {
        return String::new();
    };
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") {
        return String::new();
    }
    token.to_owned()
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let Some(value) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(text) = value.to_str() else {
        return false;
    };
    let media_type = text.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/json")
}

async fn read_limited_body(body: Body) -> Result<Bytes, ()> {
    match to_bytes(body, MAX_REQUEST_BODY_BYTES + 1).await {
        Ok(bytes) if bytes.len() <= MAX_REQUEST_BODY_BYTES => Ok(bytes),
        _ => Err(()),
    }
}

async fn run_blocking<T, F>(state: AppState, task: F) -> Result<T, Failure>
where
    T: Send + 'static,
    F: FnOnce(&mut Store) -> Result<T, Failure> + Send + 'static,
{
    let store = state.store;
    match tokio::task::spawn_blocking(move || {
        let mut guard = match store.lock() {
            Ok(guard) => guard,
            Err(_) => return Err(Failure::internal()),
        };
        task(&mut guard)
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Err(Failure::internal()),
    }
}

fn is_json_object(body: &[u8]) -> bool {
    body.iter()
        .find(|byte| !matches!(**byte, b' ' | b'\t' | b'\n' | b'\r'))
        .is_some_and(|byte| *byte == b'{')
}

fn parse_role_text(text: &str) -> Option<Role> {
    match text {
        "admin" => Some(Role::Admin),
        "member" => Some(Role::Member),
        _ => None,
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(
    content_type_ok: bool,
    body: &[u8],
) -> Result<T, Failure> {
    if !content_type_ok || !is_json_object(body) {
        return Err(Failure::malformed());
    }
    serde_json::from_slice(body).map_err(|_| Failure::malformed())
}

/// Presence-aware update input used only to distinguish an explicit JSON null
/// (422 value-domain failure) from shape errors (400) before target lookup.
struct UpdateWire {
    role: Option<Option<Role>>,
    enabled: Option<Option<bool>>,
}

impl<'de> Deserialize<'de> for UpdateWire {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UpdateVisitor;

        impl<'de> Visitor<'de> for UpdateVisitor {
            type Value = UpdateWire;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account update object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UpdateWire, A::Error> {
                let mut role: Option<Option<Role>> = None;
                let mut enabled: Option<Option<bool>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "role" => {
                            if role.is_some() {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            let value = map.next_value::<Option<String>>()?;
                            role = Some(match value {
                                None => None,
                                Some(text) => match parse_role_text(&text) {
                                    Some(role) => Some(role),
                                    None => return Err(de::Error::custom("invalid role")),
                                },
                            });
                        }
                        "enabled" => {
                            if enabled.is_some() {
                                return Err(de::Error::duplicate_field("enabled"));
                            }
                            enabled = Some(map.next_value::<Option<bool>>()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                key.as_str(),
                                &["role", "enabled"],
                            ));
                        }
                    }
                }
                Ok(UpdateWire { role, enabled })
            }
        }

        deserializer.deserialize_map(UpdateVisitor)
    }
}

enum UpdateFields {
    Valid(UserUpdateRequest),
    Invalid,
}

fn parse_update(content_type_ok: bool, body: &[u8]) -> Result<UpdateFields, Failure> {
    if !content_type_ok || !is_json_object(body) {
        return Err(Failure::malformed());
    }
    let wire: UpdateWire = serde_json::from_slice(body).map_err(|_| Failure::malformed())?;
    let role_null = wire.role.as_ref().is_some_and(|value| value.is_none());
    let enabled_null = wire.enabled.as_ref().is_some_and(|value| value.is_none());
    let role = wire.role.flatten();
    let enabled = wire.enabled.flatten();
    if role_null || enabled_null || (role.is_none() && enabled.is_none()) {
        return Ok(UpdateFields::Invalid);
    }
    Ok(UpdateFields::Valid(UserUpdateRequest { role, enabled }))
}

struct CreateWire {
    username: String,
    password: String,
    role: Role,
}

impl<'de> Deserialize<'de> for CreateWire {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CreateVisitor;

        impl<'de> Visitor<'de> for CreateVisitor {
            type Value = CreateWire;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account create object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CreateWire, A::Error> {
                let mut username: Option<String> = None;
                let mut password: Option<String> = None;
                let mut role: Option<Role> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "username" => {
                            if username.is_some() {
                                return Err(de::Error::duplicate_field("username"));
                            }
                            username = Some(map.next_value::<String>()?);
                        }
                        "password" => {
                            if password.is_some() {
                                return Err(de::Error::duplicate_field("password"));
                            }
                            password = Some(map.next_value::<String>()?);
                        }
                        "role" => {
                            if role.is_some() {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            let text = map.next_value::<String>()?;
                            role = Some(match parse_role_text(&text) {
                                Some(role) => role,
                                None => return Err(de::Error::custom("invalid role")),
                            });
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                key.as_str(),
                                &["username", "password", "role"],
                            ));
                        }
                    }
                }
                Ok(CreateWire {
                    username: username
                        .ok_or_else(|| de::Error::missing_field("username"))?,
                    password: password
                        .ok_or_else(|| de::Error::missing_field("password"))?,
                    role: role.ok_or_else(|| de::Error::missing_field("role"))?,
                })
            }
        }

        deserializer.deserialize_map(CreateVisitor)
    }
}

fn parse_create(content_type_ok: bool, body: &[u8]) -> Result<UserCreateRequest, Failure> {
    if !content_type_ok || !is_json_object(body) {
        return Err(Failure::malformed());
    }
    let wire: CreateWire = serde_json::from_slice(body).map_err(|_| Failure::malformed())?;
    Ok(UserCreateRequest {
        username: wire.username,
        password: wire.password,
        role: wire.role,
    })
}

/// 登录账号。
///
/// 校验用户名与密码并创建新的不透明 Bearer 会话；登录不会使该账号的其他会话失效。
#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    operation_id = "login",
    summary = "账号登录并创建会话",
    description = "校验用户名与密码，成功后创建新的不透明 Bearer 会话，并返回访问令牌、有效期与账号信息。登录不会使该账号的其他会话失效。",
    request_body(content = LoginRequest, description = "用户名与密码", content_type = "application/json"),
    responses(
        (status = 200, description = "登录成功，返回访问令牌、有效期与账号信息", body = LoginResponse, content_type = "application/json"),
        (status = 400, description = "请求体不符合 JSON 格式或对象结构要求", body = ErrorResponse, content_type = "application/json"),
        (
            status = 401,
            description = "用户名或密码无效，或账号不可用",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 413, description = "请求体超过服务器大小限制", body = ErrorResponse, content_type = "application/json"),
        (status = 422, description = "用户名或密码不符合格式要求", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn login(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let content_type_ok = is_json_content_type(request.headers());
    let body = match read_limited_body(request.into_body()).await {
        Ok(body) => body,
        Err(()) => return error_response(Failure::request_too_large(), &request_id),
    };
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let request: LoginRequest = parse_json(content_type_ok, &body)?;
        Ok(store.login_audited(request, &op_request_id)?)
    })
    .await;
    json_result(StatusCode::OK, result, &request_id)
}

/// 退出当前会话。
///
/// 使当前请求使用的 Bearer 会话立即失效；同一账号的其他会话保持有效。
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    operation_id = "logout",
    summary = "退出当前会话",
    description = "使当前请求使用的 Bearer 会话立即失效；同一账号的其他会话保持有效。",
    security(("bearerAuth" = [])),
    responses(
        (status = 204, description = "会话已失效，无响应体"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn logout(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        store.logout_audited(&token, &op_request_id)?;
        Ok(())
    })
    .await;
    no_content_result(result, &request_id)
}

/// 获取当前登录账号。
///
/// 返回当前有效会话对应的账号安全字段。
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    operation_id = "getCurrentUser",
    summary = "获取当前登录账号",
    description = "返回当前有效会话对应的账号安全字段。",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "当前会话对应的账号信息", body = User, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn get_current_user(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let op_request_id = request_id.clone();
    let result =
        run_blocking(state, move |store| {
            Ok(store.current_user_audited(&token, &op_request_id)?)
        })
        .await;
    json_result(StatusCode::OK, result, &request_id)
}

/// 修改当前账号密码。
///
/// 校验当前密码与新密码，成功后更新加盐哈希并使该账号的全部会话立即失效，包括当前会话。
#[utoipa::path(
    post,
    path = "/api/v1/auth/password",
    operation_id = "changePassword",
    summary = "修改当前账号密码",
    description = "校验当前密码与新密码，成功后更新加盐哈希并使该账号的全部会话立即失效，包括当前会话。",
    security(("bearerAuth" = [])),
    request_body(content = ChangePasswordRequest, description = "当前密码与新密码", content_type = "application/json"),
    responses(
        (status = 204, description = "密码已修改，账号的全部会话已失效，无响应体"),
        (status = 400, description = "请求体不符合 JSON 格式或对象结构要求", body = ErrorResponse, content_type = "application/json"),
        (
            status = 401,
            description = "会话无效或当前密码不正确",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 413, description = "请求体超过服务器大小限制", body = ErrorResponse, content_type = "application/json"),
        (status = 422, description = "新密码不符合格式要求", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn change_password(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let content_type_ok = is_json_content_type(request.headers());
    let body = match read_limited_body(request.into_body()).await {
        Ok(body) => body,
        Err(()) => return error_response(Failure::request_too_large(), &request_id),
    };
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _user = store.authenticate_request(&token, &op_request_id)?;
        let request: ChangePasswordRequest = parse_json(content_type_ok, &body)?;
        store.change_password_audited(&token, request, &op_request_id)?;
        Ok(())
    })
    .await;
    no_content_result(result, &request_id)
}

/// 创建账号。
///
/// 以管理员身份创建启用状态的新账号；用户名需满足格式与唯一性要求，密码仅以加盐哈希保存。
#[utoipa::path(
    post,
    path = "/api/v1/users",
    operation_id = "createUser",
    summary = "创建账号",
    description = "以管理员身份创建启用状态的新账号；用户名需满足格式与唯一性要求，密码仅以加盐哈希保存。",
    security(("bearerAuth" = [])),
    request_body(content = UserCreateRequest, description = "新账号的用户名、密码与角色", content_type = "application/json"),
    responses(
        (status = 201, description = "账号已创建，返回不含敏感字段的账号信息", body = User, content_type = "application/json"),
        (status = 400, description = "请求体不符合 JSON 格式或对象结构要求", body = ErrorResponse, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 409, description = "用户名已存在", body = ErrorResponse, content_type = "application/json"),
        (status = 413, description = "请求体超过服务器大小限制", body = ErrorResponse, content_type = "application/json"),
        (status = 422, description = "用户名或密码不符合格式要求", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn create_user(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let content_type_ok = is_json_content_type(request.headers());
    let body = match read_limited_body(request.into_body()).await {
        Ok(body) => body,
        Err(()) => return error_response(Failure::request_too_large(), &request_id),
    };
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _admin = store.authorize_admin_request(&token, &op_request_id)?;
        let request = parse_create(content_type_ok, &body)?;
        Ok(store.create_user(Actor::Bearer(token.as_str()), request, &op_request_id)?)
    })
    .await;
    json_result(StatusCode::CREATED, result, &request_id)
}

/// 列出账号。
///
/// 返回所有账号的安全字段，并按用户名稳定升序排列。
#[utoipa::path(
    get,
    path = "/api/v1/users",
    operation_id = "listUsers",
    summary = "列出账号",
    description = "返回所有账号的安全字段，并按用户名稳定升序排列。",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "按用户名稳定升序排列的账号列表", body = UserListResponse, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn list_users(state: AppState, request: Request) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        Ok(store.list_users(Actor::Bearer(token.as_str()), &op_request_id)?)
    })
    .await;
    json_result(StatusCode::OK, result, &request_id)
}

/// 获取指定账号。
///
/// 按不透明账号标识符返回账号的安全字段；不存在的账号或已退役的标识符返回未找到。
#[utoipa::path(
    get,
    path = "/api/v1/users/{user_id}",
    operation_id = "getUser",
    summary = "获取指定账号",
    description = "按不透明账号标识符返回账号的安全字段；不存在的账号或已退役的标识符返回未找到。",
    security(("bearerAuth" = [])),
    params(
        ("user_id" = Id, Path, description = "被管理账号的不透明标识符。")
    ),
    responses(
        (status = 200, description = "指定账号的安全字段", body = User, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 404, description = "未找到指定账号", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn get_user(
    state: AppState,
    path_user_id: Result<String, ()>,
    request: Request,
) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _admin = store.authorize_admin_request(&token, &op_request_id)?;
        let user_id = path_user_id.map_err(|()| Failure::malformed())?;
        Ok(store.get_user(Actor::Bearer(token.as_str()), &user_id, &op_request_id)?)
    })
    .await;
    json_result(StatusCode::OK, result, &request_id)
}

/// 更新指定账号。
///
/// 按提供的非空字段更新账号的角色或启用状态；角色变更或禁用会使该账号的全部会话立即失效，且不能移除、降级或禁用最后一个已启用的管理员。
#[utoipa::path(
    patch,
    path = "/api/v1/users/{user_id}",
    operation_id = "updateUser",
    summary = "更新指定账号",
    description = "按提供的非空字段更新账号的角色或启用状态；角色变更或禁用会使该账号的全部会话立即失效，且不能移除、降级或禁用最后一个已启用的管理员。",
    security(("bearerAuth" = [])),
    params(
        ("user_id" = Id, Path, description = "被管理账号的不透明标识符。")
    ),
    request_body(content = UserUpdateRequest, description = "可选的角色与启用状态，至少提供一项", content_type = "application/json"),
    responses(
        (status = 200, description = "更新后的账号信息", body = User, content_type = "application/json"),
        (status = 400, description = "请求体不符合 JSON 格式或对象结构要求", body = ErrorResponse, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 404, description = "未找到指定账号", body = ErrorResponse, content_type = "application/json"),
        (status = 409, description = "操作会移除、降级或禁用最后一个已启用的管理员", body = ErrorResponse, content_type = "application/json"),
        (status = 413, description = "请求体超过服务器大小限制", body = ErrorResponse, content_type = "application/json"),
        (status = 422, description = "更新内容缺失或包含空值", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn update_user(
    state: AppState,
    path_user_id: Result<String, ()>,
    request: Request,
) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let content_type_ok = is_json_content_type(request.headers());
    let body = match read_limited_body(request.into_body()).await {
        Ok(body) => body,
        Err(()) => return error_response(Failure::request_too_large(), &request_id),
    };
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _admin = store.authorize_admin_request(&token, &op_request_id)?;
        let user_id = path_user_id.map_err(|()| Failure::malformed())?;
        match parse_update(content_type_ok, &body)? {
            UpdateFields::Invalid => {
                // Target lookup precedes value validation in the precedence order.
                store.get_user(Actor::Bearer(token.as_str()), &user_id, &op_request_id)?;
                Err(Failure::validation())
            }
            UpdateFields::Valid(request) => Ok(store.update_user(
                Actor::Bearer(token.as_str()),
                &user_id,
                request,
                &op_request_id,
            )?),
        }
    })
    .await;
    json_result(StatusCode::OK, result, &request_id)
}

/// 删除指定账号。
///
/// 物理删除账号并使其全部会话立即失效；不透明账号标识符永久退役，用户名在删除后可重新使用，且不能删除最后一个已启用的管理员。
#[utoipa::path(
    delete,
    path = "/api/v1/users/{user_id}",
    operation_id = "deleteUser",
    summary = "删除指定账号",
    description = "物理删除账号并使其全部会话立即失效；不透明账号标识符永久退役，用户名在删除后可重新使用，且不能删除最后一个已启用的管理员。",
    security(("bearerAuth" = [])),
    params(
        ("user_id" = Id, Path, description = "被管理账号的不透明标识符。")
    ),
    responses(
        (status = 204, description = "账号已物理删除，无响应体"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 404, description = "未找到指定账号", body = ErrorResponse, content_type = "application/json"),
        (status = 409, description = "操作会移除最后一个已启用的管理员", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn delete_user(
    state: AppState,
    path_user_id: Result<String, ()>,
    request: Request,
) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _admin = store.authorize_admin_request(&token, &op_request_id)?;
        let user_id = path_user_id.map_err(|()| Failure::malformed())?;
        store.delete_user(Actor::Bearer(token.as_str()), &user_id, &op_request_id)?;
        Ok(())
    })
    .await;
    no_content_result(result, &request_id)
}

/// 重置指定账号密码。
///
/// 以管理员身份设置目标账号的新密码；成功后更新加盐哈希并使目标账号的全部会话立即失效。
#[utoipa::path(
    post,
    path = "/api/v1/users/{user_id}/reset-password",
    operation_id = "resetPassword",
    summary = "重置指定账号密码",
    description = "以管理员身份设置目标账号的新密码；成功后更新加盐哈希并使目标账号的全部会话立即失效。",
    security(("bearerAuth" = [])),
    params(
        ("user_id" = Id, Path, description = "被管理账号的不透明标识符。")
    ),
    request_body(content = ResetPasswordRequest, description = "目标账号的新密码", content_type = "application/json"),
    responses(
        (status = 204, description = "密码已重置，目标账号的全部会话已失效，无响应体"),
        (status = 400, description = "请求体不符合 JSON 格式或对象结构要求", body = ErrorResponse, content_type = "application/json"),
        (
            status = 401,
            description = "缺少、无效或已过期的会话",
            body = ErrorResponse,
            content_type = "application/json",
            headers(("WWW-Authenticate" = String, description = "Bearer 身份认证质询"))
        ),
        (status = 403, description = "当前账号缺少管理员角色", body = ErrorResponse, content_type = "application/json"),
        (status = 404, description = "未找到指定账号", body = ErrorResponse, content_type = "application/json"),
        (status = 413, description = "请求体超过服务器大小限制", body = ErrorResponse, content_type = "application/json"),
        (status = 422, description = "新密码不符合格式要求", body = ErrorResponse, content_type = "application/json"),
        (status = 500, description = "服务器发生内部故障；错误消息已脱敏", body = ErrorResponse, content_type = "application/json")
    ),
    extensions(("x-availability" = json!("live")))
)]
async fn reset_password(
    state: AppState,
    path_user_id: Result<String, ()>,
    request: Request,
) -> Response {
    let request_id = new_request_id();
    let token = bearer_token(request.headers());
    let content_type_ok = is_json_content_type(request.headers());
    let body = match read_limited_body(request.into_body()).await {
        Ok(body) => body,
        Err(()) => return error_response(Failure::request_too_large(), &request_id),
    };
    let op_request_id = request_id.clone();
    let result = run_blocking(state, move |store| {
        let _admin = store.authorize_admin_request(&token, &op_request_id)?;
        let user_id = path_user_id.map_err(|()| Failure::malformed())?;
        let request: ResetPasswordRequest = parse_json(content_type_ok, &body)?;
        // Target lookup precedes value validation in the precedence order.
        store.get_user(Actor::Bearer(token.as_str()), &user_id, &op_request_id)?;
        store.reset_password(Actor::Bearer(token.as_str()), &user_id, request, &op_request_id)?;
        Ok(())
    })
    .await;
    no_content_result(result, &request_id)
}

/// Route dispatcher for `POST /api/v1/auth/login`.
pub(crate) async fn route_login(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }
    login(state, request).await
}

/// Route dispatcher for `POST /api/v1/auth/logout`.
pub(crate) async fn route_logout(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }
    logout(state, request).await
}

/// Route dispatcher for `GET /api/v1/auth/me`.
pub(crate) async fn route_current_user(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return method_not_allowed("GET");
    }
    get_current_user(state, request).await
}

/// Route dispatcher for `POST /api/v1/auth/password`.
pub(crate) async fn route_change_password(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }
    change_password(state, request).await
}

/// Route dispatcher for `GET`/`POST /api/v1/users`.
pub(crate) async fn route_users(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method == Method::GET {
        list_users(state, request).await
    } else if method == Method::POST {
        create_user(state, request).await
    } else {
        method_not_allowed("GET, POST")
    }
}

async fn split_user_path(state: &AppState, request: Request) -> (Result<String, ()>, Request) {
    let (mut parts, body) = request.into_parts();
    let user_id = match AxumPath::<String>::from_request_parts(&mut parts, state).await {
        Ok(AxumPath(user_id)) => Ok(user_id),
        Err(_) => Err(()),
    };
    (user_id, Request::from_parts(parts, body))
}

/// Route dispatcher for `GET`/`PATCH`/`DELETE /api/v1/users/{user_id}`.
pub(crate) async fn route_user(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::PATCH && method != Method::DELETE {
        return method_not_allowed("GET, PATCH, DELETE");
    }
    let (path_user_id, request) = split_user_path(&state, request).await;
    if method == Method::GET {
        get_user(state, path_user_id, request).await
    } else if method == Method::PATCH {
        update_user(state, path_user_id, request).await
    } else {
        delete_user(state, path_user_id, request).await
    }
}

/// Route dispatcher for `POST /api/v1/users/{user_id}/reset-password`.
pub(crate) async fn route_reset_password(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }
    let (path_user_id, request) = split_user_path(&state, request).await;
    reset_password(state, path_user_id, request).await
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use serde_json::Value;

    use super::*;
    use crate::dto::{DiagnosticCause, ErrorDiagnostic};

    async fn body_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("error response body");
        serde_json::from_slice(&bytes).expect("error response JSON")
    }

    #[tokio::test]
    async fn account_errors_never_emit_diagnostic() {
        let response = error_response(Failure::internal(), "req-1");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = body_json(response).await;
        let error = body
            .get("error")
            .and_then(Value::as_object)
            .expect("error object");
        assert_eq!(
            error.get("code").and_then(Value::as_str),
            Some("internal_error")
        );
        assert_eq!(
            error.get("request_id").and_then(Value::as_str),
            Some("req-1")
        );
        assert!(error.get("diagnostic").is_none());
        assert!(error.get("field_errors").is_none());
    }

    #[tokio::test]
    async fn detection_errors_project_to_account_internal_error_without_diagnostic() {
        let diagnostic = ErrorDiagnostic::new(
            DiagnosticCause::StorageUnavailable,
            None,
            Some("run-1".to_owned()),
            None,
        );
        let failure = Failure::from(Error::Detection(ErrorDetail {
            code: Code("internal_error".to_owned()),
            message: "脱敏错误。".to_owned(),
            request_id: Id("req-2".to_owned()),
            field_errors: None,
            diagnostic: Some(diagnostic),
        }));
        let response = error_response(failure, "req-2");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = body_json(response).await;
        let error = body
            .get("error")
            .and_then(Value::as_object)
            .expect("error object");
        assert_eq!(
            error.get("code").and_then(Value::as_str),
            Some("internal_error")
        );
        assert_eq!(
            error.get("request_id").and_then(Value::as_str),
            Some("req-2")
        );
        assert!(error.get("diagnostic").is_none());
    }
}

