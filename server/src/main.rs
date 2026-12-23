use std::{
    env,
    ffi::OsString,
    fmt, fs,
    io::{self, Read},
    net::SocketAddr,
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

use homework_server::{
    dto::{ResetPasswordRequest, Role, UserCreateRequest, UserUpdateRequest},
    foundation::{Error, Store, protected_paths},
    identity::{Actor, new_request_id, validate_password, validate_username},
    policy::Rejection,
};
use serde::de::{self, Deserialize, DeserializeOwned, Deserializer, MapAccess, Visitor};
use tokio::net::TcpListener;

const USAGE: &str = "用法：server --bind <loopback:port> [--db <path>] [--web-dir <path>]";
const DEFAULT_DATABASE: &str = "server.sqlite3";

struct Cli {
    bind: SocketAddr,
    db: PathBuf,
    web_dir: Option<PathBuf>,
}

enum ParseOutcome {
    Run(Cli),
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UserCommand {
    Create,
    List,
    Get,
    Update,
    ResetPassword,
    Delete,
}

enum InputSource {
    Stdin,
    File(PathBuf),
}

struct UserCli {
    command: UserCommand,
    db: PathBuf,
    input: Option<InputSource>,
}

/// Strict CLI input for `server user create`; never derives `Debug` so the
/// password cannot be printed through the input type.
struct CreateInput {
    username: String,
    password: String,
    role: Role,
}

/// Strict CLI input for `server user get` and `server user delete`.
struct UserIdInput {
    user_id: String,
}

/// Strict CLI input for `server user update`; presence is tracked separately
/// so an explicit null or an object without either field is rejected.
struct UpdateInput {
    user_id: String,
    role: Option<Role>,
    enabled: Option<bool>,
}

/// Strict CLI input for `server user reset-password`; never derives `Debug`.
struct ResetPasswordInput {
    user_id: String,
    new_password: String,
}

impl<'de> Deserialize<'de> for CreateInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CreateVisitor;

        impl<'de> Visitor<'de> for CreateVisitor {
            type Value = CreateInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account create object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CreateInput, A::Error> {
                let mut username: Option<String> = None;
                let mut password: Option<String> = None;
                let mut role: Option<Role> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "username" => {
                            if username.is_some() {
                                return Err(de::Error::duplicate_field("username"));
                            }
                            username = Some(map.next_value()?);
                        }
                        "password" => {
                            if password.is_some() {
                                return Err(de::Error::duplicate_field("password"));
                            }
                            password = Some(map.next_value()?);
                        }
                        "role" => {
                            if role.is_some() {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            role = Some(map.next_value()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                key.as_str(),
                                &["username", "password", "role"],
                            ));
                        }
                    }
                }
                Ok(CreateInput {
                    username: username.ok_or_else(|| de::Error::missing_field("username"))?,
                    password: password.ok_or_else(|| de::Error::missing_field("password"))?,
                    role: role.ok_or_else(|| de::Error::missing_field("role"))?,
                })
            }
        }

        deserializer.deserialize_map(CreateVisitor)
    }
}

impl<'de> Deserialize<'de> for UserIdInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UserIdVisitor;

        impl<'de> Visitor<'de> for UserIdVisitor {
            type Value = UserIdInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed object with field user_id")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UserIdInput, A::Error> {
                let mut user_id: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "user_id" => {
                            if user_id.is_some() {
                                return Err(de::Error::duplicate_field("user_id"));
                            }
                            user_id = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), &["user_id"])),
                    }
                }
                Ok(UserIdInput {
                    user_id: user_id.ok_or_else(|| de::Error::missing_field("user_id"))?,
                })
            }
        }

        deserializer.deserialize_map(UserIdVisitor)
    }
}

