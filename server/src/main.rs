use std::{
    env,
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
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

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<ParseOutcome, String> {
    let mut args = args.into_iter();
    let mut bind: Option<SocketAddr> = None;
    let mut web_dir: Option<PathBuf> = None;
    let mut help = false;

    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            help = true;
            continue;
        }

        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) if flag == "--bind" || flag == "--web-dir" => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (arg.clone(), None),
        };

        match flag.as_str() {
            "--bind" => {
                let value = match inline_value {
                    Some(value) => value,
                    None => args
                        .next()
                        .ok_or_else(|| "--bind 需要提供 <loopback:port>".to_owned())?,
                };
                let addr: SocketAddr = value.parse().map_err(|_| {
                    format!("无效的 --bind 地址 `{value}`；应为 <loopback:port>")
                })?;
                if !addr.ip().is_loopback() {
                    return Err(format!("拒绝非回环 --bind 地址 `{addr}`"));
                }
                if bind.replace(addr).is_some() {
                    return Err("--bind 只能指定一次".to_owned());
                }
            }
            "--web-dir" => {
                let value = match inline_value {
                    Some(value) => value,
                    None => args
                        .next()
                        .ok_or_else(|| "--web-dir 需要提供 <path>".to_owned())?,
                };
                if value.is_empty() {
                    return Err("--web-dir 路径不能为空".to_owned());
                }
                if web_dir.replace(PathBuf::from(value)).is_some() {
                    return Err("--web-dir 只能指定一次".to_owned());
                }
            }
            _ => return Err(format!("未知参数 `{arg}`")),
        }
    }

    if help {
        return Ok(ParseOutcome::Help);
    }

    let bind = bind.ok_or_else(|| "缺少必填参数 --bind <loopback:port>".to_owned())?;
    Ok(ParseOutcome::Run(Cli { bind, web_dir }))
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match parse_args(env::args().skip(1)) {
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
        parse_args(args.iter().map(|arg| (*arg).to_owned()))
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
        assert!(
            error(&["--bind", "127.0.0.1:0", "--web-dir"]).contains("--web-dir 需要提供")
        );
        assert!(
            error(&["--bind", "127.0.0.1:0", "--web-dir="]).contains("--web-dir 路径不能为空")
        );
        assert!(
            error(&["--bind", "127.0.0.1:0", "--web-dir", ""]).contains("--web-dir 路径不能为空")
        );
        assert!(
            error(&["--bind", "127.0.0.1:0", "--db-key-file", "key"]).contains("未知参数")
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
