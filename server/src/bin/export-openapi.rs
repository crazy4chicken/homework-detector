use std::io::{self, Write};

fn main() {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(homework_server::openapi_json().as_bytes())
        .expect("写入 OpenAPI JSON 到标准输出失败");
    stdout
        .flush()
        .expect("刷新标准输出失败");
}