impl<'de> Deserialize<'de> for UpdateInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UpdateVisitor;

        impl<'de> Visitor<'de> for UpdateVisitor {
            type Value = UpdateInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account update object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UpdateInput, A::Error> {
                let mut user_id: Option<String> = None;
                let mut role: Option<Role> = None;
                let mut enabled: Option<bool> = None;
                let mut role_present = false;
                let mut enabled_present = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "user_id" => {
                            if user_id.is_some() {
                                return Err(de::Error::duplicate_field("user_id"));
                            }
                            user_id = Some(map.next_value()?);
                        }
                        "role" => {
                            if role_present {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            role_present = true;
                            role = Some(map.next_value()?);
                        }
                        "enabled" => {
                            if enabled_present {
                                return Err(de::Error::duplicate_field("enabled"));
                            }
                            enabled_present = true;
                            enabled = Some(map.next_value()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                key.as_str(),
                                &["user_id", "role", "enabled"],
                            ));
                        }
                    }
                }
                if !role_present && !enabled_present {
                    return Err(de::Error::custom(
                        "at least one of role or enabled is required",
                    ));
                }
                Ok(UpdateInput {
                    user_id: user_id.ok_or_else(|| de::Error::missing_field("user_id"))?,
                    role,
                    enabled,
                })
            }
        }

        deserializer.deserialize_map(UpdateVisitor)
    }
}

impl<'de> Deserialize<'de> for ResetPasswordInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ResetPasswordVisitor;

        impl<'de> Visitor<'de> for ResetPasswordVisitor {
            type Value = ResetPasswordInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed password reset object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<ResetPasswordInput, A::Error> {
                let mut user_id: Option<String> = None;
                let mut new_password: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "user_id" => {
                            if user_id.is_some() {
                                return Err(de::Error::duplicate_field("user_id"));
                            }
                            user_id = Some(map.next_value()?);
                        }
                        "new_password" => {
                            if new_password.is_some() {
                                return Err(de::Error::duplicate_field("new_password"));
                            }
                            new_password = Some(map.next_value()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                key.as_str(),
                                &["user_id", "new_password"],
                            ));
                        }
                    }
                }
                Ok(ResetPasswordInput {
                    user_id: user_id.ok_or_else(|| de::Error::missing_field("user_id"))?,
                    new_password: new_password
                        .ok_or_else(|| de::Error::missing_field("new_password"))?,
                })
            }
        }

        deserializer.deserialize_map(ResetPasswordVisitor)
    }
}

fn parse_user_args(args: &[OsString]) -> Option<UserCli> {
    let (subcommand, rest) = args.split_first()?;
    let command = match subcommand.to_str()? {
        "create" => UserCommand::Create,
        "list" => UserCommand::List,
        "get" => UserCommand::Get,
        "update" => UserCommand::Update,
        "reset-password" => UserCommand::ResetPassword,
        "delete" => UserCommand::Delete,
        _ => return None,
    };

    let mut db: Option<PathBuf> = None;
    let mut input: Option<InputSource> = None;
    let mut rest = rest.iter();

    while let Some(arg) = rest.next() {
        if let Some(text) = arg.to_str() {
            if text == "--db" {
                let value = rest.next()?;
                if value.is_empty()
                    || value
                        .to_str()
                        .is_some_and(|value| value.starts_with('-'))
                    || db.is_some()
                {
                    return None;
                }
                db = Some(PathBuf::from(value.as_os_str()));
                continue;
            }
            if let Some(value) = text.strip_prefix("--db=") {
                if value.is_empty() || db.is_some() {
                    return None;
                }
                db = Some(PathBuf::from(value));
                continue;
            }
            if text == "-" {
                if input.is_some() {
                    return None;
                }
                input = Some(InputSource::Stdin);
                continue;
            }
            if text.starts_with('-') {
                return None;
            }
        }
        if input.is_some() {
            return None;
        }
        input = Some(InputSource::File(PathBuf::from(arg.as_os_str())));
    }

    let db = db?;
    let input = match command {
        UserCommand::List => {
            if input.is_some() {
                return None;
            }
            None
        }
        _ => Some(input?),
    };
    Some(UserCli {
        command,
        db,
        input,
    })
}

