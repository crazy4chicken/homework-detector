use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener as StdTcpListener, TcpStream},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::Router;
use homework_server::{foundation::Store, openapi, openapi_json, router};
use serde_json::{json, Value};
use tokio::{net::TcpListener, task::JoinHandle};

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
        let size_text = line.split(';').next().unwrap().trim();
        let size = usize::from_str_radix(size_text, 16).expect("hexadecimal chunk size");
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

fn parse_http_response(raw: &[u8], head_request: bool) -> HttpResponse {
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
    if chunked && !head_request {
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
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(addr).expect("connect to test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .expect("set write timeout");
    let body = body.unwrap_or(&[]);
    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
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
    parse_http_response(&raw, method == "HEAD")
}

async fn http(
    addr: SocketAddr,
    method: &str,
    target: &str,
    body: Option<Vec<u8>>,
) -> HttpResponse {
    let method = method.to_owned();
    let target = target.to_owned();
    tokio::task::spawn_blocking(move || raw_request(addr, &method, &target, body.as_deref()))
        .await
        .expect("HTTP client task")
}

fn router_for(web_dir: Option<PathBuf>) -> Router {
    let store = Store::create(Path::new(":memory:")).expect("create in-memory store");
    router(web_dir, store)
}

async fn start_router(app: Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind ephemeral loopback listener");
    let addr = listener.local_addr().expect("listener local address");
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("test server stopped unexpectedly");
    });
    (addr, server)
}

async fn stop(server: JoinHandle<()>) {
    server.abort();
    let _ = server.await;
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
            "homework-server-scaffold-routes-{}-{nanos}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary web directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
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

const PROCESS_TIMEOUT: Duration = Duration::from_secs(10);

fn read_pipe_to_end<R: Read + Send + 'static>(
    mut reader: R,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = reader.read_to_end(&mut bytes);
        bytes
    })
}

fn join_reader(handle: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle
        .map(|handle| handle.join().expect("pipe reader thread panicked"))
        .unwrap_or_default()
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("poll child process status") {
            Some(status) => return Some(status),
            None => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
            }
        }
    }
}

fn run_bounded(mut command: Command, timeout: Duration) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child process");
    let stdout_reader = child.stdout.take().map(read_pipe_to_end);
    let stderr_reader = child.stderr.take().map(read_pipe_to_end);
    let status = wait_with_timeout(&mut child, timeout);
    let stdout = join_reader(stdout_reader);
    let stderr = join_reader(stderr_reader);
    match status {
        Some(status) => Output {
            status,
            stdout,
            stderr,
        },
        None => panic!(
            "child process did not exit within {timeout:?}; killed and reaped; stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        ),
    }
}

fn export_openapi_stdout() -> String {
    let output = run_bounded(
        Command::new(env!("CARGO_BIN_EXE_export-openapi")),
        PROCESS_TIMEOUT,
    );
    assert!(
        output.status.success(),
        "export-openapi failed with status {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("export-openapi stdout must be UTF-8")
}

fn server_bin() -> &'static str {
    env!("CARGO_BIN_EXE_server")
}

fn run_server(args: &[&str]) -> Output {
    let mut command = Command::new(server_bin());
    command.args(args);
    run_bounded(command, PROCESS_TIMEOUT)
}

fn run_server_in(dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(server_bin());
    command.current_dir(dir);
    command.args(args);
    run_bounded(command, PROCESS_TIMEOUT)
}

fn adjacent_bootstrap(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bootstrap", db.to_string_lossy()))
}

fn assert_web_dir_overlap_rejected(output: Output, forbidden: &[&Path]) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert_eq!(stderr, "配置无效\n");
    for path in forbidden {
        let text = path.to_string_lossy().into_owned();
        assert!(!stderr.contains(text.as_str()), "stderr={stderr:?}");
        assert!(!path.exists(), "preflight must not create {}", path.display());
    }
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

const INDEX_HTML: &str = "<!doctype html><html><body>webui-index</body></html>";
const APP_JS: &str = "window.__webuiLoaded = true;\n";
const SERVER_USAGE: &str = "用法：server --bind <loopback:port> [--db <path>] [--web-dir <path>]";

