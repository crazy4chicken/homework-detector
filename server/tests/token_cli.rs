use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const TOKEN_A: &str = concat!(
    "0123456789abcdef",
    "0123456789abcdef",
    "0123456789abcdef",
    "0123456789abcdef"
);
const TOKEN_B: &str = concat!(
    "fedcba9876543210",
    "fedcba9876543210",
    "fedcba9876543210",
    "fedcba9876543210"
);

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
            "homework-server-token-cli-{}-{nanos}-{unique}",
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

fn provision_with(
    token: &str,
    principal: &str,
    roles: serde_json::Value,
    scopes: serde_json::Value,
) -> Vec<u8> {
    serde_json::json!({
        "token": token,
        "principal_id": principal,
        "roles": roles,
        "scopes": scopes
    })
    .to_string()
    .into_bytes()
}

fn provision_json(token: &str, principal: &str) -> Vec<u8> {
    provision_with(
        token,
        principal,
        serde_json::json!(["run_submitter", "reviewer"]),
        serde_json::json!([
            {"assignment_id": "assignment-1", "cohort_id": "cohort-1"},
            {"assignment_id": "assignment-2", "cohort_id": "cohort-2"}
        ]),
    )
}

fn revoke_json(token: &str) -> Vec<u8> {
    serde_json::json!({"token": token}).to_string().into_bytes()
}

fn token_args(subcommand: &str, db: &Path, input: &Path) -> Vec<OsString> {
    vec![
        OsString::from("token"),
        OsString::from(subcommand),
        OsString::from("--db"),
        db.as_os_str().to_os_string(),
        input.as_os_str().to_os_string(),
    ]
}

fn run_server(args: &[OsString], stdin: Option<&[u8]>) -> Output {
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
    let mut child = command.spawn().expect("spawn server binary");
    if let Some(bytes) = stdin {
        let mut pipe = child.stdin.take().expect("stdin pipe");
        pipe.write_all(bytes).expect("write stdin");
    }
    child.wait_with_output().expect("wait for server binary")
}

fn assert_success(output: &Output, acknowledgement: &str) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, format!("{acknowledgement}\n").into_bytes());
    assert!(
        output.stderr.is_empty(),
        "stderr={:?}",
        String::from_utf8_lossy(&output.stderr)
    );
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
        output.stderr,
        format!("{expected_stderr}\n").into_bytes(),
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

fn assert_directory_excludes(db_dir: &Path, secret: &str) {
    for entry in fs::read_dir(db_dir).expect("read database directory") {
        let path = entry.expect("database directory entry").path();
        if path.is_file() {
            let bytes = fs::read(&path).expect("read database file");
            assert_bytes_exclude(&bytes, secret, "raw token must not be stored in database");
        }
    }
}

#[test]
fn provision_file_persists_and_rejects_reuse() {
    let dir = TempDir::new();
    let db_dir = dir.join("db");
    fs::create_dir_all(&db_dir).expect("create database directory");
    let db = db_dir.join("tokens.sqlite");
    let input = dir.join("provision.json");
    fs::write(&input, provision_json(TOKEN_A, "principal-alpha")).expect("write provision input");

    let args = token_args("provision", &db, &input);
    let first = run_server(&args, None);
    assert_success(&first, "provisioned");
    assert!(db.is_file(), "provision must create the database");
    assert_no_secret(&first, TOKEN_A);
    assert_directory_excludes(&db_dir, TOKEN_A);

    let duplicate = run_server(&args, None);
    assert_failure(&duplicate, 1, "token exists");
    assert_no_secret(&duplicate, TOKEN_A);

    let revoke_input = dir.join("revoke.json");
    fs::write(&revoke_input, revoke_json(TOKEN_A)).expect("write revoke input");
    let revoke_args = token_args("revoke", &db, &revoke_input);
    let revoked = run_server(&revoke_args, None);
    assert_success(&revoked, "revoked");
    assert_no_secret(&revoked, TOKEN_A);
    assert_directory_excludes(&db_dir, TOKEN_A);

    let revoked_again = run_server(&revoke_args, None);
    assert_success(&revoked_again, "revoked");

    let reuse = run_server(&args, None);
    assert_failure(&reuse, 1, "token exists");
}