fn validate_database_path(path: &Path) -> Result<(), Error> {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if text.is_empty()
        || text == ":memory:"
        || (bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"file:"))
    {
        return Err(Error::Storage);
    }
    Ok(())
}

/// Lexically normalize a path to an absolute form without touching the
/// filesystem. Relative paths are anchored at the current working directory
/// and `.`/`..` components are folded textually.
fn lexical_absolute(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().ok()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Some(normalized)
}

/// Resolve symlinks through the longest existing ancestor when the leaf does
/// not exist yet, so a future database/sidecar path and a symlinked web
/// directory are compared against the same canonical location.
fn canonical_path(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = fs::canonicalize(path) {
        return Some(canonical);
    }
    let absolute = lexical_absolute(path)?;
    let mut missing: Vec<OsString> = Vec::new();
    let mut current = absolute.as_path();
    loop {
        if let Ok(canonical) = fs::canonicalize(current) {
            let mut resolved = canonical;
            for name in missing.iter().rev() {
                resolved.push(name);
            }
            return lexical_absolute(&resolved);
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                current = parent;
            }
            _ => return Some(absolute),
        }
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

/// True when `candidate` is (or is inside) a filename sharing the database's
/// `<db>.bootstrap*` ownership/pending-cleanup prefix in the same directory as
/// the database.
fn overlaps_bootstrap_metadata(db: &Path, candidate: &Path) -> bool {
    let Some(db_name) = db.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let db_name = db_name.to_ascii_lowercase();
    let db_parent = db.parent();
    for ancestor in candidate.ancestors() {
        let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lowered = name.to_ascii_lowercase();
        let bootstrap_named = lowered.contains(".bootstrap")
            || lowered.contains("-bootstrap")
            || lowered.contains("_bootstrap");
        if lowered.starts_with(&db_name)
            && bootstrap_named
            && ancestor.parent() == db_parent
        {
            return true;
        }
    }
    false
}

/// Reject configurations where the database path, an SQLite sidecar, the
/// adjacent bootstrap credential file, or a bootstrap ownership/pending-cleanup
/// sidecar overlaps the static web directory in either lexical or canonical
/// (symlink-resolved) form. Fails closed when path resolution is unavailable.
fn web_dir_overlaps_database(db: &Path, web_dir: &Path) -> bool {
    let Some(web_lexical) = lexical_absolute(web_dir) else {
        return true;
    };
    let Some(web_canonical) = canonical_path(web_dir) else {
        return true;
    };
    let Some(db_lexical) = lexical_absolute(db) else {
        return true;
    };
    let Some(db_canonical) = canonical_path(db) else {
        return true;
    };
    let web_forms = [&web_lexical, &web_canonical];
    for base in [&db_lexical, &db_canonical] {
        for web_form in web_forms {
            if overlaps_bootstrap_metadata(base, web_form) {
                return true;
            }
        }
    }

    let mut protected = protected_paths(db);
    protected.extend(protected_paths(&db_lexical));
    protected.extend(protected_paths(&db_canonical));
    for protected_path in protected {
        let Some(protected_lexical) = lexical_absolute(&protected_path) else {
            return true;
        };
        let Some(protected_canonical) = canonical_path(&protected_path) else {
            return true;
        };
        for protected_form in [&protected_lexical, &protected_canonical] {
            for web_form in web_forms {
                if paths_overlap(protected_form, web_form) {
                    return true;
                }
            }
        }
    }
    false
}

fn read_input(source: &InputSource) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    match source {
        InputSource::Stdin => {
            io::stdin()
                .lock()
                .read_to_end(&mut bytes)
                .map_err(|_| Error::InvalidInput)?;
        }
        InputSource::File(path) => {
            // Reject directories, FIFOs, and devices before opening (opening a
            // FIFO could block), then recheck the opened descriptor before
            // reading. Replacing the prechecked path with another ordinary
            // file between the two checks is accepted.
            let pre_metadata = fs::metadata(path).map_err(|_| Error::InvalidInput)?;
            if !pre_metadata.is_file() {
                return Err(Error::InvalidInput);
            }
            let mut file = fs::File::open(path).map_err(|_| Error::InvalidInput)?;
            let metadata = file.metadata().map_err(|_| Error::InvalidInput)?;
            if !metadata.is_file() {
                return Err(Error::InvalidInput);
            }
            file.read_to_end(&mut bytes)
                .map_err(|_| Error::InvalidInput)?;
        }
    }
    Ok(bytes)
}

