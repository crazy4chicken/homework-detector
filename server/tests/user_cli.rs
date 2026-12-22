use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use homework_server::{dto::LoginRequest, foundation::Store};
use serde_json::{json, Value};

const RUNTIME_USAGE: &str =
    "用法：server --bind <loopback:port> [--db <path>] [--web-dir <path>]";

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let unique = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "homework-server-user-cli-{}-{nanos}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary test directory");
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

fn user_file_args(subcommand: &str, db: &Path, input: &Path) -> Vec<OsString> {
    vec![
        OsString::from("user"),
        OsString::from(subcommand),
        OsString::from("--db"),
        db.as_os_str().to_os_string(),
        input.as_os_str().to_os_string(),
    ]
}

fn user_stdin_args(subcommand: &str, db: &Path) -> Vec<OsString> {
    vec![
        OsString::from("user"),
        OsString::from(subcommand),
        OsString::from("--db"),
        db.as_os_str().to_os_string(),
        OsString::from("-"),
    ]
}

fn list_args(db: &Path) -> Vec<OsString> {
    vec![
        OsString::from("user"),
        OsString::from("list"),
        OsString::from("--db"),
        db.as_os_str().to_os_string(),
    ]
}

fn runtime_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(|arg| OsString::from(*arg)).collect()
}

fn run_server_with_cwd(args: &[OsString], cwd: Option<&Path>, stdin: Option<&[u8]>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_server"));
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().expect("spawn server binary");
    if let Some(bytes) = stdin {
        let mut pipe = child.stdin.take().expect("stdin pipe");
        pipe.write_all(bytes).expect("write stdin");
    }
    child.wait_with_output().expect("wait for server binary")
}

fn run_server(args: &[OsString], stdin: Option<&[u8]>) -> Output {
    run_server_with_cwd(args, None, stdin)
}

fn run_user_file(subcommand: &str, db: &Path, input: &Path) -> Output {
    run_server(&user_file_args(subcommand, db, input), None)
}

fn run_user_stdin(subcommand: &str, db: &Path, payload: &[u8]) -> Output {
    run_server(&user_stdin_args(subcommand, db), Some(payload))
}

fn run_list(db: &Path) -> Output {
    run_server(&list_args(db), None)
}

fn write_json(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, bytes).expect("write input JSON");
    path
}

fn assert_ok(output: &Output) -> String {
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout.clone()).expect("stdout must be UTF-8");
    text.strip_suffix('\n')
        .unwrap_or_else(|| panic!("stdout must end with newline: {text:?}"))
        .to_owned()
}

fn assert_success_with(output: &Output, expected: &str) {
    assert_eq!(assert_ok(output), expected);
}

fn assert_failure(output: &Output, expected_code: i32, expected_stderr: &str) {
    assert_eq!(
        output.status.code(),
        Some(expected_code),
        "stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "failure must not write to stdout: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{expected_stderr}\n"),
        "unexpected stderr"
    );
}

fn assert_no_secret(output: &Output, secret: &str) {
    if secret.is_empty() {
        return;
    }
    for (stream, bytes) in [
        ("stdout", output.stdout.as_slice()),
        ("stderr", output.stderr.as_slice()),
    ] {
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes()),
            "secret leaked to {stream}"
        );
    }
}

fn assert_bytes_exclude(haystack: &[u8], needle: &str, context: &str) {
    if needle.is_empty() {
        return;
    }
    assert!(
        !haystack
            .windows(needle.len())
            .any(|window| window == needle.as_bytes()),
        "{context}"
    );
}

fn parse_user(line: &str) -> Value {
    let value: Value = serde_json::from_str(line).expect("stdout is JSON");
    assert_user_shape(&value);
    value
}