#[test]
fn provision_and_revoke_from_stdin() {
    let dir = TempDir::new();
    let db = dir.join("stdin.sqlite");
    let provision_args = token_args("provision", &db, Path::new("-"));
    let payload = provision_json(TOKEN_A, "principal-stdin");

    let provisioned = run_server(&provision_args, Some(&payload));
    assert_success(&provisioned, "provisioned");
    assert_no_secret(&provisioned, TOKEN_A);
    assert_no_secret(&provisioned, "principal-stdin");

    let revoke_args = token_args("revoke", &db, Path::new("-"));
    let revoked = run_server(&revoke_args, Some(&revoke_json(TOKEN_A)));
    assert_success(&revoked, "revoked");
    assert_no_secret(&revoked, TOKEN_A);

    let again = run_server(&provision_args, Some(&payload));
    assert_failure(&again, 1, "token exists");
}

#[test]
fn usage_errors_exit_2_with_sanitized_message() {
    let dir = TempDir::new();
    let db = dir.join("usage.sqlite");
    let other_db = dir.join("other.sqlite");
    let input = dir.join("input.json");
    fs::write(&input, provision_json(TOKEN_A, "principal-usage")).expect("write input");

    let db_os = db.as_os_str().to_os_string();
    let input_os = input.as_os_str().to_os_string();
    let cases: Vec<Vec<OsString>> = vec![
        vec![OsString::from("token")],
        vec![
            OsString::from("token"),
            OsString::from("bogus"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            input_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            db_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            db_os.clone(),
            input_os.clone(),
            OsString::from("extra"),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            db_os.clone(),
            OsString::from("--unknown"),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            OsString::from("--help"),
            input_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            db_os.clone(),
            OsString::from("--db"),
            other_db.as_os_str().to_os_string(),
            input_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db="),
            input_os.clone(),
        ],
        vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            OsString::from(""),
            input_os.clone(),
        ],
    ];

    for args in cases {
        let output = run_server(&args, None);
        assert_failure(&output, 2, "usage error");
        assert_no_secret(&output, TOKEN_A);
        assert_no_secret(&output, "principal-usage");
        assert!(!db.exists(), "usage error must not create a database");
        assert!(!other_db.exists(), "usage error must not create a database");
    }
}

