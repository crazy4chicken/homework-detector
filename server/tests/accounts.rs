use std::{
    fs, io::{Read, Write}, net::{SocketAddr, TcpStream}, os::unix::fs::PermissionsExt,
    path::{Path, PathBuf}, sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::Router;
use homework_server::{foundation::Store, identity, router};
use serde_json::{json, Value};
use tokio::{net::TcpListener, task::JoinHandle};

const ADMIN_USERNAME: &str = "admin";
const BOOTSTRAP_USERNAME: &str = "admin";
const ADMIN_PASSWORD: &str = "admin-pass-123";
const SESSION_LIFETIME: u64 = 604800;

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn body_text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("response body must be UTF-8")
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("response body must be JSON")
    }
}

fn decode_chunked(input: &[u8]) -> Vec<u8> {
    let mut remaining = input;
    let mut decoded = Vec::new();
    loop {
        let line_end = remaining
            .windows(2)
            .position(|window| window == b"\r\n")
            .expect("chunk size line terminator");
        let line = std::str::from_utf8(&remaining[..line_end]).expect("chunk size line UTF-8");
        let size = usize::from_str_radix(line.split(';').next().unwrap().trim(), 16)
            .expect("hexadecimal chunk size");
        remaining = &remaining[line_end + 2..];
        if size == 0 {
            break;
        }
        assert!(remaining.len() >= size + 2, "chunk data and terminator");
        decoded.extend_from_slice(&remaining[..size]);
        assert_eq!(&remaining[size..size + 2], b"\r\n");
        remaining = &remaining[size + 2..];
    }
    decoded
}

fn parse_http_response(raw: &[u8]) -> HttpResponse {
    let header_end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response header terminator");
    let head = std::str::from_utf8(&raw[..header_end]).expect("HTTP response headers UTF-8");
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("HTTP status line");
    let mut status_parts = status_line.split_whitespace();
    assert_eq!(status_parts.next(), Some("HTTP/1.1"));
    let status: u16 = status_parts
        .next()
        .expect("HTTP status code")
        .parse()
        .expect("numeric HTTP status code");
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let mut body = raw[header_end + 4..].to_vec();
    let chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    });
    if chunked {
        body = decode_chunked(&body);
    }
    HttpResponse {
        status,
        headers,
        body,
    }
}