fn assert_user_shape(value: &Value) {
    let object = value.as_object().expect("user must be an object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["enabled", "role", "user_id", "username"]);
    let user_id = object["user_id"].as_str().expect("user_id string");
    assert!(!user_id.is_empty(), "user_id must be non-empty");
    assert!(object["username"].is_string(), "username must be a string");
    let role = object["role"].as_str().expect("role string");
    assert!(role == "admin" || role == "member", "role={role:?}");
    assert!(object["enabled"].is_boolean(), "enabled must be bool");
}

fn assert_user_fields(value: &Value, username: &str, role: &str, enabled: bool) -> String {
    assert_user_shape(value);
    assert_eq!(value["username"], username);
    assert_eq!(value["role"], role);
    assert_eq!(value["enabled"], enabled);
    value["user_id"].as_str().expect("user_id").to_owned()
}

fn parse_users(line: &str) -> Vec<Value> {
    let users: Vec<Value> = serde_json::from_str(line).expect("list stdout is a JSON array");
    for user in &users {
        assert_user_shape(user);
    }
    for pair in users.windows(2) {
        let left = pair[0]["username"].as_str().expect("username");
        let right = pair[1]["username"].as_str().expect("username");
        assert!(left <= right, "users must be sorted by username: {left:?} > {right:?}");
    }
    users
}

fn create_user_stdin(
    db: &Path,
    username: &str,
    password: &str,
    role: &str,
) -> Value {
    let payload = json!({
        "username": username,
        "password": password,
        "role": role
    })
    .to_string();
    let output = run_user_stdin("create", db, payload.as_bytes());
    let line = assert_ok(&output);
    assert_no_secret(&output, password);
    parse_user(&line)
}

fn bootstrap_path(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_os_string();
    path.push(".bootstrap");
    PathBuf::from(path)
}

#[cfg(unix)]
fn assert_private_bootstrap_mode(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)
        .expect("bootstrap file metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "bootstrap file must be mode 0600");
}

#[test]
fn crud_round_trip_via_file_and_stdin() {
    let dir = TempDir::new();
    let db = dir.join("crud.sqlite3");

    let create_payload = json!({
        "username": "alice",
        "password": "alice-pass-1",
        "role": "member"
    });
    let create_file = write_json(
        dir.path(),
        "create.json",
        format!(" \n{create_payload}\n\t").as_bytes(),
    );
    let created = run_user_file("create", &db, &create_file);
    let created_line = assert_ok(&created);
    assert_no_secret(&created, "alice-pass-1");
    let alice = parse_user(&created_line);
    let alice_id = assert_user_fields(&alice, "alice", "member", true);
    assert!(db.is_file(), "create must initialize the database");
    let db_bytes = fs::read(&db).expect("read database");
    assert_bytes_exclude(&db_bytes, "alice-pass-1", "password must not be stored in plaintext");

    let get_file = write_json(
        dir.path(),
        "get.json",
        json!({"user_id": alice_id}).to_string().as_bytes(),
    );
    let fetched = run_user_file("get", &db, &get_file);
    let fetched_line = assert_ok(&fetched);
    assert_eq!(parse_user(&fetched_line), alice);

    let listed = run_list(&db);
    let listed_line = assert_ok(&listed);
    let users = parse_users(&listed_line);
    assert_eq!(
        users
            .iter()
            .filter(|user| user["username"] == "alice")
            .count(),
        1,
        "list must include the created user once"
    );
    assert!(listed_line.contains("alice"));

    let disable_payload = json!({"user_id": alice_id, "enabled": false}).to_string();
    let disabled = run_user_stdin("update", &db, disable_payload.as_bytes());
    let disabled_line = assert_ok(&disabled);
    assert_user_fields(&parse_user(&disabled_line), "alice", "member", false);

    let bob_payload = json!({
        "username": "bob",
        "password": "bob-pass-1",
        "role": "member"
    })
    .to_string();
    let bob_output = run_user_stdin("create", &db, bob_payload.as_bytes());
    let bob_line = assert_ok(&bob_output);
    let bob = parse_user(&bob_line);
    let bob_id = assert_user_fields(&bob, "bob", "member", true);

    let promote = json!({"user_id": bob_id, "role": "admin"}).to_string();
    let promoted = run_user_stdin("update", &db, promote.as_bytes());
    let promoted_line = assert_ok(&promoted);
    assert_user_fields(&parse_user(&promoted_line), "bob", "admin", true);

    let reset_payload = json!({
        "user_id": alice_id,
        "new_password": "alice-pass-2"
    })
    .to_string();
    let reset = run_user_stdin("reset-password", &db, reset_payload.as_bytes());
    assert_success_with(&reset, "password reset");
    assert_no_secret(&reset, "alice-pass-2");

    let delete_file = write_json(
        dir.path(),
        "delete.json",
        json!({"user_id": alice_id}).to_string().as_bytes(),
    );
    let deleted = run_user_file("delete", &db, &delete_file);
    assert_success_with(&deleted, "deleted");

    let missing = run_user_file("get", &db, &get_file);
    assert_failure(&missing, 1, "not_found");

    let recreated = create_user_stdin(&db, "alice", "alice-pass-3", "member");
    let recreated_id = assert_user_fields(&recreated, "alice", "member", true);
    assert_ne!(
        recreated_id, alice_id,
        "physical deletion must retire the previous user_id"
    );

    let duplicate = run_user_stdin(
        "create",
        &db,
        json!({
            "username": "alice",
            "password": "alice-pass-4",
            "role": "member"
        })
        .to_string()
        .as_bytes(),
    );
    assert_failure(&duplicate, 1, "username_taken");
    assert_no_secret(&duplicate, "alice-pass-4");
}

#[test]
fn unicode_credentials_at_domain_boundaries() {
    let dir = TempDir::new();
    let db = dir.join("unicode.sqlite3");

    let username_64 = "é".repeat(64);
    let password_8 = "密码密码密码密码";
    assert_eq!(password_8.chars().count(), 8);
    let unicode = create_user_stdin(&db, &username_64, password_8, "member");
    assert_user_fields(&unicode, &username_64, "member", true);

    let username_65 = "é".repeat(65);
    let too_long_username = run_user_stdin(
        "create",
        &db,
        json!({
            "username": username_65,
            "password": password_8,
            "role": "member"
        })
        .to_string()
        .as_bytes(),
    );
    assert_failure(&too_long_username, 1, "invalid input");

    let password_128 = "p".repeat(128);
    let max_password = create_user_stdin(&db, "max-password", &password_128, "member");
    assert_user_fields(&max_password, "max-password", "member", true);

    let password_129 = "p".repeat(129);
    let too_long_password = run_user_stdin(
        "create",
        &db,
        json!({
            "username": "over-password",
            "password": password_129,
            "role": "member"
        })
        .to_string()
        .as_bytes(),
    );
    assert_failure(&too_long_password, 1, "invalid input");
    assert_no_secret(&too_long_password, &password_129);
}

#[test]
fn strict_closed_json_shape_and_domain_validation() {
    let dir = TempDir::new();
    let marker = "SECRET-PASS-MARKER";
    let valid = json!({
        "username": "valid-user",
        "password": marker,
        "role": "member"
    });
    let long_username = "a".repeat(65);
    let long_password = "b".repeat(129);

    let mut cases: Vec<(String, Vec<u8>)> = vec![
        ("empty.json".to_owned(), Vec::new()),
        ("malformed.json".to_owned(), b"{".to_vec()),
        ("array.json".to_owned(), b"[]".to_vec()),
        ("string.json".to_owned(), b"\"value\"".to_vec()),
        ("number.json".to_owned(), b"7".to_vec()),
        ("null.json".to_owned(), b"null".to_vec()),
        ("nonutf8.json".to_owned(), vec![b'{', 0xff, 0xfe, b'}']),
        (
            "missing-role.json".to_owned(),
            json!({"username": "u", "password": marker}).to_string().into_bytes(),
        ),
        (
            "missing-username.json".to_owned(),
            json!({"password": marker, "role": "member"})
                .to_string()
                .into_bytes(),
        ),
        (
            "missing-password.json".to_owned(),
            json!({"username": "u", "role": "member"})
                .to_string()
                .into_bytes(),
        ),
        (
            "wrong-username-type.json".to_owned(),
            json!({"username": 7, "password": marker, "role": "member"})
                .to_string()
                .into_bytes(),
        ),
        (
            "wrong-password-type.json".to_owned(),
            json!({"username": "u", "password": true, "role": "member"})
                .to_string()
                .into_bytes(),
        ),
        (
            "wrong-role-type.json".to_owned(),
            json!({"username": "u", "password": marker, "role": 7})
                .to_string()
                .into_bytes(),
        ),
        (
            "null-role.json".to_owned(),
            json!({"username": "u", "password": marker, "role": null})
                .to_string()
                .into_bytes(),
        ),
        (
            "unknown-field.json".to_owned(),
            json!({"username": "u", "password": marker, "role": "member", "extra": true})
                .to_string()
                .into_bytes(),
        ),
        (
            "unknown-escaped.json".to_owned(),
            format!(
                "{{\"username\":\"u\",\"password\":\"{marker}\",\"role\":\"member\",\"\\u0065xtra\":true}}"
            )
            .into_bytes(),
        ),
        (
            "duplicate-key.json".to_owned(),
            format!(
                "{{\"username\":\"u\",\"username\":\"v\",\"password\":\"{marker}\",\"role\":\"member\"}}"
            )
            .into_bytes(),
        ),
        (
            "duplicate-escaped.json".to_owned(),
            format!(
                "{{\"username\":\"u\",\"\\u0075sername\":\"v\",\"password\":\"{marker}\",\"role\":\"member\"}}"
            )
            .into_bytes(),
        ),
        (
            "trailing.json".to_owned(),
            format!("{valid} trailing").into_bytes(),
        ),
        (
            "two-objects.json".to_owned(),
            format!("{valid}{valid}").into_bytes(),
        ),
    ];

    for role in ["owner", "Admin", "MEMBER", "member ", ""] {
        cases.push((
            format!("bad-role-{}.json", cases.len()),
            json!({"username": "u", "password": marker, "role": role})
                .to_string()
                .into_bytes(),
        ));
    }
    for username in [
        "",
        " leading",
        "trailing ",
        "has space",
        "has\ttab",
        "has\nnewline",
        "has\rreturn",
        "control\u{0001}char",
        long_username.as_str(),
    ] {
        cases.push((
            format!("bad-username-{}.json", cases.len()),
            json!({"username": username, "password": marker, "role": "member"})
                .to_string()
                .into_bytes(),
        ));
    }
    for password in ["", "1234567", long_password.as_str()] {
        cases.push((
            format!("bad-password-{}.json", cases.len()),
            json!({"username": "u", "password": password, "role": "member"})
                .to_string()
                .into_bytes(),
        ));
    }

    for (index, (name, bytes)) in cases.into_iter().enumerate() {
        let db = dir.join(&format!("invalid-{index}.sqlite3"));
        let input = write_json(dir.path(), &name, &bytes);
        let output = run_user_file("create", &db, &input);
        assert_failure(&output, 1, "invalid input");
        assert!(!db.exists(), "invalid input must not create the database: {name}");
        assert_no_secret(&output, marker);
        assert_no_secret(&output, &db.to_string_lossy());
        assert_no_secret(&output, &input.to_string_lossy());
    }

    let stdin_empty = run_user_stdin("create", &dir.join("stdin-invalid.sqlite3"), b"{}");
    assert_failure(&stdin_empty, 1, "invalid input");
    assert!(!dir.join("stdin-invalid.sqlite3").exists());

    let db = dir.join("update-shape.sqlite3");
    let carol = create_user_stdin(&db, "carol", "carol-pass-1", "member");
    let carol_id = carol["user_id"].as_str().expect("user_id").to_owned();
    let carol_get = write_json(
        dir.path(),
        "carol-get.json",
        json!({"user_id": carol_id}).to_string().as_bytes(),
    );

    let update_cases: Vec<Vec<u8>> = vec![
        json!({"user_id": carol_id}).to_string().into_bytes(),
        json!({"user_id": carol_id, "role": null}).to_string().into_bytes(),
        json!({"user_id": carol_id, "enabled": null}).to_string().into_bytes(),
        json!({"user_id": carol_id, "role": "member", "enabled": null})
            .to_string()
            .into_bytes(),
        json!({"user_id": carol_id, "role": null, "enabled": false})
            .to_string()
            .into_bytes(),
        json!({"user_id": carol_id, "role": "owner"}).to_string().into_bytes(),
        json!({"user_id": carol_id, "enabled": "false"}).to_string().into_bytes(),
        json!({"user_id": carol_id, "enabled": false, "extra": true})
            .to_string()
            .into_bytes(),
        format!("{{\"user_id\":\"{carol_id}\",\"enabled\":false,\"enabled\":true}}").into_bytes(),
        format!("{{\"user_id\":\"{carol_id}\",\"enabled\":false}} trailing").into_bytes(),
        json!({"enabled": false}).to_string().into_bytes(),
        json!({"user_id": 7, "enabled": false}).to_string().into_bytes(),
    ];
    for (index, bytes) in update_cases.iter().enumerate() {
        let input = write_json(dir.path(), &format!("update-invalid-{index}.json"), bytes);
        let output = run_user_file("update", &db, &input);
        assert_failure(&output, 1, "invalid input");
    }
    let after_updates = run_user_file("get", &db, &carol_get);
    assert_eq!(parse_user(&assert_ok(&after_updates)), carol);

    let reset_cases: Vec<Vec<u8>> = vec![
        json!({"user_id": carol_id}).to_string().into_bytes(),
        json!({"new_password": "carol-pass-2"}).to_string().into_bytes(),
        json!({"user_id": carol_id, "new_password": null}).to_string().into_bytes(),
        json!({"user_id": carol_id, "new_password": 7}).to_string().into_bytes(),
        json!({"user_id": carol_id, "new_password": "1234567"}).to_string().into_bytes(),
        json!({"user_id": carol_id, "new_password": "carol-pass-2", "extra": true})
            .to_string()
            .into_bytes(),
        format!("{{\"user_id\":\"{carol_id}\",\"new_password\":\"carol-pass-2\",\"new_password\":\"carol-pass-3\"}}").into_bytes(),
    ];
    for (index, bytes) in reset_cases.iter().enumerate() {
        let input = write_json(dir.path(), &format!("reset-invalid-{index}.json"), bytes);
        let output = run_user_file("reset-password", &db, &input);
        assert_failure(&output, 1, "invalid input");
    }

    let id_cases: Vec<Vec<u8>> = vec![
        b"{}".to_vec(),
        b"{\"user_id\":7}".to_vec(),
        b"{\"user_id\":\"x\",\"extra\":true}".to_vec(),
        b"{\"user_id\":\"x\",\"user_id\":\"y\"}".to_vec(),
        b"{\"user_id\":\"x\"} trailing".to_vec(),
        b"[]".to_vec(),
    ];
    for (index, bytes) in id_cases.iter().enumerate() {
        let input = write_json(dir.path(), &format!("id-invalid-{index}.json"), bytes);
        let get_output = run_user_file("get", &db, &input);
        assert_failure(&get_output, 1, "invalid input");
        let delete_output = run_user_file("delete", &db, &input);
        assert_failure(&delete_output, 1, "invalid input");
    }

    for (subcommand, payload) in [
        ("get", json!({"user_id": "missing-id"})),
        ("update", json!({"user_id": "missing-id", "enabled": false})),
        (
            "reset-password",
            json!({"user_id": "missing-id", "new_password": "new-pass-123"}),
        ),
        ("delete", json!({"user_id": "missing-id"})),
    ] {
        let output = run_user_stdin(subcommand, &db, payload.to_string().as_bytes());
        assert_failure(&output, 1, "not_found");
    }
}

#[test]
fn usage_errors_exit_2_without_touching_the_database() {
    let dir = TempDir::new();
    let db = dir.join("usage.sqlite3");
    let other_db = dir.join("other.sqlite3");
    let input = write_json(
        dir.path(),
        "input.json",
        json!({
            "username": "usage-user",
            "password": "usage-secret-pass",
            "role": "member"
        })
        .to_string()
        .as_bytes(),
    );

    let db_os = db.as_os_str().to_os_string();
    let other_os = other_db.as_os_str().to_os_string();
    let input_os = input.as_os_str().to_os_string();
    let cases: Vec<Vec<OsString>> = vec![
        vec![OsString::from("user")],
        vec![
            OsString::from("user"),
            OsString::from("bogus"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            db_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
            OsString::from("extra"),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            db_os.clone(),
            OsString::from("--unknown"),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            OsString::from("--help"),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            db_os.clone(),
            OsString::from("--db"),
            other_os.clone(),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db="),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            OsString::from(""),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("list"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
        ],
        vec![
            OsString::from("user"),
            OsString::from("list"),
            OsString::from("--db"),
            db_os.clone(),
            OsString::from("-"),
        ],
        vec![
            OsString::from("user"),
            OsString::from("reset_password"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
        ],
    ];

    for args in cases {
        let output = run_server(&args, None);
        assert_failure(&output, 2, "usage error");
        assert_no_secret(&output, "usage-secret-pass");
        assert!(!db.exists(), "usage error must not create a database");
        assert!(!other_db.exists(), "usage error must not create a database");
    }

    let legacy = run_server(
        &vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
        ],
        None,
    );
    assert_eq!(legacy.status.code(), Some(2));
    assert!(legacy.stdout.is_empty());
    let legacy_stderr = String::from_utf8_lossy(&legacy.stderr);
    assert!(legacy_stderr.contains("未知参数"), "stderr={legacy_stderr:?}");
    assert!(legacy_stderr.contains(RUNTIME_USAGE), "stderr={legacy_stderr:?}");
    assert!(!db.exists(), "removed token subcommand must not create a database");
    assert_no_secret(&legacy, "usage-secret-pass");
}

#[test]
fn ordinary_file_rule_rejects_non_regular_inputs() {
    let dir = TempDir::new();
    let payload = json!({
        "username": "file-rule",
        "password": "file-rule-pass",
        "role": "member"
    })
    .to_string();

    let directory_db = dir.join("directory-input.sqlite3");
    let directory = run_user_file("create", &directory_db, dir.path());
    assert_failure(&directory, 1, "invalid input");
    assert!(!directory_db.exists());

    let missing = run_user_file("create", &dir.join("missing.sqlite3"), &dir.join("absent.json"));
    assert_failure(&missing, 1, "invalid input");
    assert!(!dir.join("missing.sqlite3").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let device_db = dir.join("device-input.sqlite3");
        let device = run_user_file("create", &device_db, Path::new("/dev/null"));
        assert_failure(&device, 1, "invalid input");
        assert!(!device_db.exists());

        let fifo = dir.join("input.fifo");
        let status = Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the FIFO input");
        let fifo_db = dir.join("fifo-input.sqlite3");
        let fifo_output = run_user_file("create", &fifo_db, &fifo);
        assert_failure(&fifo_output, 1, "invalid input");
        assert!(!fifo_db.exists());

        let readable = write_json(dir.path(), "readable.json", payload.as_bytes());
        let mut permissions = fs::metadata(&readable)
            .expect("readable input metadata")
            .permissions();
        permissions.set_mode(0o644);
        fs::set_permissions(&readable, permissions).expect("set readable input permissions");
        let link = dir.join("input-link.json");
        symlink(&readable, &link).expect("create input symlink");
        let link_db = dir.join("link-input.sqlite3");
        let linked = run_user_file("create", &link_db, &link);
        let line = assert_ok(&linked);
        assert_user_fields(&parse_user(&line), "file-rule", "member", true);
        assert!(link_db.is_file());
    }
}

#[test]
fn storage_failures_fail_closed_without_disclosing_paths() {
    let dir = TempDir::new();
    let valid_payload = json!({
        "username": "storage-user",
        "password": "storage-secret-pass",
        "role": "member"
    })
    .to_string();

    let absent_db = dir.join("secret-absent-db-marker.sqlite3");
    let create_input = write_json(
        dir.path(),
        "secret-create-input-marker.json",
        valid_payload.as_bytes(),
    );
    let list_absent = run_list(&absent_db);
    assert_failure(&list_absent, 1, "storage error");
    assert!(!absent_db.exists());

    let get_input = write_json(
        dir.path(),
        "secret-get-input-marker.json",
        json!({"user_id": "some-id"}).to_string().as_bytes(),
    );
    for (subcommand, input) in [
        ("get", &get_input),
        ("delete", &get_input),
        (
            "update",
            &write_json(
                dir.path(),
                "secret-update-marker.json",
                json!({"user_id": "some-id", "enabled": false})
                    .to_string()
                    .as_bytes(),
            ),
        ),
        (
            "reset-password",
            &write_json(
                dir.path(),
                "secret-reset-marker.json",
                json!({"user_id": "some-id", "new_password": "storage-new-pass"})
                    .to_string()
                    .as_bytes(),
            ),
        ),
    ] {
        let output = run_user_file(subcommand, &absent_db, input);
        assert_failure(&output, 1, "storage error");
        assert!(!absent_db.exists());
        assert_no_secret(&output, &absent_db.to_string_lossy());
        assert_no_secret(&output, &input.to_string_lossy());
        assert_no_secret(&output, "storage-new-pass");
    }
    let marker_list = run_list(&absent_db);
    assert_no_secret(&marker_list, &absent_db.to_string_lossy());

    let uri_db = dir.join("uri-marker.sqlite3");
    let uri_target = format!("file:{}?mode=memory&cache=shared", uri_db.display());
    for target in [
        OsString::from(":memory:"),
        OsString::from("file::memory:"),
        OsString::from(uri_target),
        OsString::from("FiLe::memory:"),
    ] {
        let args = vec![
            OsString::from("user"),
            OsString::from("create"),
            OsString::from("--db"),
            target,
            create_input.as_os_str().to_os_string(),
        ];
        let output = run_server(&args, None);
        assert_failure(&output, 1, "storage error");
        assert_no_secret(&output, &create_input.to_string_lossy());
        assert_no_secret(&output, "storage-secret-pass");
    }
    assert!(!uri_db.exists(), "URI target must not create a database file");

    let corrupt_db = dir.join("corrupt-marker.sqlite3");
    let corrupt_bytes = b"not a sqlite database";
    fs::write(&corrupt_db, corrupt_bytes).expect("write corrupt database");
    let corrupt_list = run_list(&corrupt_db);
    assert_failure(&corrupt_list, 1, "storage error");
    assert_eq!(
        fs::read(&corrupt_db).expect("read corrupt database"),
        corrupt_bytes,
        "incompatible database must never be rewritten"
    );
    assert_no_secret(&corrupt_list, &corrupt_db.to_string_lossy());

    let corrupt_create = run_user_file("create", &corrupt_db, &create_input);
    assert_failure(&corrupt_create, 1, "storage error");
    assert_eq!(
        fs::read(&corrupt_db).expect("read corrupt database"),
        corrupt_bytes
    );
    assert!(!bootstrap_path(&corrupt_db).exists());

    let directory_db = dir.join("database-directory");
    fs::create_dir_all(&directory_db).expect("create database directory");
    let directory_list = run_list(&directory_db);
    assert_failure(&directory_list, 1, "storage error");
    assert!(directory_db.is_dir());

    let valid_db = dir.join("leak-marker.sqlite3");
    let created = run_user_stdin("create", &valid_db, valid_payload.as_bytes());
    let created_line = assert_ok(&created);
    parse_user(&created_line);
    assert_no_secret(&created, &valid_db.to_string_lossy());
    assert_no_secret(&created, &create_input.to_string_lossy());
    let db_bytes = fs::read(&valid_db).expect("read database");
    assert_bytes_exclude(
        &db_bytes,
        "storage-secret-pass",
        "plaintext password must not be stored",
    );
    assert_bytes_exclude(
        &db_bytes,
        &valid_db.to_string_lossy(),
        "database must not store its own filesystem path",
    );
}

#[test]
fn last_admin_protection_matches_api_semantics() {
    let dir = TempDir::new();
    let db = dir.join("admins.sqlite3");
    let ops = create_user_stdin(&db, "ops-admin", "ops-pass-1", "admin");
    let ops_id = ops["user_id"].as_str().expect("user_id").to_owned();

    let listed = assert_ok(&run_list(&db));
    for user in parse_users(&listed) {
        if user["enabled"] == true && user["role"] == "admin" && user["user_id"] != ops_id {
            let other_id = user["user_id"].as_str().expect("user_id");
            let deleted = run_user_stdin(
                "delete",
                &db,
                json!({"user_id": other_id}).to_string().as_bytes(),
            );
            assert_success_with(&deleted, "deleted");
        }
    }

    for payload in [
        json!({"user_id": ops_id, "enabled": false}),
        json!({"user_id": ops_id, "role": "member"}),
    ] {
        let output = run_user_stdin("update", &db, payload.to_string().as_bytes());
        assert_failure(&output, 1, "last_admin");
    }
    let delete_last = run_user_stdin(
        "delete",
        &db,
        json!({"user_id": ops_id}).to_string().as_bytes(),
    );
    assert_failure(&delete_last, 1, "last_admin");

    let get_ops = run_user_stdin(
        "get",
        &db,
        json!({"user_id": ops_id}).to_string().as_bytes(),
    );
    assert_user_fields(&parse_user(&assert_ok(&get_ops)), "ops-admin", "admin", true);

    let same_role = run_user_stdin(
        "update",
        &db,
        json!({"user_id": ops_id, "role": "admin"}).to_string().as_bytes(),
    );
    assert_user_fields(&parse_user(&assert_ok(&same_role)), "ops-admin", "admin", true);
    let same_enabled = run_user_stdin(
        "update",
        &db,
        json!({"user_id": ops_id, "enabled": true}).to_string().as_bytes(),
    );
    assert_user_fields(
        &parse_user(&assert_ok(&same_enabled)),
        "ops-admin",
        "admin",
        true,
    );

    let second = create_user_stdin(&db, "second-admin", "second-pass-1", "admin");
    let second_id = second["user_id"].as_str().expect("user_id").to_owned();

    let disable_ops = run_user_stdin(
        "update",
        &db,
        json!({"user_id": ops_id, "enabled": false}).to_string().as_bytes(),
    );
    assert_user_fields(
        &parse_user(&assert_ok(&disable_ops)),
        "ops-admin",
        "admin",
        false,
    );

    for payload in [
        json!({"user_id": second_id, "enabled": false}),
        json!({"user_id": second_id, "role": "member"}),
    ] {
        let output = run_user_stdin("update", &db, payload.to_string().as_bytes());
        assert_failure(&output, 1, "last_admin");
    }
    let delete_second = run_user_stdin(
        "delete",
        &db,
        json!({"user_id": second_id}).to_string().as_bytes(),
    );
    assert_failure(&delete_second, 1, "last_admin");

    let enable_ops = run_user_stdin(
        "update",
        &db,
        json!({"user_id": ops_id, "enabled": true}).to_string().as_bytes(),
    );
    assert_user_fields(
        &parse_user(&assert_ok(&enable_ops)),
        "ops-admin",
        "admin",
        true,
    );

    let delete_second = run_user_stdin(
        "delete",
        &db,
        json!({"user_id": second_id}).to_string().as_bytes(),
    );
    assert_success_with(&delete_second, "deleted");

    let delete_ops = run_user_stdin(
        "delete",
        &db,
        json!({"user_id": ops_id}).to_string().as_bytes(),
    );
    assert_failure(&delete_ops, 1, "last_admin");
}

fn login_token(store: &mut Store, username: &str, password: &str) -> Option<String> {
    store
        .login(LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
        })
        .ok()
        .map(|response| response.access_token)
}

#[test]
fn cli_account_changes_invalidate_sessions_and_retire_ids() {
    let dir = TempDir::new();
    let db = dir.join("sessions.sqlite3");
    create_user_stdin(&db, "session-source-admin", "source-admin-pass", "admin");
    let dave = create_user_stdin(&db, "dave", "dave-pass-1", "member");
    let dave_id = dave["user_id"].as_str().expect("user_id").to_owned();

    let mut store = Store::open(&db).expect("open store");
    let token1 = login_token(&mut store, "dave", "dave-pass-1").expect("initial login");
    assert_eq!(
        store.current_user(&token1).expect("current user").username,
        "dave"
    );

    let reset = run_user_stdin(
        "reset-password",
        &db,
        json!({"user_id": dave_id, "new_password": "dave-pass-2"})
            .to_string()
            .as_bytes(),
    );
    assert_success_with(&reset, "password reset");
    let mut store = Store::open(&db).expect("open store");
    assert!(store.current_user(&token1).is_err(), "reset must invalidate sessions");
    assert!(
        login_token(&mut store, "dave", "dave-pass-1").is_none(),
        "old password must stop working"
    );
    let token2 = login_token(&mut store, "dave", "dave-pass-2").expect("login after reset");

    let disable = run_user_stdin(
        "update",
        &db,
        json!({"user_id": dave_id, "enabled": false}).to_string().as_bytes(),
    );
    assert_user_fields(&parse_user(&assert_ok(&disable)), "dave", "member", false);
    let mut store = Store::open(&db).expect("open store");
    assert!(store.current_user(&token2).is_err(), "disable must invalidate sessions");
    assert!(login_token(&mut store, "dave", "dave-pass-2").is_none());

    let enable = run_user_stdin(
        "update",
        &db,
        json!({"user_id": dave_id, "enabled": true}).to_string().as_bytes(),
    );
    assert_user_fields(&parse_user(&assert_ok(&enable)), "dave", "member", true);
    let mut store = Store::open(&db).expect("open store");
    assert!(
        store.current_user(&token2).is_err(),
        "re-enabling must not restore prior sessions"
    );
    let token3 = login_token(&mut store, "dave", "dave-pass-2").expect("login after enable");

    let promote = run_user_stdin(
        "update",
        &db,
        json!({"user_id": dave_id, "role": "admin"}).to_string().as_bytes(),
    );
    assert_user_fields(&parse_user(&assert_ok(&promote)), "dave", "admin", true);
    let mut store = Store::open(&db).expect("open store");
    assert!(store.current_user(&token3).is_err(), "role change must invalidate sessions");
    let token4 = login_token(&mut store, "dave", "dave-pass-2").expect("login after role change");

    let delete = run_user_stdin(
        "delete",
        &db,
        json!({"user_id": dave_id}).to_string().as_bytes(),
    );
    assert_success_with(&delete, "deleted");
    let mut store = Store::open(&db).expect("open store");
    assert!(store.current_user(&token4).is_err(), "deletion must invalidate sessions");
    assert!(login_token(&mut store, "dave", "dave-pass-2").is_none());

    let reused = create_user_stdin(&db, "dave", "dave-pass-3", "member");
    let reused_id = reused["user_id"].as_str().expect("user_id").to_owned();
    assert_ne!(reused_id, dave_id, "user_id is never reused");
    let old_get = run_user_stdin(
        "get",
        &db,
        json!({"user_id": dave_id}).to_string().as_bytes(),
    );
    assert_failure(&old_get, 1, "not_found");
    let mut store = Store::open(&db).expect("open store");
    assert!(login_token(&mut store, "dave", "dave-pass-2").is_none());
    let token5 = login_token(&mut store, "dave", "dave-pass-3").expect("reused login");
    let current = store.current_user(&token5).expect("current user");
    assert_eq!(current.user_id, reused_id);
    assert_eq!(current.username, "dave");
}

#[test]
fn bootstrap_file_is_private_removed_on_reset_and_delete() {
    let dir = TempDir::new();
    let db = dir.join("bootstrap-reset.sqlite3");
    let created = run_user_stdin(
        "create",
        &db,
        json!({
            "username": "member-boot",
            "password": "member-boot-pass",
            "role": "member"
        })
        .to_string()
        .as_bytes(),
    );
    let created_line = assert_ok(&created);
    parse_user(&created_line);

    let bootstrap = bootstrap_path(&db);
    assert!(bootstrap.is_file(), "fresh database must create <db>.bootstrap");
    #[cfg(unix)]
    assert_private_bootstrap_mode(&bootstrap);
    let bootstrap_bytes = fs::read(&bootstrap).expect("read bootstrap file");
    let bootstrap_password = String::from_utf8(bootstrap_bytes.clone())
        .expect("bootstrap password must be UTF-8");
    assert!(
        bootstrap_password.chars().count() >= 8,
        "bootstrap password must satisfy the password domain"
    );
    assert!(
        !bootstrap_password.contains('\n') && !bootstrap_password.contains('\r'),
        "bootstrap file must contain only the password"
    );
    assert_no_secret(&created, &bootstrap_password);
    let db_bytes = fs::read(&db).expect("read database");
    assert_bytes_exclude(
        &db_bytes,
        &bootstrap_password,
        "bootstrap password must not be stored in plaintext",
    );

    let users = parse_users(&assert_ok(&run_list(&db)));
    let bootstrap_admin = users
        .iter()
        .find(|user| {
            user["role"] == "admin" && user["enabled"] == true && user["username"] != "member-boot"
        })
        .cloned()
        .expect("fresh database must bootstrap an enabled administrator");
    let admin_id = bootstrap_admin["user_id"].as_str().expect("user_id");

    let before_restart = fs::read(&bootstrap).expect("read bootstrap before restart");
    let restarted = run_list(&db);
    assert_ok(&restarted);
    assert_eq!(
        fs::read(&bootstrap).expect("read bootstrap after restart"),
        before_restart,
        "existing bootstrap file must not be rewritten"
    );
    #[cfg(unix)]
    assert_private_bootstrap_mode(&bootstrap);

    let reset = run_user_stdin(
        "reset-password",
        &db,
        json!({"user_id": admin_id, "new_password": "bootstrap-new-pass-1"})
            .to_string()
            .as_bytes(),
    );
    assert_success_with(&reset, "password reset");
    assert_no_secret(&reset, &bootstrap_password);
    assert_no_secret(&reset, "bootstrap-new-pass-1");
    assert!(
        !bootstrap.exists(),
        "resetting the bootstrap administrator password must remove the bootstrap file"
    );

    let db2 = dir.join("bootstrap-delete.sqlite3");
    let admin2 = create_user_stdin(&db2, "operator-admin-2", "operator-pass-2", "admin");
    let bootstrap2 = bootstrap_path(&db2);
    assert!(bootstrap2.is_file());
    let users2 = parse_users(&assert_ok(&run_list(&db2)));
    let bootstrap_admin2 = users2
        .iter()
        .find(|user| {
            user["role"] == "admin"
                && user["enabled"] == true
                && user["user_id"] != admin2["user_id"]
        })
        .cloned()
        .expect("fresh database must bootstrap a distinct administrator");
    let admin2_to_delete = bootstrap_admin2["user_id"].as_str().expect("user_id");
    let deleted = run_user_stdin(
        "delete",
        &db2,
        json!({"user_id": admin2_to_delete}).to_string().as_bytes(),
    );
    assert_success_with(&deleted, "deleted");
    assert!(
        !bootstrap2.exists(),
        "deleting the bootstrap administrator must remove the bootstrap file"
    );
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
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

fn parse_startup_addr(line: &str) -> Option<SocketAddr> {
    line.split_whitespace()
        .find_map(|token| token.strip_prefix("http://"))
        .and_then(|address| address.parse().ok())
}

fn spawn_server(args: &[OsString], current_dir: Option<&Path>) -> (ChildGuard, SocketAddr) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_server"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(current_dir) = current_dir {
        command.current_dir(current_dir);
    }
    let mut child = command.spawn().expect("spawn server binary");
    let stderr = child.stderr.take().expect("server stderr piped");
    let mut guard = ChildGuard { child: Some(child) };
    let (line_tx, line_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut first = true;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if first {
                        let _ = line_tx.send(line);
                        first = false;
                    }
                }
            }
        }
    });
    let line = match line_rx.recv_timeout(Duration::from_secs(20)) {
        Ok(line) => line,
        Err(_) => {
            guard.stop();
            panic!("server did not announce its listener");
        }
    };
    let addr = match parse_startup_addr(&line) {
        Some(addr) => addr,
        None => {
            guard.stop();
            panic!("startup line contained no socket address: {line:?}");
        }
    };
    (guard, addr)
}