#[test]
fn invalid_inputs_exit_1_without_creating_database() {
    let dir = TempDir::new();
    let valid = String::from_utf8(provision_json(TOKEN_A, "principal-valid"))
        .expect("provision JSON is UTF-8");
    let token_a_field = format!("\"token\":\"{TOKEN_A}\",");
    let token_b_field = format!("\"token\":\"{TOKEN_B}\",");
    let duplicate_key_json = [
        "{",
        token_a_field.as_str(),
        token_b_field.as_str(),
        "\"principal_id\":\"principal-dup\",",
        "\"roles\":[\"reviewer\"],",
        "\"scopes\":[{\"assignment_id\":\"assignment-1\",\"cohort_id\":\"cohort-1\"}]",
        "}",
    ]
    .join("");
    let unknown_field_json = [
        "{",
        token_a_field.as_str(),
        "\"principal_id\":\"principal-unknown\",",
        "\"roles\":[\"reviewer\"],",
        "\"scopes\":[{\"assignment_id\":\"assignment-1\",\"cohort_id\":\"cohort-1\"}],",
        "\"extra\":true",
        "}",
    ]
    .join("");
    let trailing_json = format!("{valid} trailing");
    let uppercase_token = TOKEN_A.to_ascii_uppercase();
    let short_token = &TOKEN_A[..63];
    let valid_scopes =
        serde_json::json!([{"assignment_id": "assignment-1", "cohort_id": "cohort-1"}]);
    let valid_roles = serde_json::json!(["reviewer"]);
    let mut invalid_cases: Vec<(String, Vec<u8>)> = vec![
        ("empty.json".to_owned(), Vec::new()),
        ("malformed.json".to_owned(), vec![b'{']),
        ("array.json".to_owned(), b"[]".to_vec()),
        ("string.json".to_owned(), b"\"value\"".to_vec()),
        ("duplicate.json".to_owned(), duplicate_key_json.into_bytes()),
        ("unknown.json".to_owned(), unknown_field_json.into_bytes()),
        ("trailing.json".to_owned(), trailing_json.into_bytes()),
        (
            "uppercase.json".to_owned(),
            provision_json(&uppercase_token, "p"),
        ),
        ("short.json".to_owned(), provision_json(short_token, "p")),
        ("nonutf8.json".to_owned(), vec![b'{', 0xff, 0xfe, b'}']),
        (
            "positional-provision.json".to_owned(),
            format!("[\"{TOKEN_A}\",\"principal\",[\"reviewer\"],{valid_scopes}]").into_bytes(),
        ),
        (
            "positional-scope.json".to_owned(),
            provision_with(
                TOKEN_A,
                "principal",
                valid_roles.clone(),
                serde_json::json!([["assignment-1", "cohort-1"]]),
            ),
        ),
        (
            "escaped-duplicate.json".to_owned(),
            format!(
                "{{\"token\":\"{TOKEN_A}\",\"tok\\u0065n\":\"{TOKEN_A}\",\"principal_id\":\"principal\",\"roles\":[\"reviewer\"],\"scopes\":{valid_scopes}}}"
            )
            .into_bytes(),
        ),
        (
            "escaped-unknown.json".to_owned(),
            format!(
                "{{\"token\":\"{TOKEN_A}\",\"principal_id\":\"principal\",\"roles\":[\"reviewer\"],\"scopes\":{valid_scopes},\"\\u0065xtra\":true}}"
            )
            .into_bytes(),
        ),
        (
            "escaped-scope.json".to_owned(),
            format!(
                "{{\"token\":\"{TOKEN_A}\",\"principal_id\":\"principal\",\"roles\":[\"reviewer\"],\"scopes\":[{{\"assignment_id\":\"assignment-1\",\"assignment_\\u0069d\":\"assignment-2\",\"cohort_id\":\"cohort-1\"}}]}}"
            )
            .into_bytes(),
        ),
    ];

    let bad_role_shapes = [
        serde_json::json!([]),
        serde_json::json!(null),
        serde_json::json!("reviewer"),
        serde_json::json!({"reviewer": null}),
        serde_json::json!({"run_submitter": null}),
        serde_json::json!([{"run_submitter": null}]),
        serde_json::json!([{"reviewer": null}]),
        serde_json::json!([{"Reviewer": null}]),
        serde_json::json!([{"run_submitter": []}]),
        serde_json::json!([["reviewer"]]),
        serde_json::json!(["Reviewer"]),
        serde_json::json!([7]),
        serde_json::json!([null]),
        serde_json::json!(["reviewer", "reviewer"]),
        serde_json::json!(["admin"]),
    ];
    for (index, roles) in bad_role_shapes.into_iter().enumerate() {
        invalid_cases.push((
            format!("bad-role-{index}.json"),
            provision_with(TOKEN_A, "principal-role", roles, valid_scopes.clone()),
        ));
    }

    let bad_scope_shapes = [
        serde_json::json!([]),
        serde_json::json!(null),
        serde_json::json!(true),
        serde_json::json!("assignment-1"),
        serde_json::json!({}),
        serde_json::json!([{"assignment_id": "assignment-1"}]),
        serde_json::json!([{"cohort_id": "cohort-1"}]),
        serde_json::json!([{"assignment_id": "assignment-1", "cohort_id": "cohort-1", "extra": true}]),
        serde_json::json!([["assignment-1", "cohort-1"]]),
        serde_json::json!([
            {"assignment_id": "assignment-1", "cohort_id": "cohort-1"},
            {"assignment_id": "assignment-1", "cohort_id": "cohort-1"}
        ]),
        serde_json::json!([{"assignment_id": "", "cohort_id": "cohort-1"}]),
        serde_json::json!([{"assignment_id": "assignment-1", "cohort_id": ""}]),
        serde_json::json!([{"assignment_id": 7, "cohort_id": "cohort-1"}]),
    ];
    for (index, scopes) in bad_scope_shapes.into_iter().enumerate() {
        invalid_cases.push((
            format!("bad-scope-{index}.json"),
            provision_with(TOKEN_A, "principal-scope", valid_roles.clone(), scopes),
        ));
    }

    for (name, bytes) in invalid_cases {
        let db = dir.join(&format!("invalid-{name}.sqlite"));
        let input = dir.join(name.as_str());
        fs::write(&input, bytes).expect("write invalid input");
        let output = run_server(&token_args("provision", &db, &input), None);
        assert_failure(&output, 1, "invalid input");
        assert!(!db.exists(), "invalid input must not create the database");
        assert_no_secret(&output, TOKEN_A);
        assert_no_secret(&output, &uppercase_token);
    }

    let missing_input = dir.join("absent.json");
    let missing_db = dir.join("missing-input.sqlite");
    let missing = run_server(&token_args("provision", &missing_db, &missing_input), None);
    assert_failure(&missing, 1, "invalid input");
    assert!(!missing_db.exists());

    let revoke_cases = [
        ("revoke-bad.json", b"{\"token\":\"nothex\"}".to_vec()),
        ("revoke-array.json", format!("[\"{TOKEN_A}\"]").into_bytes()),
        (
            "revoke-escaped.json",
            format!("{{\"tok\\u0065n\":\"{TOKEN_A}\",\"extra\":1}}").into_bytes(),
        ),
        (
            "revoke-extra.json",
            format!("{{\"token\":\"{TOKEN_A}\",\"extra\":true}}").into_bytes(),
        ),
        ("revoke-uppercase.json", revoke_json(&uppercase_token)),
    ];
    for (name, bytes) in revoke_cases {
        let revoke_input = dir.join(name);
        fs::write(&revoke_input, bytes).expect("write invalid revoke input");
        let absent_db = dir.join(&format!("absent-{name}.sqlite"));
        let revoke = run_server(&token_args("revoke", &absent_db, &revoke_input), None);
        assert_failure(&revoke, 1, "invalid input");
        assert!(!absent_db.exists());
        assert_no_secret(&revoke, TOKEN_A);
        assert_no_secret(&revoke, &uppercase_token);
    }
}