fn raw_request(
    addr: SocketAddr,
    method: &str,
    target: &str,
    authorization: Option<&str>,
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(addr).expect("connect to test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(20)))
        .expect("set write timeout");
    let body = body.unwrap_or(&[]);
    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(authorization) = authorization {
        request.push_str(&format!("Authorization: {authorization}\r\n"));
    }
    if !body.is_empty() {
        request.push_str("Content-Type: application/json\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("write HTTP request head");
    if !body.is_empty() {
        stream.write_all(body).expect("write HTTP request body");
    }
    stream.flush().expect("flush HTTP request");
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .expect("read HTTP response to close");
    parse_http_response(&raw)
}

struct TestApp {
    addr: SocketAddr,
    server: JoinHandle<()>,
}

impl TestApp {
    async fn start(store: Store) -> Self {
        let app: Router = router(None, store);
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind ephemeral loopback listener");
        let addr = listener.local_addr().expect("listener local address");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server stopped unexpectedly");
        });
        Self { addr, server }
    }

    async fn raw_call(
        &self,
        method: &str,
        target: &str,
        authorization: Option<&str>,
        body: Option<&str>,
    ) -> HttpResponse {
        let addr = self.addr;
        let method = method.to_owned();
        let target = target.to_owned();
        let authorization = authorization.map(str::to_owned);
        let body = body.map(|body| body.as_bytes().to_vec());
        tokio::task::spawn_blocking(move || {
            raw_request(
                addr,
                &method,
                &target,
                authorization.as_deref(),
                body.as_deref(),
            )
        })
        .await
        .expect("HTTP client task")
    }

    async fn request(
        &self,
        method: &str,
        target: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> HttpResponse {
        let authorization = token.map(bearer);
        self.raw_call(method, target, authorization.as_deref(), body)
            .await
    }

    async fn get(&self, target: &str, token: Option<&str>) -> HttpResponse {
        self.request("GET", target, token, None).await
    }

    async fn post(
        &self,
        target: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> HttpResponse {
        self.request("POST", target, token, body).await
    }

    async fn patch(&self, target: &str, token: Option<&str>, body: &str) -> HttpResponse {
        self.request("PATCH", target, token, Some(body)).await
    }

    async fn delete(&self, target: &str, token: Option<&str>) -> HttpResponse {
        self.request("DELETE", target, token, None).await
    }

    async fn stop(self) {
        self.server.abort();
        let _ = self.server.await;
    }
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

struct TempDir {
    path: PathBuf,
}

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

impl TempDir {
    fn new() -> Self {
        let unique = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "homework-server-accounts-{}-{nanos}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary account test directory");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

async fn start_local_admin(username: &str, password: &str) -> TestApp {
    let mut store = Store::create(Path::new(":memory:")).expect("create in-memory store");
    let _ = identity::create_local_admin(&mut store, username, password)
        .expect("create local test administrator");
    TestApp::start(store).await
}

async fn login_as(app: &TestApp, username: &str, password: &str) -> HttpResponse {
    let body = json!({"username": username, "password": password}).to_string();
    app.post("/api/v1/auth/login", None, Some(&body)).await
}

async fn login_token(app: &TestApp, username: &str, password: &str) -> String {
    let response = login_as(app, username, password).await;
    assert_eq!(
        response.status,
        200,
        "login {username:?} failed: {}",
        response.body_text()
    );
    response.json()["access_token"]
        .as_str()
        .expect("access_token string")
        .to_owned()
}

async fn create_user_ok(
    app: &TestApp,
    admin_token: &str,
    username: &str,
    password: &str,
    role: &str,
) -> Value {
    let body = json!({"username": username, "password": password, "role": role}).to_string();
    let response = app
        .post("/api/v1/users", Some(admin_token), Some(&body))
        .await;
    assert_eq!(
        response.status,
        201,
        "create {username:?} failed: {}",
        response.body_text()
    );
    assert_eq!(response.header("content-type"), Some("application/json"));
    let user = response.json();
    assert_user(&user, username, role, true);
    assert_response_clean(&response, &[password, admin_token]);
    user
}

fn user_id(user: &Value) -> String {
    user.get("user_id")
        .and_then(Value::as_str)
        .expect("user_id string")
        .to_owned()
}

fn assert_user(value: &Value, username: &str, role: &str, enabled: bool) -> String {
    let object = value.as_object().expect("user object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["enabled", "role", "user_id", "username"]);
    let id = object
        .get("user_id")
        .and_then(Value::as_str)
        .expect("user_id string");
    assert!(!id.is_empty());
    assert_eq!(object.get("username").and_then(Value::as_str), Some(username));
    assert_eq!(object.get("role").and_then(Value::as_str), Some(role));
    assert_eq!(object.get("enabled").and_then(Value::as_bool), Some(enabled));
    id.to_owned()
}

fn assert_token_format(token: &str) {
    assert_eq!(token.len(), 64);
    assert!(token
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
}

fn assert_login_response(body: &Value, username: &str, role: &str) -> (String, String) {
    let object = body.as_object().expect("login response object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["access_token", "expires_in", "user"]);
    let token = object
        .get("access_token")
        .and_then(Value::as_str)
        .expect("access_token string");
    assert_token_format(token);
    assert_eq!(
        object.get("expires_in").and_then(Value::as_u64),
        Some(SESSION_LIFETIME)
    );
    let id = assert_user(
        object.get("user").expect("user field"),
        username,
        role,
        true,
    );
    (token.to_owned(), id)
}

fn assert_error(response: &HttpResponse, status: u16, code: &str) {
    assert_eq!(
        response.status,
        status,
        "expected {status} {code}, got body {}",
        response.body_text()
    );
    assert_eq!(response.header("content-type"), Some("application/json"));
    let value = response.json();
    let top = value.as_object().expect("error response object");
    assert_eq!(top.len(), 1, "error envelope must contain only error");
    let error = top
        .get("error")
        .and_then(Value::as_object)
        .expect("error object");
    for key in error.keys() {
        assert!(
            matches!(
                key.as_str(),
                "code" | "message" | "request_id" | "field_errors"
            ),
            "unexpected error field {key}"
        );
    }
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some(code),
        "body {}",
        response.body_text()
    );
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .expect("error message");
    assert!(!message.is_empty());
    assert!(message.chars().count() <= 512);
    let request_id = error
        .get("request_id")
        .and_then(Value::as_str)
        .expect("error request_id");
    assert!(!request_id.is_empty());
    if let Some(field_errors) = error.get("field_errors") {
        assert!(field_errors.is_array());
    }
    assert!(error.get("diagnostic").is_none());
}

fn assert_unauthorized(response: &HttpResponse) {
    assert_error(response, 401, "unauthenticated");
    let challenge = response
        .header("www-authenticate")
        .expect("401 response must carry WWW-Authenticate");
    assert!(
        challenge.to_ascii_lowercase().starts_with("bearer"),
        "unexpected WWW-Authenticate: {challenge}"
    );
}

fn assert_no_content(response: &HttpResponse) {
    assert_eq!(response.status, 204, "body={}", response.body_text());
    assert!(response.body.is_empty(), "204 response must have no body");
}

fn assert_response_clean(response: &HttpResponse, secrets: &[&str]) {
    let body = response.body_text();
    for secret in secrets {
        assert!(
            !body.contains(*secret),
            "response leaked secret material: {body}"
        );
        for (name, value) in &response.headers {
            assert!(
                !name.contains(*secret) && !value.contains(*secret),
                "response headers leaked secret material: {name}: {value}"
            );
        }
    }
}

async fn assert_me(
    app: &TestApp,
    token: &str,
    username: &str,
    role: &str,
    enabled: bool,
) -> String {
    let response = app.get("/api/v1/auth/me", Some(token)).await;
    assert_eq!(response.status, 200, "body={}", response.body_text());
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_user(&response.json(), username, role, enabled)
}

async fn assert_token_unauthorized(app: &TestApp, token: &str) {
    let response = app.get("/api/v1/auth/me", Some(token)).await;
    assert_unauthorized(&response);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_session_logout_and_password_change_rules() {
    let app = start_local_admin(ADMIN_USERNAME, ADMIN_PASSWORD).await;

    let malformed_logins = [
        "{".to_owned(),
        "null".to_owned(),
        format!(r#"{{"username":"{ADMIN_USERNAME}"}}"#),
        format!(
            r#"{{"username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}","extra":true}}"#
        ),
        format!(r#"{{"username":123,"password":"{ADMIN_PASSWORD}"}}"#),
        format!(r#"{{"username":"{ADMIN_USERNAME}","password":null}}"#),
        format!(
            r#"{{"username":"{ADMIN_USERNAME}","username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}"}}"#
        ),
        format!(r#"["{ADMIN_USERNAME}","{ADMIN_PASSWORD}"]"#),
        format!(r#"{{"username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}"}} trailing"#),
    ];
    for body in &malformed_logins {
        let response = app
            .post("/api/v1/auth/login", None, Some(body.as_str()))
            .await;
        assert_error(&response, 400, "malformed_request");
        assert_response_clean(&response, &[ADMIN_PASSWORD]);
    }

    let too_long_username = "u".repeat(65);
    let too_long_password = "p".repeat(129);
    let short_password = "zqxjkv7";
    let invalid_domain = [
        json!({"username": "", "password": ADMIN_PASSWORD}),
        json!({"username": " admin", "password": ADMIN_PASSWORD}),
        json!({"username": "admin ", "password": ADMIN_PASSWORD}),
        json!({"username": "a b", "password": ADMIN_PASSWORD}),
        json!({"username": "a\tb", "password": ADMIN_PASSWORD}),
        json!({"username": "a\nb", "password": ADMIN_PASSWORD}),
        json!({"username": "a\u{7f}b", "password": ADMIN_PASSWORD}),
        json!({"username": too_long_username, "password": ADMIN_PASSWORD}),
        json!({"username": ADMIN_USERNAME, "password": ""}),
        json!({"username": ADMIN_USERNAME, "password": short_password}),
        json!({"username": ADMIN_USERNAME, "password": too_long_password.clone()}),
    ];
    for body in &invalid_domain {
        let body_text = body.to_string();
        let response = app
            .post("/api/v1/auth/login", None, Some(&body_text))
            .await;
        assert_error(&response, 422, "validation_failed");
        assert_response_clean(
            &response,
            &[ADMIN_PASSWORD, too_long_password.as_str(), short_password],
        );
    }

    let unknown = login_as(&app, "ghost-user", "12345678").await;
    let wrong = login_as(&app, ADMIN_USERNAME, "wrong-password-123").await;
    assert_unauthorized(&unknown);
    assert_unauthorized(&wrong);
    let unknown_body = unknown.json();
    let wrong_body = wrong.json();
    assert_eq!(
        unknown_body["error"]["code"], wrong_body["error"]["code"],
        "unknown account and wrong password must be indistinguishable"
    );
    assert_eq!(
        unknown_body["error"]["message"], wrong_body["error"]["message"],
        "unknown account and wrong password must be indistinguishable"
    );
    assert_response_clean(&unknown, &["12345678"]);
    assert_response_clean(&wrong, &["wrong-password-123"]);

    let first_login = login_as(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(first_login.status, 200);
    assert_eq!(first_login.header("content-type"), Some("application/json"));
    let first_body = first_login.json();
    let (token1, admin_id_1) = assert_login_response(&first_body, ADMIN_USERNAME, "admin");
    assert_response_clean(&first_login, &[ADMIN_PASSWORD]);
    let second_login = login_as(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(second_login.status, 200);
    let second_body = second_login.json();
    let (token2, admin_id_2) = assert_login_response(&second_body, ADMIN_USERNAME, "admin");
    assert_ne!(token1, token2, "login must create independent sessions");
    assert_eq!(admin_id_1, admin_id_2);
    assert_eq!(
        assert_me(&app, &token1, ADMIN_USERNAME, "admin", true).await,
        admin_id_1
    );
    assert_eq!(
        assert_me(&app, &token2, ADMIN_USERNAME, "admin", true).await,
        admin_id_1
    );

    let mut invalid_authorizations: Vec<Option<String>> = vec![
        None,
        Some("Bearer".to_owned()),
        Some("Bearer ".to_owned()),
        Some("Basic abc".to_owned()),
        Some("Bearer abc".to_owned()),
        Some(format!("Bearer {}", "a".repeat(63))),
        Some(format!("Bearer {}", "A".repeat(64))),
        Some(format!("Bearer {}", "g".repeat(64))),
        Some(format!("Bearer {}", "a".repeat(65))),
        Some(format!("Bearer {}", "a".repeat(64))),
    ];
    invalid_authorizations.push(Some("Bearer token-with-space".to_owned()));
    for authorization in &invalid_authorizations {
        let response = app
            .raw_call(
                "GET",
                "/api/v1/auth/me",
                authorization.as_deref(),
                None,
            )
            .await;
        assert_unauthorized(&response);
    }
    // /me and /logout take no request body, so a malformed body would be
    // unread when the server rejects the request and reset the connection.
    assert_unauthorized(&app.get("/api/v1/auth/me", None).await);
    assert_unauthorized(&app.post("/api/v1/auth/logout", None, None).await);
    assert_unauthorized(&app.post("/api/v1/auth/password", None, Some("{")).await);

    let logout = app
        .post("/api/v1/auth/logout", Some(&token1), None)
        .await;
    assert_no_content(&logout);
    assert_token_unauthorized(&app, &token1).await;
    assert_eq!(
        assert_me(&app, &token2, ADMIN_USERNAME, "admin", true).await,
        admin_id_1
    );
    let logout_second = app
        .post("/api/v1/auth/logout", Some(&token2), None)
        .await;
    assert_no_content(&logout_second);
    assert_token_unauthorized(&app, &token2).await;
    assert_unauthorized(&app.post("/api/v1/auth/logout", Some(&token2), None).await);
    assert_unauthorized(&app.post("/api/v1/auth/logout", None, None).await);

    let session_token = login_token(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let malformed_change = [
        "{".to_owned(),
        format!(
            r#"{{"current_password":"{ADMIN_PASSWORD}","new_password":"newpass-456","extra":1}}"#
        ),
        format!(r#"{{"current_password":"{ADMIN_PASSWORD}"}}"#),
        format!(r#"["{ADMIN_PASSWORD}","newpass-456"]"#),
        "null".to_owned(),
    ];
    for body in &malformed_change {
        let response = app
            .post("/api/v1/auth/password", Some(&session_token), Some(body))
            .await;
        assert_error(&response, 400, "malformed_request");
        assert_response_clean(&response, &[ADMIN_PASSWORD, "newpass-456"]);
    }
    let invalid_new_password = json!({
        "current_password": ADMIN_PASSWORD,
        "new_password": "zqxjkv7"
    })
    .to_string();
    let response = app
        .post(
            "/api/v1/auth/password",
            Some(&session_token),
            Some(&invalid_new_password),
        )
        .await;
    assert_error(&response, 422, "validation_failed");
    assert_response_clean(&response, &[ADMIN_PASSWORD, "zqxjkv7"]);
    assert_eq!(
        assert_me(&app, &session_token, ADMIN_USERNAME, "admin", true).await,
        admin_id_1
    );

    let wrong_current = json!({
        "current_password": "wrong-password-1",
        "new_password": "newpass-456"
    })
    .to_string();
    let response = app
        .post(
            "/api/v1/auth/password",
            Some(&session_token),
            Some(&wrong_current),
        )
        .await;
    assert_unauthorized(&response);
    assert_response_clean(&response, &["wrong-password-1", "newpass-456"]);
    assert_eq!(
        assert_me(&app, &session_token, ADMIN_USERNAME, "admin", true).await,
        admin_id_1
    );

    let changed = json!({
        "current_password": ADMIN_PASSWORD,
        "new_password": "newpass-456"
    })
    .to_string();
    let response = app
        .post(
            "/api/v1/auth/password",
            Some(&session_token),
            Some(&changed),
        )
        .await;
    assert_no_content(&response);
    assert_token_unauthorized(&app, &session_token).await;
    assert_unauthorized(&login_as(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await);
    let new_session = login_as(&app, ADMIN_USERNAME, "newpass-456").await;
    assert_eq!(new_session.status, 200);
    let new_token = assert_login_response(&new_session.json(), ADMIN_USERNAME, "admin").0;

    let detection_routes: &[(&str, &str)] = &[
        ("POST", "/api/v1/runs"),
        ("GET", "/api/v1/runs/run-1"),
        ("GET", "/api/v1/runs/run-1/coverage"),
        ("GET", "/api/v1/runs/run-1/pairs"),
        ("GET", "/api/v1/runs/run-1/pairs/pair-1"),
        ("POST", "/api/v1/runs/run-1/pairs/pair-1/reviews"),
    ];
    for (method, target) in detection_routes {
        let authenticated = app
            .request(method, target, Some(&new_token), None)
            .await;
        assert_eq!(
            authenticated.status,
            404,
            "{method} {target} must stay unmounted for valid sessions"
        );
        let anonymous = app.request(method, target, None, None).await;
        assert_eq!(
            anonymous.status,
            404,
            "{method} {target} must stay unmounted"
        );
    }

    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admin_user_management_roles_reversal_and_retirement() {
    let app = start_local_admin(ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let admin_token = login_token(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;

    let member_password = "pw123456";
    let member = create_user_ok(
        &app,
        &admin_token,
        "member-one",
        member_password,
        "member",
    )
    .await;
    let member_id = user_id(&member);

    let zeta_password = format!("{}é", "p".repeat(127));
    assert_eq!(zeta_password.chars().count(), 128);
    let zeta = create_user_ok(&app, &admin_token, "zeta", &zeta_password, "member").await;
    let zeta_id = user_id(&zeta);

    let list_response = app.get("/api/v1/users", Some(&admin_token)).await;
    assert_eq!(list_response.status, 200);
    assert_eq!(
        list_response.header("content-type"),
        Some("application/json")
    );
    let list_body = list_response.json();
    let list_object = list_body.as_object().expect("user list object");
    assert_eq!(list_object.len(), 1);
    let users = list_object
        .get("users")
        .and_then(Value::as_array)
        .expect("users array");
    let usernames: Vec<&str> = users
        .iter()
        .map(|user| user["username"].as_str().expect("username"))
        .collect();
    assert_eq!(
        usernames,
        vec![ADMIN_USERNAME, "member-one", "zeta"]
    );
    let expected_users = [
        (ADMIN_USERNAME, "admin", true),
        ("member-one", "member", true),
        ("zeta", "member", true),
    ];
    for (user, (username, role, enabled)) in users.iter().zip(expected_users) {
        assert_user(user, username, role, enabled);
    }
    assert_response_clean(&list_response, &[member_password, zeta_password.as_str()]);

    let duplicate = json!({
        "username": "member-one",
        "password": "otherpass1",
        "role": "member"
    })
    .to_string();
    let response = app
        .post("/api/v1/users", Some(&admin_token), Some(&duplicate))
        .await;
    assert_error(&response, 409, "username_taken");
    assert_response_clean(&response, &["otherpass1"]);

    let malformed_creates = [
        "{".to_owned(),
        "null".to_owned(),
        r#"{"username":"new-user","password":"password1"}"#.to_owned(),
        r#"{"username":"new-user","password":"password1","role":"member","extra":1}"#
            .to_owned(),
        r#"{"username":"new-user","password":"password1","role":"superuser"}"#.to_owned(),
        r#"{"username":"new-user","password":12345678,"role":"member"}"#.to_owned(),
        r#"{"username":"new-user","password":null,"role":"member"}"#.to_owned(),
        r#"{"username":"new-user","username":"new-user","password":"password1","role":"member"}"#
            .to_owned(),
        r#"["new-user","password1","member"]"#.to_owned(),
        r#"{"username":"new-user","password":"password1","role":{"admin":null}}"#.to_owned(),
        r#"{"username":"new-user","password":"password1","role":["admin"]}"#.to_owned(),
        r#"{"username":"new-user","password":"password1","role":null}"#.to_owned(),
        r#"{"username":"new-user","password":"password1","role":7}"#.to_owned(),
    ];
    for body in &malformed_creates {
        let response = app
            .post("/api/v1/users", Some(&admin_token), Some(body.as_str()))
            .await;
        assert_error(&response, 400, "malformed_request");
        assert_response_clean(&response, &["password1"]);
    }

    let long_username = "u".repeat(65);
    let long_password = "p".repeat(129);
    let domain_creates = [
        json!({"username": "", "password": "password1", "role": "member"}),
        json!({"username": " ", "password": "password1", "role": "member"}),
        json!({"username": "a b", "password": "password1", "role": "member"}),
        json!({"username": " leading", "password": "password1", "role": "member"}),
        json!({"username": "trailing ", "password": "password1", "role": "member"}),
        json!({"username": "line\nbreak", "password": "password1", "role": "member"}),
        json!({"username": "tab\tchar", "password": "password1", "role": "member"}),
        json!({"username": long_username, "password": "password1", "role": "member"}),
        json!({"username": "valid-name", "password": "1234567", "role": "member"}),
        json!({"username": "valid-name", "password": long_password.clone(), "role": "member"}),
    ];
    for body in &domain_creates {
        let body_text = body.to_string();
        let response = app
            .post("/api/v1/users", Some(&admin_token), Some(&body_text))
            .await;
        assert_error(&response, 422, "validation_failed");
        assert_response_clean(&response, &["password1", long_password.as_str()]);
    }

    let member_token = login_token(&app, "member-one", member_password).await;
    let member_path = format!("/api/v1/users/{member_id}");
    let member_reset_path = format!("/api/v1/users/{member_id}/reset-password");
    assert_error(
        &app.post("/api/v1/users", Some(&member_token), Some("{"))
            .await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.get("/api/v1/users", Some(&member_token)).await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.get(&member_path, Some(&member_token)).await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.patch(&member_path, Some(&member_token), "{}").await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.delete(&member_path, Some(&member_token)).await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.post(&member_reset_path, Some(&member_token), Some("{"))
            .await,
        403,
        "insufficient_role",
    );
    assert_unauthorized(&app.post("/api/v1/users", None, Some("{")).await);
    assert_error(
        &app.post("/api/v1/users", Some(&admin_token), Some("{"))
            .await,
        400,
        "malformed_request",
    );

    let invalid_user_path = "/api/v1/users/%FF";
    let invalid_reset_path = "/api/v1/users/%FF/reset-password";
    assert_unauthorized(&app.get(invalid_user_path, None).await);
    assert_unauthorized(&app.delete(invalid_user_path, None).await);
    assert_unauthorized(&app.patch(invalid_user_path, None, "{").await);
    assert_unauthorized(
        &app.post(invalid_reset_path, None, Some("{"))
            .await,
    );
    assert_error(
        &app.get(invalid_user_path, Some(&member_token)).await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.delete(invalid_user_path, Some(&member_token)).await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.patch(invalid_user_path, Some(&member_token), "{")
            .await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.post(invalid_reset_path, Some(&member_token), Some("{"))
            .await,
        403,
        "insufficient_role",
    );
    assert_error(
        &app.get(invalid_user_path, Some(&admin_token)).await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.delete(invalid_user_path, Some(&admin_token)).await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.patch(invalid_user_path, Some(&admin_token), r#"{"enabled":true}"#)
            .await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.post(
            invalid_reset_path,
            Some(&admin_token),
            Some(r#"{"new_password":"validpass1"}"#),
        )
        .await,
        400,
        "malformed_request",
    );

    const MAX_REQUEST_BODY: usize = 64 * 1024 * 1024;
    let oversized = vec![b' '; MAX_REQUEST_BODY + 1];
    let member_auth = bearer(&member_token);
    let addr = app.addr;
    let cases: Vec<(&str, &str, Option<String>)> = vec![
        ("PATCH", "/api/v1/users/%FF", None),
        (
            "POST",
            "/api/v1/users/%FF/reset-password",
            Some(member_auth.clone()),
        ),
        ("POST", "/api/v1/auth/login", None),
        ("POST", "/api/v1/auth/password", None),
        ("PATCH", "/api/v1/users/missing-id", None),
    ];
    let responses = tokio::task::spawn_blocking(move || {
        cases
            .into_iter()
            .map(|(method, target, authorization)| {
                raw_request(
                    addr,
                    method,
                    target,
                    authorization.as_deref(),
                    Some(oversized.as_slice()),
                )
            })
            .collect::<Vec<_>>()
    })
    .await
    .expect("oversized HTTP client task");
    for response in &responses {
        assert_error(response, 413, "request_too_large");
    }

    let get_member = app.get(&member_path, Some(&admin_token)).await;
    assert_eq!(get_member.status, 200);
    assert_eq!(
        assert_user(&get_member.json(), "member-one", "member", true),
        member_id
    );
    assert_error(
        &app.get("/api/v1/users/does-not-exist", Some(&admin_token))
            .await,
        404,
        "not_found",
    );

    for body in [
        "{}",
        r#"{"role":null}"#,
        r#"{"enabled":null}"#,
        r#"{"role":null,"enabled":true}"#,
    ] {
        let response = app
            .patch(&member_path, Some(&admin_token), body)
            .await;
        assert_error(&response, 422, "validation_failed");
    }
    for body in [
        r#"{"role":"superuser"}"#,
        r#"{"enabled":"yes"}"#,
        r#"{"role":"member","extra":1}"#,
        r#"{"role":"admin","role":"member"}"#,
        r#"{"enabled":true,"enabled":false}"#,
        r#"{"role":{"admin":null}}"#,
        r#"{"role":["member"]}"#,
        r#"{"role":7}"#,
        r#"["member"]"#,
        r#"[null,true]"#,
        "null",
        "{",
    ] {
        let response = app
            .patch(&member_path, Some(&admin_token), body)
            .await;
        assert_error(&response, 400, "malformed_request");
    }
    assert_error(
        &app.patch("/api/v1/users/missing-id", Some(&admin_token), "{}")
            .await,
        404,
        "not_found",
    );
    assert_error(
        &app.patch("/api/v1/users/missing-id", Some(&admin_token), "{")
            .await,
        400,
        "malformed_request",
    );
    assert_unauthorized(
        &app.patch("/api/v1/users/missing-id", None, "{")
            .await,
    );

    let same_role = app
        .patch(&member_path, Some(&admin_token), r#"{"role":"member"}"#)
        .await;
    assert_eq!(same_role.status, 200);
    assert_user(&same_role.json(), "member-one", "member", true);
    let same_enabled = app
        .patch(&member_path, Some(&admin_token), r#"{"enabled":true}"#)
        .await;
    assert_eq!(same_enabled.status, 200);
    assert_user(&same_enabled.json(), "member-one", "member", true);
    assert_eq!(
        assert_me(&app, &member_token, "member-one", "member", true).await,
        member_id
    );

    let promoted = app
        .patch(&member_path, Some(&admin_token), r#"{"role":"admin"}"#)
        .await;
    assert_eq!(promoted.status, 200);
    assert_user(&promoted.json(), "member-one", "admin", true);
    assert_token_unauthorized(&app, &member_token).await;
    let promoted_token = login_token(&app, "member-one", member_password).await;
    assert_eq!(
        app.get("/api/v1/users", Some(&promoted_token))
            .await
            .status,
        200
    );
    let user_id_promoted = assert_me(&app, &promoted_token, "member-one", "admin", true).await;
    assert_eq!(user_id_promoted, member_id);

    let demoted = app
        .patch(&member_path, Some(&admin_token), r#"{"role":"member"}"#)
        .await;
    assert_eq!(demoted.status, 200);
    assert_user(&demoted.json(), "member-one", "member", true);
    assert_token_unauthorized(&app, &promoted_token).await;
    let demoted_token = login_token(&app, "member-one", member_password).await;
    assert_error(
        &app.get("/api/v1/users", Some(&demoted_token)).await,
        403,
        "insufficient_role",
    );

    let disabled = app
        .patch(&member_path, Some(&admin_token), r#"{"enabled":false}"#)
        .await;
    assert_eq!(disabled.status, 200);
    assert_user(&disabled.json(), "member-one", "member", false);
    assert_token_unauthorized(&app, &demoted_token).await;
    let disabled_login = login_as(&app, "member-one", member_password).await;
    assert_unauthorized(&disabled_login);
    let wrong_login = login_as(&app, "member-one", "wrongpass9").await;
    assert_unauthorized(&wrong_login);
    assert_eq!(
        disabled_login.json()["error"]["message"],
        wrong_login.json()["error"]["message"],
        "disabled and bad-credentials logins must be indistinguishable"
    );

    let reenabled = app
        .patch(&member_path, Some(&admin_token), r#"{"enabled":true}"#)
        .await;
    assert_eq!(reenabled.status, 200);
    assert_user(&reenabled.json(), "member-one", "member", true);
    assert_token_unauthorized(&app, &demoted_token).await;
    let active_token = login_token(&app, "member-one", member_password).await;
    assert_eq!(
        assert_me(&app, &active_token, "member-one", "member", true).await,
        member_id
    );

    assert_error(
        &app.post(
            "/api/v1/users/missing-id/reset-password",
            Some(&admin_token),
            Some(r#"{"new_password":"validpass1"}"#),
        )
        .await,
        404,
        "not_found",
    );
    assert_error(
        &app.post(
            "/api/v1/users/missing-id/reset-password",
            Some(&admin_token),
            Some("{"),
        )
        .await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.post(
            &member_reset_path,
            Some(&admin_token),
            Some(r#"{"new_password":"short"}"#),
        )
        .await,
        422,
        "validation_failed",
    );
    assert_error(
        &app.post(
            &member_reset_path,
            Some(&admin_token),
            Some(r#"{"new_password":"newpass1","extra":1}"#),
        )
        .await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.post(&member_reset_path, Some(&admin_token), Some("{}"))
            .await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.post(
            &member_reset_path,
            Some(&admin_token),
            Some(r#"["reset-pw-123"]"#),
        )
        .await,
        400,
        "malformed_request",
    );
    assert_error(
        &app.post(&member_reset_path, Some(&admin_token), Some("null"))
            .await,
        400,
        "malformed_request",
    );
    let reset_body = json!({"new_password": "reset-pw-123"}).to_string();
    let reset = app
        .post(&member_reset_path, Some(&admin_token), Some(&reset_body))
        .await;
    assert_no_content(&reset);
    assert_token_unauthorized(&app, &active_token).await;
    assert_unauthorized(&login_as(&app, "member-one", member_password).await);
    let reset_token = login_token(&app, "member-one", "reset-pw-123").await;
    assert_eq!(
        assert_me(&app, &reset_token, "member-one", "member", true).await,
        member_id
    );

    let zeta_path = format!("/api/v1/users/{zeta_id}");
    let zeta_reset_path = format!("/api/v1/users/{zeta_id}/reset-password");
    let zeta_token = login_token(&app, "zeta", &zeta_password).await;
    assert_eq!(
        assert_me(&app, &zeta_token, "zeta", "member", true).await,
        zeta_id
    );
    assert_unauthorized(&login_as(&app, "Zeta", &zeta_password).await);
    let deleted = app.delete(&zeta_path, Some(&admin_token)).await;
    assert_no_content(&deleted);
    assert_token_unauthorized(&app, &zeta_token).await;
    assert_error(
        &app.get(&zeta_path, Some(&admin_token)).await,
        404,
        "not_found",
    );
    assert_error(
        &app.patch(&zeta_path, Some(&admin_token), r#"{"enabled":true}"#)
            .await,
        404,
        "not_found",
    );
    assert_error(
        &app.delete(&zeta_path, Some(&admin_token)).await,
        404,
        "not_found",
    );
    let zeta_reset_body = json!({"new_password": "reset-pw-123"}).to_string();
    assert_error(
        &app.post(&zeta_reset_path, Some(&admin_token), Some(&zeta_reset_body))
            .await,
        404,
        "not_found",
    );
    assert_unauthorized(&login_as(&app, "zeta", &zeta_password).await);

    let reused = create_user_ok(&app, &admin_token, "zeta", "newzeta1", "member").await;
    let reused_id = user_id(&reused);
    assert_ne!(reused_id, zeta_id, "retired user_id must never be reused");
    assert_error(
        &app.get(&zeta_path, Some(&admin_token)).await,
        404,
        "not_found",
    );
    assert_token_unauthorized(&app, &zeta_token).await;
    assert_unauthorized(&login_as(&app, "zeta", &zeta_password).await);
    let reused_token = login_token(&app, "zeta", "newzeta1").await;
    assert_eq!(
        assert_me(&app, &reused_token, "zeta", "member", true).await,
        reused_id
    );
    let list_response = app.get("/api/v1/users", Some(&admin_token)).await;
    assert_eq!(list_response.status, 200);
    let list_body = list_response.json();
    let users = list_body["users"].as_array().expect("users array");
    let zeta_users: Vec<&Value> = users
        .iter()
        .filter(|user| user.get("username").and_then(Value::as_str) == Some("zeta"))
        .collect();
    assert_eq!(zeta_users.len(), 1);
    assert_eq!(user_id(zeta_users[0]), reused_id);

    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn last_enabled_admin_protections_hold_on_update_and_delete() {
    let app = start_local_admin(ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let admin_token = login_token(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let admin_me = app.get("/api/v1/auth/me", Some(&admin_token)).await;
    assert_eq!(admin_me.status, 200);
    let admin_id = user_id(&admin_me.json());
    let admin_path = format!("/api/v1/users/{admin_id}");

    for (body, code) in [
        (r#"{"role":"member"}"#, "last_admin"),
        (r#"{"enabled":false}"#, "last_admin"),
    ] {
        let response = app.patch(&admin_path, Some(&admin_token), body).await;
        assert_error(&response, 409, code);
        assert_response_clean(&response, &[ADMIN_PASSWORD, admin_token.as_str()]);
    }
    assert_error(
        &app.delete(&admin_path, Some(&admin_token)).await,
        409,
        "last_admin",
    );
    let get_admin = app.get(&admin_path, Some(&admin_token)).await;
    assert_eq!(get_admin.status, 200);
    assert_eq!(
        assert_user(&get_admin.json(), ADMIN_USERNAME, "admin", true),
        admin_id
    );
    assert_me(&app, &admin_token, ADMIN_USERNAME, "admin", true).await;

    let same_role = app
        .patch(&admin_path, Some(&admin_token), r#"{"role":"admin"}"#)
        .await;
    assert_eq!(same_role.status, 200);
    assert_user(&same_role.json(), ADMIN_USERNAME, "admin", true);
    let same_enabled = app
        .patch(&admin_path, Some(&admin_token), r#"{"enabled":true}"#)
        .await;
    assert_eq!(same_enabled.status, 200);
    assert_user(&same_enabled.json(), ADMIN_USERNAME, "admin", true);
    assert_me(&app, &admin_token, ADMIN_USERNAME, "admin", true).await;

    let second = create_user_ok(&app, &admin_token, "second-admin", "second-pass", "admin").await;
    let second_id = user_id(&second);
    let second_path = format!("/api/v1/users/{second_id}");
    let disabled_second = app
        .patch(&second_path, Some(&admin_token), r#"{"enabled":false}"#)
        .await;
    assert_eq!(disabled_second.status, 200);
    assert_user(&disabled_second.json(), "second-admin", "admin", false);

    assert_error(
        &app.patch(&admin_path, Some(&admin_token), r#"{"role":"member"}"#)
            .await,
        409,
        "last_admin",
    );
    assert_error(
        &app.delete(&admin_path, Some(&admin_token)).await,
        409,
        "last_admin",
    );

    let reenabled_second = app
        .patch(&second_path, Some(&admin_token), r#"{"enabled":true}"#)
        .await;
    assert_eq!(reenabled_second.status, 200);
    assert_user(&reenabled_second.json(), "second-admin", "admin", true);

    let demoted = app
        .patch(&admin_path, Some(&admin_token), r#"{"role":"member"}"#)
        .await;
    assert_eq!(demoted.status, 200);
    assert_user(&demoted.json(), ADMIN_USERNAME, "member", true);
    assert_token_unauthorized(&app, &admin_token).await;

    let second_token = login_token(&app, "second-admin", "second-pass").await;
    assert_eq!(
        app.get("/api/v1/users", Some(&second_token))
            .await
            .status,
        200
    );
    for (body, code) in [
        (r#"{"role":"member"}"#, "last_admin"),
        (r#"{"enabled":false}"#, "last_admin"),
    ] {
        let response = app
            .patch(&second_path, Some(&second_token), body)
            .await;
        assert_error(&response, 409, code);
    }
    assert_error(
        &app.delete(&second_path, Some(&second_token)).await,
        409,
        "last_admin",
    );
    let second_check = app.get(&second_path, Some(&second_token)).await;
    assert_eq!(second_check.status, 200);
    assert_user(&second_check.json(), "second-admin", "admin", true);

    let restored_admin = app
        .patch(&admin_path, Some(&second_token), r#"{"role":"admin"}"#)
        .await;
    assert_eq!(restored_admin.status, 200);
    assert_user(&restored_admin.json(), ADMIN_USERNAME, "admin", true);

    let deleted_second = app.delete(&second_path, Some(&second_token)).await;
    assert_no_content(&deleted_second);
    assert_token_unauthorized(&app, &second_token).await;
    assert_unauthorized(&app.get(&second_path, Some(&second_token)).await);
    let final_admin_token = login_token(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_error(
        &app.get(&second_path, Some(&final_admin_token)).await,
        404,
        "not_found",
    );

    assert_eq!(
        assert_me(&app, &final_admin_token, ADMIN_USERNAME, "admin", true).await,
        admin_id
    );
    assert_error(
        &app.patch(&admin_path, Some(&final_admin_token), r#"{"role":"member"}"#)
            .await,
        409,
        "last_admin",
    );
    assert_error(
        &app.delete(&admin_path, Some(&final_admin_token)).await,
        409,
        "last_admin",
    );

    app.stop().await;
}

fn bootstrap_path(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bootstrap", db.to_string_lossy()))
}

fn assert_bootstrap_file(path: &Path) -> String {
    let metadata = fs::metadata(path).expect("bootstrap file exists");
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o600,
        "bootstrap file must be mode 0600"
    );
    let password = fs::read_to_string(path).expect("read bootstrap password");
    assert!(!password.is_empty());
    assert!(
        password.chars().all(|c| !c.is_whitespace()),
        "bootstrap file contains only the password"
    );
    password
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_file_drives_login_change_password_and_restart_behavior() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let store = Store::create(&db).expect("initialize fresh database");
    drop(store);
    let bootstrap = bootstrap_path(&db);
    let password = assert_bootstrap_file(&bootstrap);

    let reopened = Store::create(&db).expect("reopen existing database");
    assert_eq!(
        fs::read_to_string(&bootstrap).expect("bootstrap file remains"),
        password,
        "restart must not reset or rewrite the bootstrap file"
    );
    let app = TestApp::start(reopened).await;

    let login = login_as(&app, BOOTSTRAP_USERNAME, &password).await;
    assert_eq!(login.status, 200, "bootstrap login: {}", login.body_text());
    assert_response_clean(&login, &[password.as_str()]);
    let (token, bootstrap_id) =
        assert_login_response(&login.json(), BOOTSTRAP_USERNAME, "admin");
    assert_eq!(token.len(), 64);
    assert_eq!(
        assert_me(&app, &token, BOOTSTRAP_USERNAME, "admin", true).await,
        bootstrap_id
    );

    let new_password = "changed-pass-123";
    let changed = json!({
        "current_password": password.clone(),
        "new_password": new_password
    })
    .to_string();
    let response = app
        .post("/api/v1/auth/password", Some(&token), Some(&changed))
        .await;
    assert_no_content(&response);
    assert_response_clean(&response, &[password.as_str(), new_password, token.as_str()]);
    assert!(
        !bootstrap.exists(),
        "bootstrap file must be removed after bootstrap password change"
    );
    assert_token_unauthorized(&app, &token).await;
    assert_unauthorized(&login_as(&app, BOOTSTRAP_USERNAME, &password).await);
    let new_login = login_as(&app, BOOTSTRAP_USERNAME, new_password).await;
    assert_eq!(new_login.status, 200);
    assert_response_clean(&new_login, &[password.as_str(), new_password]);

    app.stop().await;
    let reopened_after_removal = Store::create(&db).expect("reopen after removal");
    drop(reopened_after_removal);
    assert!(
        !bootstrap.exists(),
        "restart must not recreate a removed bootstrap file"
    );
    let bytes = fs::read(&db).expect("read database file");
    assert!(
        !contains_bytes(&bytes, password.as_bytes()),
        "plaintext bootstrap password must never be persisted"
    );
    assert!(
        !contains_bytes(&bytes, new_password.as_bytes()),
        "plaintext new password must never be persisted"
    );
    assert!(
        !contains_bytes(&bytes, token.as_bytes()),
        "plaintext session token must never be persisted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_file_is_removed_by_admin_password_reset() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let store = Store::create(&db).expect("initialize fresh database");
    let bootstrap = bootstrap_path(&db);
    let password = assert_bootstrap_file(&bootstrap);
    let app = TestApp::start(store).await;

    let login = login_as(&app, BOOTSTRAP_USERNAME, &password).await;
    assert_eq!(login.status, 200, "bootstrap login: {}", login.body_text());
    let (token, bootstrap_id) =
        assert_login_response(&login.json(), BOOTSTRAP_USERNAME, "admin");
    let reset_path = format!("/api/v1/users/{bootstrap_id}/reset-password");
    let new_password = "reset-bootstrap-1";
    let reset_body = json!({"new_password": new_password}).to_string();
    let reset = app
        .post(&reset_path, Some(&token), Some(&reset_body))
        .await;
    assert_no_content(&reset);
    assert!(
        !bootstrap.exists(),
        "bootstrap file must be removed after bootstrap password reset"
    );
    assert_token_unauthorized(&app, &token).await;
    assert_unauthorized(&login_as(&app, BOOTSTRAP_USERNAME, &password).await);
    let new_login = login_as(&app, BOOTSTRAP_USERNAME, new_password).await;
    assert_eq!(new_login.status, 200);
    assert_response_clean(&new_login, &[password.as_str(), new_password]);
    let (new_token, same_id) =
        assert_login_response(&new_login.json(), BOOTSTRAP_USERNAME, "admin");
    assert_eq!(same_id, bootstrap_id);
    assert_eq!(
        assert_me(&app, &new_token, BOOTSTRAP_USERNAME, "admin", true).await,
        bootstrap_id
    );
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_file_is_removed_by_physical_deletion() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let store = Store::create(&db).expect("initialize fresh database");
    let bootstrap = bootstrap_path(&db);
    let password = assert_bootstrap_file(&bootstrap);
    let app = TestApp::start(store).await;

    let login = login_as(&app, BOOTSTRAP_USERNAME, &password).await;
    assert_eq!(login.status, 200, "bootstrap login: {}", login.body_text());
    let (token, bootstrap_id) =
        assert_login_response(&login.json(), BOOTSTRAP_USERNAME, "admin");
    let second = create_user_ok(&app, &token, "second-admin", "second-pass", "admin").await;
    let second_id = user_id(&second);
    let second_token = login_token(&app, "second-admin", "second-pass").await;

    let bootstrap_path_url = format!("/api/v1/users/{bootstrap_id}");
    let deleted = app
        .delete(&bootstrap_path_url, Some(&second_token))
        .await;
    assert_no_content(&deleted);
    assert!(
        !bootstrap.exists(),
        "bootstrap file must be removed after bootstrap administrator deletion"
    );
    assert_token_unauthorized(&app, &token).await;
    assert_error(
        &app.get(&bootstrap_path_url, Some(&second_token)).await,
        404,
        "not_found",
    );
    let list_response = app.get("/api/v1/users", Some(&second_token)).await;
    assert_eq!(list_response.status, 200);
    let list_body = list_response.json();
    let users = list_body["users"].as_array().expect("users array");
    assert_eq!(users.len(), 1);
    assert_eq!(user_id(&users[0]), second_id);
    assert_eq!(
        assert_me(&app, &second_token, "second-admin", "admin", true).await,
        second_id
    );
    let second_path = format!("/api/v1/users/{second_id}");
    assert_error(
        &app.delete(&second_path, Some(&second_token)).await,
        409,
        "last_admin",
    );
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_cleanup_never_deletes_same_name_replacement() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let store = Store::create(&db).expect("initialize fresh database");
    let bootstrap = bootstrap_path(&db);
    let password = assert_bootstrap_file(&bootstrap);
    let app = TestApp::start(store).await;

    let login = login_as(&app, BOOTSTRAP_USERNAME, &password).await;
    assert_eq!(login.status, 200, "bootstrap login: {}", login.body_text());
    let (token, bootstrap_id) =
        assert_login_response(&login.json(), BOOTSTRAP_USERNAME, "admin");

    let replacement = "replacement-not-owned-by-initialization";
    fs::remove_file(&bootstrap).expect("remove original bootstrap file");
    fs::write(&bootstrap, replacement).expect("write same-name replacement");
    fs::set_permissions(&bootstrap, fs::Permissions::from_mode(0o600))
        .expect("set replacement permissions");

    let new_password = "changed-after-replacement";
    let changed = json!({
        "current_password": password.clone(),
        "new_password": new_password
    })
    .to_string();
    let response = app
        .post("/api/v1/auth/password", Some(&token), Some(&changed))
        .await;
    assert_no_content(&response);
    assert_eq!(
        fs::read_to_string(&bootstrap).expect("replacement must remain"),
        replacement,
        "same-name replacement must never be deleted",
    );
    assert_token_unauthorized(&app, &token).await;
    assert_unauthorized(&login_as(&app, BOOTSTRAP_USERNAME, &password).await);
    let new_login = login_as(&app, BOOTSTRAP_USERNAME, new_password).await;
    assert_eq!(new_login.status, 200);
    let (_, same_id) =
        assert_login_response(&new_login.json(), BOOTSTRAP_USERNAME, "admin");
    assert_eq!(same_id, bootstrap_id);

    app.stop().await;
    let reopened = Store::create(&db).expect("restart after deferred cleanup");
    drop(reopened);
    assert_eq!(
        fs::read_to_string(&bootstrap).expect("replacement must survive restart"),
        replacement,
        "restart cleanup must not delete a same-name replacement",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_cleanup_retries_after_restart() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let store = Store::create(&db).expect("initialize fresh database");
    let bootstrap = bootstrap_path(&db);
    let password = assert_bootstrap_file(&bootstrap);
    let app = TestApp::start(store).await;

    let login = login_as(&app, BOOTSTRAP_USERNAME, &password).await;
    assert_eq!(login.status, 200, "bootstrap login: {}", login.body_text());
    let (token, _) = assert_login_response(&login.json(), BOOTSTRAP_USERNAME, "admin");

    fs::set_permissions(&bootstrap, fs::Permissions::from_mode(0o000))
        .expect("make original bootstrap file unreadable");
    let new_password = "changed-with-pending-cleanup";
    let changed = json!({
        "current_password": password.clone(),
        "new_password": new_password
    })
    .to_string();
    let response = app
        .post("/api/v1/auth/password", Some(&token), Some(&changed))
        .await;
    assert_no_content(&response);
    assert!(
        bootstrap.exists(),
        "failed physical cleanup must not roll back or fail the password change"
    );
    assert_token_unauthorized(&app, &token).await;
    assert_unauthorized(&login_as(&app, BOOTSTRAP_USERNAME, &password).await);
    let new_login = login_as(&app, BOOTSTRAP_USERNAME, new_password).await;
    assert_eq!(
        new_login.status,
        200,
        "committed password change must remain effective: {}",
        new_login.body_text()
    );

    app.stop().await;
    fs::set_permissions(&bootstrap, fs::Permissions::from_mode(0o600))
        .expect("restore original bootstrap file permissions");
    let reopened = Store::create(&db).expect("restart retries pending cleanup");
    drop(reopened);
    assert!(
        !bootstrap.exists(),
        "restart must retry and remove the verified original bootstrap file"
    );
}