fn http_get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .expect("set write timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .expect("write HTTP request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("read HTTP response");
    let status = response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, response)
}

#[test]
fn runtime_cli_help_and_db_flag_errors_use_updated_usage() {
    let help = run_server(&runtime_args(&["--help"]), None);
    assert_eq!(help.status.code(), Some(0));
    assert!(help.stderr.is_empty());
    assert_eq!(
        String::from_utf8(help.stdout).expect("help UTF-8").trim_end(),
        RUNTIME_USAGE
    );

    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--bind", "127.0.0.1:0", "--db"], "--db 需要提供"),
        (vec!["--bind", "127.0.0.1:0", "--db="], "--db 路径不能为空"),
        (vec!["--bind", "127.0.0.1:0", "--db", ""], "--db 路径不能为空"),
        (
            vec!["--bind", "127.0.0.1:0", "--db", "a", "--db", "b"],
            "--db 只能指定一次",
        ),
    ];
    for (args, expected) in cases {
        let output = run_server(&runtime_args(&args), None);
        assert_eq!(output.status.code(), Some(2), "args={args:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "args={args:?}, stderr={stderr:?}");
        assert!(stderr.contains(RUNTIME_USAGE), "args={args:?}, stderr={stderr:?}");
    }
}

#[test]
fn serve_uses_db_flag_initializes_bootstrap_and_serves_health() {
    let dir = TempDir::new();
    let db = dir.join("serve.sqlite3");
    let db_text = db.to_string_lossy().into_owned();
    let args = runtime_args(&["--bind", "127.0.0.1:0", "--db", &db_text]);

    let (mut guard, addr) = spawn_server(&args, None);
    assert!(db.is_file(), "serve must initialize the --db database");
    let bootstrap = bootstrap_path(&db);
    assert!(bootstrap.is_file(), "serve must create the adjacent bootstrap file");
    #[cfg(unix)]
    assert_private_bootstrap_mode(&bootstrap);
    let bootstrap_contents = fs::read(&bootstrap).expect("read bootstrap file");
    assert!(!bootstrap_contents.is_empty());
    let (status, response) = http_get(addr, "/api/v1/health");
    assert_eq!(status, 200, "response={response}");
    assert!(response.contains("\"status\":\"ok\""), "response={response}");
    guard.stop();
    drop(guard);

    let (mut guard, addr) = spawn_server(&args, None);
    assert_eq!(
        fs::read(&bootstrap).expect("read bootstrap after restart"),
        bootstrap_contents,
        "restart on an existing database must not reset the bootstrap file"
    );
    #[cfg(unix)]
    assert_private_bootstrap_mode(&bootstrap);
    let (status, _) = http_get(addr, "/api/v1/health");
    assert_eq!(status, 200);
    guard.stop();

    let default_dir = TempDir::new();
    let (mut guard, addr) = spawn_server(&runtime_args(&["--bind", "127.0.0.1:0"]), Some(default_dir.path()));
    let default_db = default_dir.join("server.sqlite3");
    assert!(
        default_db.is_file(),
        "serve without --db must create server.sqlite3 in the startup directory"
    );
    assert!(bootstrap_path(&default_db).is_file());
    let (status, _) = http_get(addr, "/api/v1/health");
    assert_eq!(status, 200);
    guard.stop();
}