#[test]
fn ordinary_file_rule_rejects_non_regular_inputs() {
    let dir = TempDir::new();

    let directory_db = dir.join("directory-input.sqlite");
    let directory = run_server(&token_args("provision", &directory_db, dir.path()), None);
    assert_failure(&directory, 1, "invalid input");
    assert!(!directory_db.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::fs::symlink;

        let payload = provision_json(TOKEN_A, "principal-file-rule");

        let device_db = dir.join("device-input.sqlite");
        let device = run_server(
            &token_args("provision", &device_db, Path::new("/dev/null")),
            None,
        );
        assert_failure(&device, 1, "invalid input");
        assert!(!device_db.exists());

        let fifo = dir.join("input.fifo");
        let status = Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the FIFO input");
        let fifo_db = dir.join("fifo-input.sqlite");
        let fifo_output = run_server(&token_args("provision", &fifo_db, &fifo), None);
        assert_failure(&fifo_output, 1, "invalid input");
        assert!(!fifo_db.exists());

        let readable = dir.join("readable.json");
        fs::write(&readable, &payload).expect("write readable input");
        let mut permissions = fs::metadata(&readable)
            .expect("readable input metadata")
            .permissions();
        permissions.set_mode(0o644);
        fs::set_permissions(&readable, permissions).expect("set readable input permissions");
        let link = dir.join("input-link.json");
        symlink(&readable, &link).expect("create input symlink");
        let link_db = dir.join("link-input.sqlite");
        let linked = run_server(&token_args("provision", &link_db, &link), None);
        assert_success(&linked, "provisioned");
        assert!(link_db.is_file());
    }
}

#[test]
fn revoke_requires_existing_database_and_record() {
    let dir = TempDir::new();
    let db = dir.join("revoke.sqlite");
    let revoke_file = dir.join("revoke.json");
    fs::write(&revoke_file, revoke_json(TOKEN_A)).expect("write revoke input");

    let absent = run_server(&token_args("revoke", &db, &revoke_file), None);
    assert_failure(&absent, 1, "storage error");
    assert!(!db.exists(), "revoke must never create the database");
    assert_no_secret(&absent, TOKEN_A);
    assert_no_secret(&absent, db.to_string_lossy().as_ref());

    let provision_file = dir.join("provision.json");
    fs::write(&provision_file, provision_json(TOKEN_A, "principal-revoke"))
        .expect("write provision input");
    let provisioned = run_server(&token_args("provision", &db, &provision_file), None);
    assert_success(&provisioned, "provisioned");

    let unknown_file = dir.join("unknown.json");
    fs::write(&unknown_file, revoke_json(TOKEN_B)).expect("write unknown revoke input");
    let unknown = run_server(&token_args("revoke", &db, &unknown_file), None);
    assert_failure(&unknown, 1, "token not found");
    assert_no_secret(&unknown, TOKEN_B);
    assert_no_secret(&unknown, db.to_string_lossy().as_ref());

    let revoked = run_server(&token_args("revoke", &db, &revoke_file), None);
    assert_success(&revoked, "revoked");
}