fn parse_strict<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidInput)?;
    serde_json::from_str(text).map_err(|_| Error::InvalidInput)
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::Storage)
}

fn required_input(input: &Option<InputSource>) -> Result<Vec<u8>, Error> {
    match input {
        Some(source) => read_input(source),
        None => Err(Error::InvalidInput),
    }
}

fn execute_user(cli: UserCli) -> Result<String, Error> {
    match cli.command {
        UserCommand::Create => {
            let bytes = required_input(&cli.input)?;
            let input: CreateInput = parse_strict(&bytes)?;
            validate_username(&input.username).map_err(|_| Error::InvalidInput)?;
            validate_password(&input.password).map_err(|_| Error::InvalidInput)?;
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::create(&cli.db)?;
            let user = store.create_user(
                Actor::Local,
                UserCreateRequest {
                    username: input.username,
                    password: input.password,
                    role: input.role,
                },
                &request_id,
            )?;
            encode(&user)
        }
        UserCommand::List => {
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::open(&cli.db)?;
            let response = store.list_users(Actor::Local, &request_id)?;
            encode(&response.users)
        }
        UserCommand::Get => {
            let bytes = required_input(&cli.input)?;
            let input: UserIdInput = parse_strict(&bytes)?;
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::open(&cli.db)?;
            let user = store.get_user(Actor::Local, &input.user_id, &request_id)?;
            encode(&user)
        }
        UserCommand::Update => {
            let bytes = required_input(&cli.input)?;
            let input: UpdateInput = parse_strict(&bytes)?;
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::open(&cli.db)?;
            let user = store.update_user(
                Actor::Local,
                &input.user_id,
                UserUpdateRequest {
                    role: input.role,
                    enabled: input.enabled,
                },
                &request_id,
            )?;
            encode(&user)
        }
        UserCommand::ResetPassword => {
            let bytes = required_input(&cli.input)?;
            let input: ResetPasswordInput = parse_strict(&bytes)?;
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::open(&cli.db)?;
            store.reset_password(
                Actor::Local,
                &input.user_id,
                ResetPasswordRequest {
                    new_password: input.new_password,
                },
                &request_id,
            )?;
            Ok("password reset".to_owned())
        }
        UserCommand::Delete => {
            let bytes = required_input(&cli.input)?;
            let input: UserIdInput = parse_strict(&bytes)?;
            validate_database_path(&cli.db)?;
            let request_id = new_request_id()?;
            let mut store = Store::open(&cli.db)?;
            store.delete_user(Actor::Local, &input.user_id, &request_id)?;
            Ok("deleted".to_owned())
        }
    }
}

fn user_error_message(error: &Error) -> &'static str {
    match error {
        Error::InvalidInput => "invalid input",
        Error::Storage => "storage error",
        Error::InternalError | Error::CoreOutputInvalid | Error::Detection(_) => "internal error",
        Error::Denied(rejection) => match rejection {
            Rejection::MalformedRequest | Rejection::ValidationFailed => "invalid input",
            other => other.code(),
        },
    }
}