#[test]
fn serve_preflight_rejects_web_dir_overlapping_database_artifacts() {
    let dir = TempDir::new();

    let web = dir.join("web-contained");
    fs::create_dir_all(&web).expect("create web directory");
    let db_in_web = web.join("server.sqlite3");
    let args = runtime_args(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        db_in_web.to_str().expect("db path UTF-8"),
        "--web-dir",
        web.to_str().expect("web path UTF-8"),
    ]);
    let output = run_server(&args, None);
    assert_failure(&output, 1, "配置无效");
    assert!(!db_in_web.exists(), "conflicting web-dir must not create db");
    assert!(!bootstrap_path(&db_in_web).exists());
    assert_no_secret(&output, &db_in_web.to_string_lossy());
    assert_no_secret(&output, &web.to_string_lossy());

    let cwd_dir = TempDir::new();
    let cwd_text = cwd_dir.path().to_str().expect("cwd path UTF-8");
    let output = run_server_with_cwd(
        &runtime_args(&["--bind", "127.0.0.1:0", "--web-dir", cwd_text]),
        Some(cwd_dir.path()),
        None,
    );
    assert_failure(&output, 1, "配置无效");
    assert!(
        !cwd_dir.join("server.sqlite3").exists(),
        "default database conflicting with web-dir must not be created"
    );
    assert!(!cwd_dir.join("server.sqlite3.bootstrap").exists());

    for suffix in [
        "-wal",
        "-shm",
        "-journal",
        ".bootstrap",
        ".bootstrap.owner",
        ".bootstrap-owner",
        ".bootstrap-pending",
    ] {
        let name: String = suffix
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let base_db = dir.join(&format!("sidecar-{name}.sqlite3"));
        let sidecar = {
            let mut os = base_db.as_os_str().to_os_string();
            os.push(suffix);
            PathBuf::from(os)
        };
        fs::create_dir_all(&sidecar).expect("create directory at sidecar path");
        let args = runtime_args(&[
            "--bind",
            "127.0.0.1:0",
            "--db",
            base_db.to_str().expect("db path UTF-8"),
            "--web-dir",
            sidecar.to_str().expect("sidecar path UTF-8"),
        ]);
        let output = run_server(&args, None);
        assert_failure(&output, 1, "配置无效");
        assert!(!base_db.exists());
        assert!(sidecar.is_dir(), "preflight must not remove web directory");
    }

    let lexical_web = dir.join("lexical-web");
    fs::create_dir_all(&lexical_web).expect("create lexical web directory");
    let lexical_db = lexical_web.join("..").join("lexical-web").join("db.sqlite3");
    let args = runtime_args(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        lexical_db.to_str().expect("db path UTF-8"),
        "--web-dir",
        lexical_web.to_str().expect("web path UTF-8"),
    ]);
    let output = run_server(&args, None);
    assert_failure(&output, 1, "配置无效");
    assert!(!lexical_web.join("db.sqlite3").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let real_web = dir.join("real-web");
        fs::create_dir_all(&real_web).expect("create real web directory");
        let link_web = dir.join("link-web");
        symlink(&real_web, &link_web).expect("symlink web directory");
        let contained_db = real_web.join("contained.sqlite3");
        let args = runtime_args(&[
            "--bind",
            "127.0.0.1:0",
            "--db",
            contained_db.to_str().expect("db path UTF-8"),
            "--web-dir",
            link_web.to_str().expect("web path UTF-8"),
        ]);
        let output = run_server(&args, None);
        assert_failure(&output, 1, "配置无效");
        assert!(!contained_db.exists());

        let canonical_web = dir.join("canonical-web");
        fs::create_dir_all(&canonical_web).expect("create canonical web directory");
        let link_parent = dir.join("link-parent");
        symlink(&canonical_web, &link_parent).expect("symlink database parent");
        let nested_db = link_parent.join("nested.sqlite3");
        let args = runtime_args(&[
            "--bind",
            "127.0.0.1:0",
            "--db",
            nested_db.to_str().expect("db path UTF-8"),
            "--web-dir",
            canonical_web.to_str().expect("web path UTF-8"),
        ]);
        let output = run_server(&args, None);
        assert_failure(&output, 1, "配置无效");
        assert!(!canonical_web.join("nested.sqlite3").exists());
    }

    let ok_db = dir.join("ok.sqlite3");
    let ok_web = dir.join("ok-web");
    fs::create_dir_all(&ok_web).expect("create disjoint web directory");
    fs::write(ok_web.join("index.html"), "<html></html>").expect("write web asset");
    let args = runtime_args(&[
        "--bind",
        "127.0.0.1:0",
        "--db",
        ok_db.to_str().expect("db path UTF-8"),
        "--web-dir",
        ok_web.to_str().expect("web path UTF-8"),
    ]);
    let (mut guard, addr) = spawn_server(&args, None);
    let (status, response) = http_get(addr, "/api/v1/health");
    assert_eq!(status, 200, "response={response}");
    guard.stop();
    assert!(ok_db.is_file());
}

#[test]
fn serve_rejects_invalid_database_targets_without_touching_them() {
    let dir = TempDir::new();
    for target in [":memory:", "file::memory:", "FiLe::memory:"] {
        let output = run_server(
            &runtime_args(&["--bind", "127.0.0.1:0", "--db", target]),
            None,
        );
        assert_failure(&output, 1, "数据库初始化失败");
    }

    let corrupt_db = dir.join("serve-corrupt-marker.sqlite3");
    let corrupt_bytes = b"not a sqlite database";
    fs::write(&corrupt_db, corrupt_bytes).expect("write corrupt database");
    let db_text = corrupt_db.to_string_lossy().into_owned();
    let output = run_server(
        &runtime_args(&["--bind", "127.0.0.1:0", "--db", &db_text]),
        None,
    );
    assert_failure(&output, 1, "数据库初始化失败");
    assert_no_secret(&output, &db_text);
    assert_eq!(
        fs::read(&corrupt_db).expect("read corrupt database"),
        corrupt_bytes,
        "serve must never rewrite an incompatible database"
    );
    assert!(!bootstrap_path(&corrupt_db).exists());
}