fn assert_health_response(response: &HttpResponse) {
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let parsed: Value = serde_json::from_slice(&response.body).expect("health body JSON");
    let object = parsed.as_object().expect("health body object");
    assert_eq!(object.len(), 1);
    assert_eq!(parsed, json!({"status": "ok"}));
}

fn assert_response_clean(response: &HttpResponse, secrets: &[&str]) {
    let body = response.body_text();
    for secret in secrets {
        assert!(
            !body.contains(*secret),
            "response leaked protected content: {body}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_route_returns_exact_documented_json() {
    let (addr, server) = start_router(router_for(None)).await;

    let response = http(addr, "GET", "/api/v1/health", None).await;
    assert_health_response(&response);

    stop(server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openapi_route_matches_generator_and_export_stdout() {
    let export_stdout = export_openapi_stdout();
    let expected = openapi_json();
    assert_eq!(export_stdout, expected);

    let generated = openapi().to_json().expect("generator serializes OpenAPI");
    assert_eq!(generated, expected);
    let export_json: Value =
        serde_json::from_str(&export_stdout).expect("export stdout must contain only JSON");
    assert_eq!(
        export_json
            .get("info")
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str),
        Some("0.3.0"),
        "export and HTTP contract version must be 0.3.0"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&generated).expect("generator JSON"),
        export_json
    );

    let (addr, server) = start_router(router_for(None)).await;
    for _ in 0..2 {
        let response = http(addr, "GET", "/api/v1/openapi.json", None).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_eq!(response.header("cache-control"), Some("no-store"));
        assert_eq!(response.body_text(), expected);
        let parsed: Value =
            serde_json::from_slice(&response.body).expect("HTTP OpenAPI body JSON");
        assert_eq!(parsed, export_json);
    }
    stop(server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_routes_reject_non_get_methods_with_405_and_allow_get() {
    let (addr, server) = start_router(router_for(None)).await;
    for path in ["/api/v1/health", "/api/v1/openapi.json"] {
        for method in ["HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
            let response = http(addr, method, path, None).await;
            assert_eq!(response.status, 405, "{method} {path}");
            assert_eq!(response.header("allow"), Some("GET"), "{method} {path}");
        }
    }
    stop(server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_account_routes_reject_wrong_methods_with_405() {
    let (addr, server) = start_router(router_for(None)).await;
    let cases: &[(&str, &str)] = &[
        ("GET", "/api/v1/auth/login"),
        ("PUT", "/api/v1/auth/login"),
        ("GET", "/api/v1/auth/logout"),
        ("POST", "/api/v1/auth/me"),
        ("GET", "/api/v1/auth/password"),
        ("PUT", "/api/v1/users"),
        ("DELETE", "/api/v1/users"),
        ("POST", "/api/v1/users/user-1"),
        ("PATCH", "/api/v1/users/user-1/reset-password"),
        ("GET", "/api/v1/users/user-1/reset-password"),
    ];
    for (method, path) in cases {
        let response = http(addr, method, path, None).await;
        assert_eq!(response.status, 405, "{method} {path}");
        assert!(
            response.header("allow").is_some(),
            "{method} {path} must advertise allowed methods"
        );
    }
    stop(server).await;
}

#[test]
fn public_exports_never_create_or_open_a_database() {
    let dir = TempDir::new();
    let output = run_bounded(
        {
            let mut command = Command::new(env!("CARGO_BIN_EXE_export-openapi"));
            command.current_dir(dir.path());
            command
        },
        PROCESS_TIMEOUT,
    );
    assert!(
        output.status.success(),
        "export-openapi failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).expect("export-openapi stdout UTF-8"),
        openapi_json()
    );
    let entries: Vec<_> = fs::read_dir(dir.path())
        .expect("read temporary directory")
        .collect();
    assert!(
        entries.is_empty(),
        "export-openapi must not create database or cache files: {entries:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn contract_only_and_unknown_routes_return_404() {
    let (addr, server) = start_router(router_for(None)).await;
    let cases: &[(&str, &str)] = &[
        ("GET", "/api"),
        ("POST", "/api"),
        ("GET", "/api/"),
        ("GET", "/api/unknown"),
        ("POST", "/api/unknown"),
        ("GET", "/api/v1"),
        ("GET", "/api/v1/unknown"),
        ("GET", "/api/v1/openapi.json/extra"),
        ("GET", "/api/v1/health/"),
        ("POST", "/api/v1/runs"),
        ("GET", "/api/v1/runs"),
        ("GET", "/api/v1/runs/run-1"),
        ("GET", "/api/v1/runs/run-1/coverage"),
        ("GET", "/api/v1/runs/run-1/pairs"),
        ("GET", "/api/v1/runs/run-1/pairs/pair-1"),
        ("POST", "/api/v1/runs/run-1/pairs/pair-1/reviews"),
        ("GET", "/api/v1/runs/run-1/pairs/pair-1/reviews"),
        ("PUT", "/api/v1/runs/run-1"),
        ("DELETE", "/api/v1/runs/run-1"),
        ("POST", "/api/v1/runs/run-1/coverage"),
        ("POST", "/api/v1/runs/run-1/pairs"),
        ("DELETE", "/api/v1/runs/run-1/pairs/pair-1"),
        ("GET", "/api/v1/users/unknown/extra"),
        ("GET", "/api/v1/auth/unknown"),
        ("GET", "/"),
        ("GET", "/index.html"),
    ];
    for (method, path) in cases {
        let response = http(addr, method, path, None).await;
        assert_eq!(response.status, 404, "{method} {path}");
    }
    stop(server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_dir_fallback_serves_static_assets_without_altering_api_boundaries() {
    let web = TempDir::new();
    fs::write(web.path().join("index.html"), INDEX_HTML).expect("write index.html");
    fs::write(web.path().join("app.js"), APP_JS).expect("write app.js");
    fs::create_dir_all(web.path().join("api").join("v1")).expect("create web api dir");
    fs::write(web.path().join("api").join("index.html"), "api-index").expect("write api index");
    fs::write(web.path().join("api").join("probe.txt"), "api-probe")
        .expect("write api probe");
    fs::write(
        web.path().join("api").join("v1").join("probe.txt"),
        "api-v1-probe",
    )
    .expect("write api v1 probe");

    let (addr, server) = start_router(router_for(None)).await;
    assert_eq!(http(addr, "GET", "/", None).await.status, 404);
    assert_eq!(http(addr, "GET", "/index.html", None).await.status, 404);
    assert_eq!(http(addr, "GET", "/app.js", None).await.status, 404);
    stop(server).await;

    let (addr, server) = start_router(router_for(Some(web.path().to_path_buf()))).await;

    let index = http(addr, "GET", "/", None).await;
    assert_eq!(index.status, 200);
    assert_eq!(index.body_text(), INDEX_HTML);
    assert!(
        index
            .header("content-type")
            .is_some_and(|value| value.starts_with("text/html")),
        "index content type: {:?}",
        index.header("content-type")
    );

    let asset = http(addr, "GET", "/app.js", None).await;
    assert_eq!(asset.status, 200);
    assert_eq!(asset.body_text(), APP_JS);

    assert_eq!(http(addr, "GET", "/missing.js", None).await.status, 404);

    for (method, path) in [
        ("GET", "/api"),
        ("GET", "/api/"),
        ("GET", "/api/probe.txt"),
        ("GET", "/api/v1/probe.txt"),
        ("POST", "/api/probe.txt"),
        ("GET", "/api/v1/unknown"),
        ("GET", "/api/v1/runs/run-1/pairs"),
    ] {
        let response = http(addr, method, path, None).await;
        assert_eq!(
            response.status, 404,
            "{method} {path} must not fall through to static assets"
        );
    }

    let health = http(addr, "GET", "/api/v1/health", None).await;
    assert_health_response(&health);

    let document = http(addr, "GET", "/api/v1/openapi.json", None).await;
    assert_eq!(document.status, 200);
    assert_eq!(document.header("cache-control"), Some("no-store"));
    assert_eq!(document.body_text(), openapi_json());

    let rejected = http(addr, "POST", "/api/v1/health", None).await;
    assert_eq!(rejected.status, 405);
    assert_eq!(rejected.header("allow"), Some("GET"));

    stop(server).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_dir_serves_only_regular_single_link_assets_and_blocks_isolation_escapes() {
    let root = TempDir::new();
    let web = root.join("web");
    fs::create_dir_all(&web).expect("create web directory");
    fs::write(web.join("index.html"), INDEX_HTML).expect("write index.html");
    fs::write(web.join("app.js"), APP_JS).expect("write app.js");

    let outside = root.join("outside");
    fs::create_dir_all(&outside).expect("create outside directory");
    fs::write(outside.join("secret.txt"), "outside-secret").expect("write outside secret");

    symlink(
        outside.join("secret.txt"),
        web.join("leak-link.txt"),
    )
    .expect("create symlink to outside file");
    symlink(&outside, web.join("assets-link")).expect("create symlink to outside directory");
    symlink(web.join("index.html"), web.join("index-link.html"))
        .expect("create symlink to internal file");

    fs::write(web.join("hard-source.txt"), "hard-secret").expect("write hardlink source");
    fs::hard_link(web.join("hard-source.txt"), web.join("hard-link.txt"))
        .expect("create hardlink");

    let reserved = [
        "server.sqlite3",
        "server.sqlite3-wal",
        "server.sqlite3-shm",
        "server.sqlite3-journal",
        "server.sqlite3.bootstrap",
        "server.sqlite3.bootstrap.owner",
        "server.sqlite3.bootstrap-owner",
        "server.sqlite3.bootstrap-pending",
        "other.sqlite3",
        "other.sqlite3-wal",
        "other.bootstrap",
        "other.bootstrap.owner",
        "other.bootstrap-owner",
        "other.bootstrap-pending",
        ".homework-server-staging-1",
    ];
    for name in reserved {
        fs::write(web.join(name), "reserved-internal").expect("write reserved file");
    }
    fs::write(web.join("blob.bin"), b"SQLite format 3\0disguised-database")
        .expect("write disguised SQLite file");

    let (addr, server) = start_router(router_for(Some(web.clone()))).await;

    let index = http(addr, "GET", "/", None).await;
    assert_eq!(index.status, 200);
    assert_eq!(index.body_text(), INDEX_HTML);
    let asset = http(addr, "GET", "/app.js", None).await;
    assert_eq!(asset.status, 200);
    assert_eq!(asset.body_text(), APP_JS);

    for target in [
        "/leak-link.txt",
        "/assets-link/secret.txt",
        "/index-link.html",
        "/hard-source.txt",
        "/hard-link.txt",
    ] {
        let response = http(addr, "GET", target, None).await;
        assert_eq!(response.status, 404, "GET {target} must not serve links");
        assert_response_clean(&response, &["outside-secret", "hard-secret", INDEX_HTML]);
    }

    for name in reserved {
        let response = http(addr, "GET", &format!("/{name}"), None).await;
        assert_eq!(response.status, 404, "GET /{name} must be refused");
        assert_response_clean(&response, &["reserved-internal"]);
    }
    let disguised = http(addr, "GET", "/blob.bin", None).await;
    assert_eq!(disguised.status, 404, "disguised SQLite content must be refused");
    assert_response_clean(&disguised, &["disguised-database"]);

    for target in [
        "/..%2foutside%2fsecret.txt",
        "/%2e%2e/outside/secret.txt",
        "/%2e%2e%2foutside/secret.txt",
        "/assets-link%2fsecret.txt",
        "/..%5coutside%5csecret.txt",
        "/server%2esqlite3",
        "/other%2ebootstrap",
        "/%FF",
        "/index.html%00",
    ] {
        let response = http(addr, "GET", target, None).await;
        assert_eq!(response.status, 404, "GET {target} must be refused");
        assert_response_clean(&response, &["outside-secret", "reserved-internal"]);
    }

    assert_health_response(&http(addr, "GET", "/api/v1/health", None).await);
    assert_eq!(http(addr, "GET", "/api/v1/unknown", None).await.status, 404);
    assert_eq!(http(addr, "GET", "/api/v1/runs/run-1", None).await.status, 404);
    stop(server).await;

    let real_second = root.join("real-second");
    fs::create_dir_all(&real_second).expect("create second real web directory");
    fs::write(real_second.join("index.html"), INDEX_HTML).expect("write second index.html");
    let root_link = root.join("root-link");
    symlink(&real_second, &root_link).expect("create symlinked web root");
    let (addr, server) = start_router(router_for(Some(root_link))).await;
    for target in ["/", "/index.html"] {
        assert_eq!(
            http(addr, "GET", target, None).await.status,
            404,
            "symlinked web root must not serve {target}"
        );
    }
    stop(server).await;

    let missing_web = root.join("missing-web");
    let (addr, server) = start_router(router_for(Some(missing_web))).await;
    for target in ["/", "/index.html", "/missing.js"] {
        assert_eq!(
            http(addr, "GET", target, None).await.status,
            404,
            "absent web dir must not serve {target}"
        );
    }
    assert_health_response(&http(addr, "GET", "/api/v1/health", None).await);
    stop(server).await;
}

#[test]
fn export_cli_writes_only_generated_openapi_json_to_stdout() {
    let stdout = export_openapi_stdout();
    assert_eq!(stdout, openapi_json());
    let parsed: Value = serde_json::from_str(&stdout).expect("stdout is a JSON document");
    assert!(parsed.is_object(), "OpenAPI document must be a JSON object");
    assert!(
        parsed.get("openapi").and_then(Value::as_str).is_some(),
        "OpenAPI document must declare its version"
    );
    assert_eq!(
        parsed
            .get("info")
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str),
        Some("0.3.0"),
        "exported contract version must be 0.3.0"
    );
}

#[test]
fn server_cli_rejects_invalid_flags_and_non_loopback_addresses() {
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "缺少必填参数 --bind"),
        (vec!["--bind"], "--bind 需要提供"),
        (vec!["--bind", "not-an-address"], "无效的 --bind 地址"),
        (vec!["--bind", "localhost:8080"], "无效的 --bind 地址"),
        (vec!["--bind", "127.0.0.1"], "无效的 --bind 地址"),
        (vec!["--bind", "0.0.0.0:8080"], "拒绝非回环"),
        (vec!["--bind=192.168.1.10:8080"], "拒绝非回环"),
        (vec!["--bind", "[::]:8080"], "拒绝非回环"),
        (
            vec!["--bind", "127.0.0.1:0", "--bind", "127.0.0.1:1"],
            "--bind 只能指定一次",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--web-dir", "a", "--web-dir", "b"],
            "--web-dir 只能指定一次",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--web-dir"],
            "--web-dir 需要提供",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--web-dir", ""],
            "--web-dir 路径不能为空",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--db"],
            "--db 需要提供",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--db", ""],
            "--db 路径不能为空",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--db="],
            "--db 路径不能为空",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--db", "a", "--db", "b"],
            "--db 只能指定一次",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--unknown"],
            "未知参数",
        ),
        (
            vec!["token", "provision"],
            "未知参数",
        ),
    ];

    for (args, expected) in &cases {
        let output = run_server(args);
        assert_eq!(output.status.code(), Some(2), "args={args:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
        assert!(
            stderr.contains(*expected),
            "args={args:?}, stderr={stderr:?}"
        );
        assert!(
            stderr.contains(SERVER_USAGE),
            "args={args:?}, stderr={stderr:?}"
        );
        assert!(output.stdout.is_empty(), "args={args:?}");
    }
}

#[test]
fn server_cli_help_prints_usage_and_exits_zero() {
    let cases: &[&[&str]] = &[
        &["--help"][..],
        &["-h"][..],
        &["--bind", "127.0.0.1:0", "--help"][..],
    ];
    for args in cases {
        let output = run_server(args);
        assert_eq!(output.status.code(), Some(0), "args={args:?}");
        assert_eq!(
            String::from_utf8(output.stdout)
                .expect("help stdout UTF-8")
                .trim_end(),
            SERVER_USAGE
        );
        assert!(output.stderr.is_empty(), "args={args:?}");
    }
}

#[test]
fn server_cli_exits_nonzero_when_loopback_port_is_already_bound() {
    let dir = TempDir::new();
    let db = dir.join("server.sqlite3");
    let listener = StdTcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("hold ephemeral loopback port");
    let addr = listener.local_addr().expect("held listener address");
    let bind = addr.to_string();
    let output = run_server(&["--bind", bind.as_str(), "--db", db.to_str().unwrap()]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert!(stderr.contains("绑定"), "stderr={stderr:?}");
    assert!(stderr.contains(&bind), "stderr={stderr:?}");
    assert!(output.stdout.is_empty());
    assert!(!db.exists(), "bind failure must not create the database");
    drop(listener);
}

#[test]
fn server_cli_rejects_web_dir_overlapping_database_paths_before_initialization() {
    let root = TempDir::new();

    let web = root.join("web");
    fs::create_dir_all(&web).expect("create web directory");
    let db = web.join("server.sqlite3");
    let db_text = db.to_string_lossy().into_owned();
    let web_text = web.to_string_lossy().into_owned();
    let output = run_server(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        db_text.as_str(),
        "--web-dir",
        web_text.as_str(),
    ]);
    assert_web_dir_overlap_rejected(output, &[&db, &adjacent_bootstrap(&db)]);

    let default_dir = TempDir::new();
    let web_text = default_dir.path().to_string_lossy().into_owned();
    let output = run_server_in(
        default_dir.path(),
        &["--bind", "127.0.0.1:0", "--web-dir", web_text.as_str()],
    );
    let default_db = default_dir.join("server.sqlite3");
    assert_web_dir_overlap_rejected(output, &[&default_db, &adjacent_bootstrap(&default_db)]);

    let root = TempDir::new();
    let real_web = root.join("real-web");
    fs::create_dir_all(&real_web).expect("create real web directory");
    let linked_web = root.join("linked-web");
    symlink(&real_web, &linked_web).expect("create web directory symlink");
    let db = real_web.join("server.sqlite3");
    let db_text = db.to_string_lossy().into_owned();
    let linked_web_text = linked_web.to_string_lossy().into_owned();
    let output = run_server(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        db_text.as_str(),
        "--web-dir",
        linked_web_text.as_str(),
    ]);
    assert_web_dir_overlap_rejected(output, &[&db, &adjacent_bootstrap(&db)]);

    let root = TempDir::new();
    let real_parent = root.join("real-parent");
    let real_web = real_parent.join("web");
    fs::create_dir_all(&real_web).expect("create real web directory");
    let linked_parent = root.join("linked-parent");
    symlink(&real_parent, &linked_parent).expect("create database parent symlink");
    let db = linked_parent.join("web").join("server.sqlite3");
    let real_db = real_web.join("server.sqlite3");
    let db_text = db.to_string_lossy().into_owned();
    let web_text = real_web.to_string_lossy().into_owned();
    let output = run_server(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        db_text.as_str(),
        "--web-dir",
        web_text.as_str(),
    ]);
    assert_web_dir_overlap_rejected(output, &[&real_db, &adjacent_bootstrap(&real_db)]);

    for (index, suffix) in [
        "-wal",
        "-shm",
        "-journal",
        ".bootstrap",
        ".bootstrap.owner",
    ]
    .into_iter()
    .enumerate()
    {
        let case_name = format!("sidecar-{index}");
        let case = root.join(case_name.as_str());
        fs::create_dir_all(&case).expect("create sidecar case directory");
        let db = case.join("server.sqlite3");
        let web_name = format!("server.sqlite3{suffix}");
        let web = case.join(web_name.as_str());
        fs::create_dir_all(&web).expect("create sidecar web directory");
        let db_text = db.to_string_lossy().into_owned();
        let web_text = web.to_string_lossy().into_owned();
        let output = run_server(&[
            "--bind",
            "127.0.0.1:0",
            "--db",
            db_text.as_str(),
            "--web-dir",
            web_text.as_str(),
        ]);
        let bootstrap = adjacent_bootstrap(&db);
        let forbidden: Vec<&Path> = if suffix == ".bootstrap" {
            vec![db.as_path()]
        } else {
            vec![db.as_path(), bootstrap.as_path()]
        };
        assert_web_dir_overlap_rejected(output, &forbidden);
        if suffix != ".bootstrap" {
            assert!(!bootstrap.exists());
        }
    }
}

#[test]
fn server_cli_rejects_invalid_database_paths_without_disclosing_paths() {
    let dir = TempDir::new();
    let garbage = dir.join("garbage.sqlite3");
    fs::write(&garbage, b"not a server database").expect("write garbage database");
    let dir_text = dir.path().to_string_lossy().into_owned();
    let garbage_text = garbage.to_string_lossy().into_owned();

    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--bind", "127.0.0.1:0", "--db", ":memory:"], ":memory:"),
        (
            vec!["--bind", "127.0.0.1:0", "--db", "file:test.sqlite3"],
            "file:test.sqlite3",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--db", garbage_text.as_str()],
            garbage_text.as_str(),
        ),
    ];

    for (args, forbidden) in &cases {
        let output = run_server(args);
        assert_eq!(output.status.code(), Some(1), "args={args:?}");
        assert!(output.stdout.is_empty(), "args={args:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
        assert!(
            !stderr.trim().is_empty(),
            "args={args:?} must report a sanitized failure"
        );
        assert!(!stderr.contains("SQL"), "args={args:?}, stderr={stderr:?}");
        assert!(!stderr.contains("SQLite"), "args={args:?}, stderr={stderr:?}");
        assert!(!stderr.contains(*forbidden), "args={args:?}, stderr={stderr:?}");
        assert!(!stderr.contains(dir_text.as_str()), "args={args:?}, stderr={stderr:?}");
    }
    assert_eq!(
        fs::read(&garbage).expect("garbage database remains").as_slice(),
        &b"not a server database"[..]
    );
}

fn parse_startup_addr(line: &str) -> Option<SocketAddr> {
    line.split_whitespace().find_map(|token| {
        let candidate = token
            .split_once("http://")
            .map_or(token, |(_, address)| address);
        let candidate = candidate.trim_end_matches(|c: char| matches!(c, ',' | '.' | ';' | ')'));
        candidate.parse::<SocketAddr>().ok()
    })
}

fn spawn_cli_server(
    args: &[&std::ffi::OsStr],
    mut command: Command,
) -> (ChildGuard, SocketAddr, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn server binary");
    let stderr = child.stderr.take().expect("server stderr piped");
    let mut guard = ChildGuard::new(child);
    let (line_tx, line_rx) = mpsc::channel();
    let reader_handle = std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });
    let line = match line_rx.recv_timeout(PROCESS_TIMEOUT) {
        Ok(line) => line,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            guard.stop();
            panic!(
                "server did not announce its listener within {PROCESS_TIMEOUT:?}; killed and reaped"
            );
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            guard.stop();
            panic!("server exited before announcing its listener");
        }
    };
    let addr = parse_startup_addr(&line)
        .unwrap_or_else(|| panic!("startup line contained no socket address: {line:?}"));
    assert!(addr.ip().is_loopback());
    assert_ne!(addr.port(), 0);
    (guard, addr, line_rx, reader_handle)
}

#[test]
fn server_cli_binds_ephemeral_loopback_and_serves_live_routes() {
    let dir = TempDir::new();
    let web = dir.join("web");
    fs::create_dir_all(&web).expect("create temporary web directory");
    fs::write(web.join("index.html"), INDEX_HTML).expect("write index.html");
    let db = dir.join("server.sqlite3");
    let db_text = db.to_string_lossy().into_owned();

    let (mut guard, addr, line_rx, reader_handle) = spawn_cli_server(
        &[
            std::ffi::OsStr::new("--bind"),
            std::ffi::OsStr::new("127.0.0.1:0"),
            std::ffi::OsStr::new("--db"),
            db.as_os_str(),
            std::ffi::OsStr::new("--web-dir"),
            web.as_os_str(),
        ],
        Command::new(server_bin()),
    );

    assert!(db.is_file(), "startup must create the database file");
    let bootstrap_path = PathBuf::from(format!("{db_text}.bootstrap"));
    let metadata = fs::metadata(&bootstrap_path).expect("bootstrap file exists");
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o600,
        "bootstrap file must be mode 0600"
    );
    let password = fs::read_to_string(&bootstrap_path).expect("read bootstrap password");
    assert!(!password.is_empty());
    assert!(password.chars().all(|c| !c.is_whitespace()));

    let index = raw_request(addr, "GET", "/", None);
    assert_eq!(index.status, 200);
    assert_eq!(index.body_text(), INDEX_HTML);

    let health = raw_request(addr, "GET", "/api/v1/health", None);
    assert_health_response(&health);

    let document = raw_request(addr, "GET", "/api/v1/openapi.json", None);
    assert_eq!(document.status, 200);
    assert_eq!(document.header("cache-control"), Some("no-store"));
    assert_eq!(document.body_text(), openapi_json());

    let rejected = raw_request(addr, "POST", "/api/v1/health", None);
    assert_eq!(rejected.status, 405);
    assert_eq!(rejected.header("allow"), Some("GET"));

    let unauthenticated = raw_request(addr, "GET", "/api/v1/auth/me", None);
    assert_eq!(unauthenticated.status, 401);
    assert!(
        unauthenticated
            .header("www-authenticate")
            .is_some_and(|value| value.starts_with("Bearer")),
        "401 must carry WWW-Authenticate: {:?}",
        unauthenticated.header("www-authenticate")
    );

    let login_body = json!({"username": "admin", "password": password.clone()}).to_string();
    let login = raw_request(
        addr,
        "POST",
        "/api/v1/auth/login",
        Some(login_body.as_bytes()),
    );
    assert_eq!(
        login.status,
        200,
        "bootstrap login failed: {}",
        login.body_text()
    );
    let parsed: Value = serde_json::from_slice(&login.body).expect("login response JSON");
    assert_eq!(parsed.get("expires_in").and_then(Value::as_u64), Some(604800));
    let token = parsed
        .get("access_token")
        .and_then(Value::as_str)
        .expect("access_token string");
    assert_eq!(token.len(), 64);
    assert!(token
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    let user = parsed.get("user").and_then(Value::as_object).expect("user");
    assert_eq!(user.len(), 4);
    assert_eq!(user.get("role").and_then(Value::as_str), Some("admin"));
    assert_eq!(user.get("enabled").and_then(Value::as_bool), Some(true));

    let unserved = raw_request(addr, "POST", "/api/v1/runs", None);
    assert_eq!(unserved.status, 404);

    let api_boundary = raw_request(addr, "GET", "/api/", None);
    assert_eq!(api_boundary.status, 404);

    guard.stop();
    let _ = reader_handle.join();
    while let Ok(line) = line_rx.try_recv() {
        assert!(
            !line.contains(password.as_str()),
            "startup output must never contain the bootstrap password"
        );
    }
}

#[test]
fn server_cli_uses_default_database_in_startup_directory() {
    let dir = TempDir::new();
    let (mut guard, _addr, _line_rx, reader_handle) = spawn_cli_server(
        &[
            std::ffi::OsStr::new("--bind"),
            std::ffi::OsStr::new("127.0.0.1:0"),
        ],
        {
            let mut command = Command::new(server_bin());
            command.current_dir(dir.path());
            command
        },
    );
    let default_db = dir.join("server.sqlite3");
    assert!(default_db.is_file(), "default database must be server.sqlite3");
    let bootstrap = dir.join("server.sqlite3.bootstrap");
    let metadata = fs::metadata(&bootstrap).expect("default bootstrap file exists");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    guard.stop();
    let _ = reader_handle.join();
}