fn run_user_command(args: &[OsString]) -> ExitCode {
    let Some(cli) = parse_user_args(args) else {
        eprintln!("usage error");
        return ExitCode::from(2);
    };
    match execute_user(cli) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", user_error_message(&error));
            ExitCode::from(1)
        }
    }
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<ParseOutcome, String> {
    let mut args = args.into_iter();
    let mut bind: Option<SocketAddr> = None;
    let mut db: Option<PathBuf> = None;
    let mut web_dir: Option<PathBuf> = None;
    let mut help = false;

    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            return Err(format!("未知参数 `{}`", arg.to_string_lossy()));
        };
        if text == "--help" || text == "-h" {
            help = true;
            continue;
        }

        let (flag, inline_value) = match text.split_once('=') {
            Some((flag, value)) if flag == "--bind" || flag == "--db" || flag == "--web-dir" => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (text.to_owned(), None),
        };

        match flag.as_str() {
            "--bind" => {
                let value = match inline_value {
                    Some(value) => value,
                    None => match args.next() {
                        Some(value) => value.to_string_lossy().into_owned(),
                        None => return Err("--bind 需要提供 <loopback:port>".to_owned()),
                    },
                };
                let addr: SocketAddr = value
                    .parse()
                    .map_err(|_| format!("无效的 --bind 地址 `{value}`；应为 <loopback:port>"))?;
                if !addr.ip().is_loopback() {
                    return Err(format!("拒绝非回环 --bind 地址 `{addr}`"));
                }
                if bind.replace(addr).is_some() {
                    return Err("--bind 只能指定一次".to_owned());
                }
            }
            "--db" => {
                let value = match inline_value {
                    Some(value) => {
                        if value.is_empty() {
                            return Err("--db 路径不能为空".to_owned());
                        }
                        PathBuf::from(value)
                    }
                    None => {
                        let value = args
                            .next()
                            .ok_or_else(|| "--db 需要提供 <path>".to_owned())?;
                        if value.is_empty() {
                            return Err("--db 路径不能为空".to_owned());
                        }
                        PathBuf::from(value)
                    }
                };
                if db.replace(value).is_some() {
                    return Err("--db 只能指定一次".to_owned());
                }
            }
            "--web-dir" => {
                let value = match inline_value {
                    Some(value) => {
                        if value.is_empty() {
                            return Err("--web-dir 路径不能为空".to_owned());
                        }
                        PathBuf::from(value)
                    }
                    None => {
                        let value = args
                            .next()
                            .ok_or_else(|| "--web-dir 需要提供 <path>".to_owned())?;
                        if value.is_empty() {
                            return Err("--web-dir 路径不能为空".to_owned());
                        }
                        PathBuf::from(value)
                    }
                };
                if web_dir.replace(value).is_some() {
                    return Err("--web-dir 只能指定一次".to_owned());
                }
            }
            _ => return Err(format!("未知参数 `{text}`")),
        }
    }

    if help {
        return Ok(ParseOutcome::Help);
    }

    let bind = bind.ok_or_else(|| "缺少必填参数 --bind <loopback:port>".to_owned())?;
    let db = db.unwrap_or_else(|| PathBuf::from(DEFAULT_DATABASE));
    Ok(ParseOutcome::Run(Cli {
        bind,
        db,
        web_dir,
    }))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.first().and_then(|arg| arg.to_str()) == Some("user") {
        return run_user_command(&args[1..]);
    }

    let cli = match parse_args(args) {
        Ok(ParseOutcome::Run(cli)) => cli,
        Ok(ParseOutcome::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    if validate_database_path(&cli.db).is_err() {
        eprintln!("数据库初始化失败");
        return ExitCode::FAILURE;
    }
    if let Some(web_dir) = cli.web_dir.as_deref() {
        if web_dir_overlaps_database(&cli.db, web_dir) {
            eprintln!("配置无效");
            return ExitCode::FAILURE;
        }
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("启动异步运行时失败：{error}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(serve(cli))
}

async fn serve(cli: Cli) -> ExitCode {
    let listener = match TcpListener::bind(cli.bind).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("绑定 {} 失败：{error}", cli.bind);
            return ExitCode::FAILURE;
        }
    };

    let store = match Store::create(&cli.db) {
        Ok(store) => store,
        Err(_) => {
            eprintln!("数据库初始化失败");
            return ExitCode::FAILURE;
        }
    };

    match listener.local_addr() {
        Ok(addr) => eprintln!("正在监听 http://{addr}"),
        Err(error) => {
            eprintln!("读取本地监听地址失败：{error}");
            return ExitCode::FAILURE;
        }
    }

    let app = homework_server::router(cli.web_dir, store);
    match axum::serve(listener, app).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("服务错误：{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<ParseOutcome, String> {
        parse_args(args.iter().map(|arg| OsString::from(*arg)))
    }

    fn run_cli(args: &[&str]) -> Cli {
        match parse(args) {
            Ok(ParseOutcome::Run(cli)) => cli,
            Ok(ParseOutcome::Help) => panic!("expected Run for {args:?}, got Help"),
            Err(message) => panic!("expected Run for {args:?}, got error: {message}"),
        }
    }

    fn error(args: &[&str]) -> String {
        parse(args)
            .err()
            .unwrap_or_else(|| panic!("expected error for {args:?}"))
    }

    #[test]
    fn accepts_ipv4_and_ipv6_loopback_bind_addresses() {
        let v4 = run_cli(&["--bind", "127.0.0.1:8080"]);
        assert_eq!(v4.bind, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(v4.web_dir, None);
        assert_eq!(v4.db, PathBuf::from("server.sqlite3"));

        let v6 = run_cli(&["--bind", "[::1]:8080"]);
        assert_eq!(v6.bind, "[::1]:8080".parse().unwrap());
        assert_eq!(v6.db, PathBuf::from("server.sqlite3"));
    }

    #[test]
    fn accepts_optional_db_and_web_dir_inline_and_separate_forms() {
        let separate = run_cli(&[
            "--web-dir",
            "web/dist",
            "--db",
            "custom.sqlite3",
            "--bind",
            "127.0.0.1:0",
        ]);
        assert_eq!(separate.bind, "127.0.0.1:0".parse().unwrap());
        assert_eq!(separate.web_dir, Some(PathBuf::from("web/dist")));
        assert_eq!(separate.db, PathBuf::from("custom.sqlite3"));

        let inline = run_cli(&[
            "--bind=127.0.0.1:9000",
            "--db=data/server.sqlite3",
            "--web-dir=web/dist",
        ]);
        assert_eq!(inline.bind, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(inline.web_dir, Some(PathBuf::from("web/dist")));
        assert_eq!(inline.db, PathBuf::from("data/server.sqlite3"));
    }

    #[test]
    fn rejects_missing_or_invalid_bind_values() {
        assert!(error(&[]).contains("缺少必填参数 --bind"));
        assert!(error(&["--bind"]).contains("--bind 需要提供"));
        assert!(error(&["--bind", "not-an-address"]).contains("无效的 --bind 地址"));
        assert!(error(&["--bind", "localhost:8080"]).contains("无效的 --bind 地址"));
        assert!(error(&["--bind", "127.0.0.1"]).contains("无效的 --bind 地址"));
        assert!(error(&["--bind="]).contains("无效的 --bind 地址"));
    }

    #[test]
    fn rejects_non_loopback_bind_addresses() {
        for address in [
            "0.0.0.0:8080",
            "192.168.1.20:8080",
            "[::]:8080",
            "[2001:db8::1]:8080",
        ] {
            let message = error(&["--bind", address]);
            assert!(
                message.contains("拒绝非回环"),
                "address={address}, message={message}"
            );
        }
    }

    #[test]
    fn rejects_duplicate_empty_and_missing_flag_values() {
        assert!(
            error(&["--bind", "127.0.0.1:0", "--bind", "127.0.0.1:1"])
                .contains("--bind 只能指定一次")
        );
        assert!(
            error(&["--bind", "127.0.0.1:0", "--web-dir", "a", "--web-dir", "b"])
                .contains("--web-dir 只能指定一次")
        );
        assert!(error(&["--bind", "127.0.0.1:0", "--web-dir"]).contains("--web-dir 需要提供"));
        assert!(error(&["--bind", "127.0.0.1:0", "--web-dir="]).contains("--web-dir 路径不能为空"));
        assert!(
            error(&["--bind", "127.0.0.1:0", "--web-dir", ""]).contains("--web-dir 路径不能为空")
        );
        assert!(error(&["--bind", "127.0.0.1:0", "--unknown"]).contains("未知参数"));

        assert!(error(&["--bind", "127.0.0.1:0", "--db"]).contains("--db 需要提供"));
        assert!(error(&["--bind", "127.0.0.1:0", "--db="]).contains("--db 路径不能为空"));
        assert!(error(&["--bind", "127.0.0.1:0", "--db", ""]).contains("--db 路径不能为空"));
        assert!(
            error(&["--bind", "127.0.0.1:0", "--db", "a", "--db", "b"])
                .contains("--db 只能指定一次")
        );
    }

    #[test]
    fn recognizes_help_before_requiring_bind() {
        assert!(matches!(parse(&["--help"]), Ok(ParseOutcome::Help)));
        assert!(matches!(parse(&["-h"]), Ok(ParseOutcome::Help)));
        assert!(matches!(
            parse(&["--bind", "127.0.0.1:0", "--help"]),
            Ok(ParseOutcome::Help)
        ));
    }

    #[test]
    fn rejects_in_memory_and_uri_database_targets() {
        for target in [":memory:", "file::memory:", "FiLe:data.sqlite"] {
            assert_eq!(validate_database_path(Path::new(target)), Err(Error::Storage));
        }
        assert_eq!(validate_database_path(Path::new("")), Err(Error::Storage));
        assert!(validate_database_path(Path::new("server.sqlite3")).is_ok());
    }

    #[test]
    fn lexical_normalization_and_overlap_detection() {
        assert_eq!(
            lexical_absolute(Path::new("/a/b/../c/./d")).as_deref(),
            Some(Path::new("/a/c/d"))
        );
        assert!(paths_overlap(Path::new("/a/web"), Path::new("/a/web")));
        assert!(paths_overlap(
            Path::new("/a/web/server.sqlite3"),
            Path::new("/a/web")
        ));
        assert!(paths_overlap(
            Path::new("/a/web"),
            Path::new("/a/web/server.sqlite3")
        ));
        assert!(!paths_overlap(Path::new("/a/web2"), Path::new("/a/web")));

        let base = std::env::temp_dir().join(format!(
            "homework-server-preflight-unit-{}",
            std::process::id()
        ));
        let web = base.join("web");
        let db = base.join("db.sqlite3");
        assert!(!web_dir_overlaps_database(&db, &web));
        assert!(web_dir_overlaps_database(&web.join("db.sqlite3"), &web));
        assert!(web_dir_overlaps_database(&db, &base));
        assert!(web_dir_overlaps_database(&db, &base.join("db.sqlite3-wal")));
        assert!(web_dir_overlaps_database(
            &db,
            &base.join("db.sqlite3.bootstrap")
        ));
        assert!(web_dir_overlaps_database(
            &db,
            &base.join("db.sqlite3.bootstrap.owner")
        ));
        assert!(web_dir_overlaps_database(
            &db,
            &base.join("db.sqlite3.bootstrap-owner")
        ));
        assert!(web_dir_overlaps_database(
            &db,
            &base.join("db.sqlite3.bootstrap.owner").join("nested")
        ));
        assert!(web_dir_overlaps_database(
            &web.join("..").join("web").join("db.sqlite3"),
            &web
        ));
    }
}
