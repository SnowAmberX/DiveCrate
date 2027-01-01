use anyhow::{Context, Result};
use divecrate::api::Session;
use serde_json::json;
use std::io::{self, BufRead, Read, Write};

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() != Some("--stdio") {
        println!(
            "DiveCrate Core {} · 请打开 DiveCrate 桌面程序。",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let mut session = Session::new(exe.parent().context("找不到程序目录")?)?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    const MAX: u64 = 2 * 1024 * 1024;
    while !session.closed {
        line.clear();
        let n = (&mut input).take(MAX + 1).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n as u64 > MAX {
            break;
        }
        let response = match serde_json::from_slice(&line) {
            Ok(r) => session.handle(r),
            Err(_) => json!({"requestId":"","error":{"code":"BAD_JSON","message":"请求格式错误"}}),
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}
