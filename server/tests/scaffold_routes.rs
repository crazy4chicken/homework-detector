use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener as StdTcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::Router;
use homework_server::{openapi, openapi_json, router};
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

struct TempWebDir {
    path: PathBuf,
}

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

impl TempWebDir {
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
}

impl Drop for TempWebDir {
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

fn assert_health_response(response: &HttpResponse) {
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let parsed: Value = serde_json::from_slice(&response.body).expect("health body JSON");
    let object = parsed.as_object().expect("health body object");
    assert_eq!(object.len(), 1);
    assert_eq!(parsed, json!({"status": "ok"}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_route_returns_exact_documented_json() {
    let (addr, server) = start_router(router(None)).await;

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
        serde_json::from_str::<Value>(&generated).expect("generator JSON"),
        export_json
    );

    let (addr, server) = start_router(router(None)).await;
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
    let (addr, server) = start_router(router(None)).await;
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
async fn contract_only_and_unknown_routes_return_404() {
    let (addr, server) = start_router(router(None)).await;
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
    let web = TempWebDir::new();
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

    let (addr, server) = start_router(router(None)).await;
    assert_eq!(http(addr, "GET", "/", None).await.status, 404);
    assert_eq!(http(addr, "GET", "/index.html", None).await.status, 404);
    assert_eq!(http(addr, "GET", "/app.js", None).await.status, 404);
    stop(server).await;

    let (addr, server) = start_router(router(Some(web.path().to_path_buf()))).await;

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
            vec!["--bind", "127.0.0.1:0", "--db-key-file", "key"],
            "未知参数",
        ),
        (
            vec!["--bind", "127.0.0.1:0", "--unknown"],
            "未知参数",
        ),
    ];

    for (args, expected) in &cases {
        let output = run_server(args);
        assert_eq!(output.status.code(), Some(2), "args={args:?}");
        let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
        assert!(
            stderr.contains(expected),
            "args={args:?}, stderr={stderr:?}"
        );
        assert!(
            stderr.contains("用法：server --bind <loopback:port> [--web-dir <path>]"),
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
            "用法：server --bind <loopback:port> [--web-dir <path>]"
        );
        assert!(output.stderr.is_empty(), "args={args:?}");
    }
}

#[test]
fn server_cli_exits_nonzero_when_loopback_port_is_already_bound() {
    let listener = StdTcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("hold ephemeral loopback port");
    let addr = listener.local_addr().expect("held listener address");
    let bind = addr.to_string();
    let output = run_server(&["--bind", bind.as_str()]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");
    assert!(stderr.contains("绑定"), "stderr={stderr:?}");
    assert!(stderr.contains(&bind), "stderr={stderr:?}");
    assert!(output.stdout.is_empty());
    drop(listener);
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

#[test]
fn server_cli_binds_ephemeral_loopback_and_serves_live_routes() {
    let web = TempWebDir::new();
    fs::write(web.path().join("index.html"), INDEX_HTML).expect("write index.html");

    let mut child = Command::new(server_bin())
        .arg("--bind")
        .arg("127.0.0.1:0")
        .arg("--web-dir")
        .arg(web.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn server binary");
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

    let unserved = raw_request(addr, "POST", "/api/v1/runs", None);
    assert_eq!(unserved.status, 404);

    let api_boundary = raw_request(addr, "GET", "/api/", None);
    assert_eq!(api_boundary.status, 404);

    guard.stop();
    let _ = reader_handle.join();
}
