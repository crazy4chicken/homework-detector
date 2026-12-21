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
