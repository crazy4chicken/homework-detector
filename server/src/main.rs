use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::ExitCode,
};

use homework_server::{
    foundation::{Error, Store},
    identity::{validate_provision, validate_revoke},
};
use tokio::net::TcpListener;

const USAGE: &str = "用法：server --bind <loopback:port> [--web-dir <path>]";

struct Cli {
    bind: SocketAddr,
    web_dir: Option<PathBuf>,
}

enum ParseOutcome {
    Run(Cli),
    Help,
}

enum TokenCommand {
    Provision,
    Revoke,
}

enum TokenInput {
    Stdin,
    File(PathBuf),
}

struct TokenCli {
    command: TokenCommand,
    db: PathBuf,
    input: TokenInput,
}

fn parse_token_args(args: &[OsString]) -> Option<TokenCli> {
    let (subcommand, rest) = args.split_first()?;
    let command = match subcommand.to_str()? {
        "provision" => TokenCommand::Provision,
        "revoke" => TokenCommand::Revoke,
        _ => return None,
    };

    let mut db: Option<PathBuf> = None;
    let mut input: Option<TokenInput> = None;
    let mut rest = rest.iter();

    while let Some(arg) = rest.next() {
        if let Some(text) = arg.to_str() {
            if text == "--db" {
                let value = rest.next()?;
                if value.is_empty()
                    || value.to_str().is_some_and(|value| value.starts_with('-'))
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
                input = Some(TokenInput::Stdin);
                continue;
            }
            if text.starts_with('-') {
                return None;
            }
        }
        if input.is_some() {
            return None;
        }
        input = Some(TokenInput::File(PathBuf::from(arg.as_os_str())));
    }

    Some(TokenCli {
        command,
        db: db?,
        input: input?,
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

fn read_token_input(input: &TokenInput) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    match input {
        TokenInput::Stdin => {
            io::stdin()
                .lock()
                .read_to_end(&mut bytes)
                .map_err(|_| Error::InvalidInput)?;
        }
        TokenInput::File(path) => {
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

fn execute_token(cli: TokenCli) -> Result<&'static str, Error> {
    let input = read_token_input(&cli.input)?;
    match cli.command {
        TokenCommand::Provision => {
            validate_provision(&input)?;
            validate_database_path(&cli.db)?;
            let mut store = Store::create(&cli.db)?;
            store.provision(&input)?;
            Ok("provisioned")
        }
        TokenCommand::Revoke => {
            validate_revoke(&input)?;
            validate_database_path(&cli.db)?;
            let mut store = Store::open(&cli.db)?;
            store.revoke(&input)?;
            Ok("revoked")
        }
    }
}

fn token_error_message(error: &Error) -> &'static str {
    match error {
        Error::InvalidInput => "invalid input",
        Error::TokenExists => "token exists",
        Error::TokenNotFound => "token not found",
        Error::Storage => "storage error",
        Error::Denied(_) => "storage error",
    }
}

fn run_token_command(args: &[OsString]) -> ExitCode {
    let Some(cli) = parse_token_args(args) else {
        eprintln!("usage error");
        return ExitCode::from(2);
    };
    match execute_token(cli) {
        Ok(acknowledgement) => {
            println!("{acknowledgement}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", token_error_message(&error));
            ExitCode::from(1)
        }
    }
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<ParseOutcome, String> {
    let mut args = args.into_iter();
    let mut bind: Option<SocketAddr> = None;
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
            Some((flag, value)) if flag == "--bind" || flag == "--web-dir" => {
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
    Ok(ParseOutcome::Run(Cli { bind, web_dir }))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.first().and_then(|arg| arg.to_str()) == Some("token") {
        return run_token_command(&args[1..]);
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

    match listener.local_addr() {
        Ok(addr) => eprintln!("正在监听 http://{addr}"),
        Err(error) => {
            eprintln!("读取本地监听地址失败：{error}");
            return ExitCode::FAILURE;
        }
    }

    let app = homework_server::router(cli.web_dir);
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

        let v6 = run_cli(&["--bind", "[::1]:8080"]);
        assert_eq!(v6.bind, "[::1]:8080".parse().unwrap());
        assert_eq!(v6.web_dir, None);
    }

    #[test]
    fn accepts_optional_web_dir_inline_and_separate_forms() {
        let separate = run_cli(&["--web-dir", "web/dist", "--bind", "127.0.0.1:0"]);
        assert_eq!(separate.bind, "127.0.0.1:0".parse().unwrap());
        assert_eq!(separate.web_dir, Some(PathBuf::from("web/dist")));

        let inline = run_cli(&["--bind=127.0.0.1:9000", "--web-dir=web/dist"]);
        assert_eq!(inline.bind, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(inline.web_dir, Some(PathBuf::from("web/dist")));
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
    fn rejects_duplicate_and_unknown_arguments() {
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
}