#[test]
fn special_database_targets_are_rejected_as_storage_errors() {
    let dir = TempDir::new();
    let input = dir.join("provision.json");
    fs::write(&input, provision_json(TOKEN_A, "principal-special")).expect("write input");
    let uri_db = dir.join("uri.sqlite");
    let targets = [
        OsString::from(":memory:"),
        OsString::from("file::memory:"),
        OsString::from(format!(
            "file:{}?mode=memory&cache=shared",
            uri_db.display()
        )),
        OsString::from("FiLe::memory:"),
    ];

    for target in targets {
        let args = vec![
            OsString::from("token"),
            OsString::from("provision"),
            OsString::from("--db"),
            target,
            input.as_os_str().to_os_string(),
        ];
        let output = run_server(&args, None);
        assert_failure(&output, 1, "storage error");
        assert_no_secret(&output, TOKEN_A);
        assert_no_secret(&output, "principal-special");
    }
    assert!(
        !uri_db.exists(),
        "URI target must not create a database file"
    );
}

#[test]
fn output_and_database_never_expose_raw_tokens_or_paths() {
    let dir = TempDir::new();
    let db = dir.join("secret-db-marker.sqlite");
    let input = dir.join("secret-input-marker.json");
    let principal = "secret-principal-marker";
    let assignment = "secret-assignment-marker";
    let cohort = "secret-cohort-marker";
    let payload = serde_json::json!({
        "token": TOKEN_A,
        "principal_id": principal,
        "roles": ["run_submitter"],
        "scopes": [{"assignment_id": assignment, "cohort_id": cohort}],
    })
    .to_string()
    .into_bytes();
    fs::write(&input, payload).expect("write input");

    let db_marker = db.to_string_lossy().into_owned();
    let input_marker = input.to_string_lossy().into_owned();
    let secrets = [
        TOKEN_A,
        principal,
        assignment,
        cohort,
        db_marker.as_str(),
        input_marker.as_str(),
    ];

    let provisioned = run_server(&token_args("provision", &db, &input), None);
    assert_success(&provisioned, "provisioned");
    for secret in secrets {
        assert_no_secret(&provisioned, secret);
    }

    let duplicate = run_server(&token_args("provision", &db, &input), None);
    assert_failure(&duplicate, 1, "token exists");
    for secret in secrets {
        assert_no_secret(&duplicate, secret);
    }

    let db_bytes = fs::read(&db).expect("read database");
    assert_bytes_exclude(
        &db_bytes,
        TOKEN_A,
        "raw token must not be stored in the database",
    );

    let invalid_token = "INVALID-SECRET-TOKEN-MARKER";
    let invalid_input = dir.join("invalid-secret.json");
    fs::write(&invalid_input, provision_json(invalid_token, principal))
        .expect("write invalid input");
    let invalid_db = dir.join("invalid-secret.sqlite");
    let invalid = run_server(&token_args("provision", &invalid_db, &invalid_input), None);
    assert_failure(&invalid, 1, "invalid input");
    assert_no_secret(&invalid, invalid_token);
    assert_no_secret(&invalid, principal);
    assert_no_secret(&invalid, invalid_input.to_string_lossy().as_ref());
    assert!(!invalid_db.exists());

    let absent_db = dir.join("secret-absent-db-marker.sqlite");
    let revoke_input = dir.join("secret-revoke-input-marker.json");
    fs::write(&revoke_input, revoke_json(TOKEN_A)).expect("write revoke input");
    let storage = run_server(&token_args("revoke", &absent_db, &revoke_input), None);
    assert_failure(&storage, 1, "storage error");
    assert_no_secret(&storage, TOKEN_A);
    assert_no_secret(&storage, absent_db.to_string_lossy().as_ref());
    assert_no_secret(&storage, revoke_input.to_string_lossy().as_ref());
}

#[cfg(unix)]
#[test]
fn non_utf8_arguments_and_input_do_not_panic() {
    use std::os::unix::ffi::OsStringExt;

    let dir = TempDir::new();
    let db = dir.join("nonutf8.sqlite");
    let bad_arg = OsString::from_vec(vec![b'p', 0xff, 0xfe]);
    let bad_path = PathBuf::from(bad_arg.clone());

    let unknown = run_server(&[OsString::from("token"), bad_arg.clone()], None);
    assert_failure(&unknown, 2, "usage error");

    let missing = run_server(&token_args("provision", &db, &bad_path), None);
    assert_failure(&missing, 1, "invalid input");
    assert!(!db.exists());

    let stdin_args = token_args("provision", &db, Path::new("-"));
    let invalid_stdin = run_server(&stdin_args, Some(b"{\"token\":\"\xff\xfe\"}"));
    assert_failure(&invalid_stdin, 1, "invalid input");
    assert!(!db.exists());

    let http_mode = run_server(&[bad_arg], None);
    assert_eq!(http_mode.status.code(), Some(2));
    assert!(!http_mode.stderr.is_empty());
}
