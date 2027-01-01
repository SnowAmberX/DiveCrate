use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const MAX_BODY: usize = 4 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(15);

pub fn github(repo: &str, allow_private: bool) -> Result<Value> {
    let endpoint = format!("repos/{repo}/releases?per_page=30");
    match request(&format!("https://api.github.com/{endpoint}"), None)? {
        (200, body) => parse(&body),
        (403 | 404, _) if allow_private && repo == super::updates::DIVECRATE_GITHUB => {
            github_cli(&endpoint)
        }
        (403 | 429, _) => bail!("GitHub 拒绝查询或已达到查询上限，请稍后重试"),
        (404, _) => bail!("GitHub 仓库不存在或需要访问权限"),
        (code, _) => bail!("GitHub 返回 HTTP {code}"),
    }
}

pub fn nexus(id: u32) -> Result<Value> {
    let data = json!({
        "query": "query($game: ID!, $id: ID!) { mod(gameId: $game, modId: $id) { modId version } }",
        "variables": {"game": 6119, "id": id.to_string()},
    });
    match request(
        "https://api.nexusmods.com/v2/graphql",
        Some(data.to_string().as_bytes()),
    )? {
        (200, body) => parse(&body),
        (403 | 429, _) => bail!("Nexus 拒绝查询或已达到查询上限，请稍后重试"),
        (code, _) => bail!("Nexus 返回 HTTP {code}"),
    }
}

fn parse(body: &[u8]) -> Result<Value> {
    serde_json::from_slice(body).map_err(|_| anyhow::anyhow!("更新服务返回的数据格式有误"))
}

fn request(url: &str, data: Option<&[u8]>) -> Result<(u16, Vec<u8>)> {
    let executable = system_curl()
        .filter(|path| path.is_file())
        .context("没有找到系统 curl")?;
    let mut command = Command::new(executable);
    command.args([
        "-q",
        "--silent",
        "--proto",
        "=https",
        "--connect-timeout",
        "5",
        "--max-time",
        "12",
        "--user-agent",
        concat!("DiveCrate/", env!("CARGO_PKG_VERSION")),
        "--write-out",
        "\n%{http_code}",
    ]);
    command.arg("--max-filesize").arg(MAX_BODY.to_string());
    if data.is_some() {
        command.args([
            "--header",
            "Content-Type: application/json",
            "--header",
            "Application-Name: DiveCrate",
            "--data-binary",
            "@-",
        ]);
    } else {
        command.args(["--header", "Accept: application/vnd.github+json"]);
    }
    command.arg("--").arg(url);
    let mut bytes = run(command, data)?;
    let split = bytes
        .len()
        .checked_sub(4)
        .filter(|&i| bytes[i] == b'\n')
        .context("无法读到更新服务的 HTTP 状态")?;
    let status = std::str::from_utf8(&bytes[split + 1..])?.parse()?;
    bytes.truncate(split);
    Ok((status, bytes))
}

fn github_cli(endpoint: &str) -> Result<Value> {
    let executable = system_gh()
        .filter(|path| path.is_file())
        .context("DiveCrate 目前使用私仓，请先安装 GitHub CLI 并登录有权访问的账号")?;
    let mut command = Command::new(executable);
    command
        .args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            "--",
            endpoint,
        ])
        .env("GH_PROMPT_DISABLED", "1");
    for variable in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GH_HOST",
        "GH_REPO",
        "GH_DEBUG",
    ] {
        command.env_remove(variable);
    }
    let body = run(command, None).context(
        "无法读取 DiveCrate 私仓的发布记录，请确认 GitHub CLI 登录、私仓访问权限和网络连接",
    )?;
    parse(&body)
}

fn run(mut command: Command, input: Option<&[u8]>) -> Result<Vec<u8>> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().context("无法启动更新查询")?;
    let deadline = Instant::now() + DEADLINE;
    let (sender, receiver) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut data = Vec::new();
        let result = stdout.take((MAX_BODY + 5) as u64).read_to_end(&mut data);
        let _ = sender.send(result.map(|_| data));
    });
    let result = (|| -> Result<Vec<u8>> {
        if let Some(input) = input {
            child.stdin.take().unwrap().write_all(input)?;
        }
        let bytes = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("更新查询超时")??;
        ensure!(
            bytes.len() <= MAX_BODY + 4,
            "更新服务返回的数据超过大小限制"
        );
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "查询失败，请检查网络连接后重试");
                return Ok(bytes);
            }
            ensure!(Instant::now() < deadline, "更新查询超时");
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(windows)]
fn system_curl() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    (0 < len && len < buffer.len())
        .then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len])).join("curl.exe"))
}

#[cfg(windows)]
fn system_gh() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{
        CSIDL_PROGRAM_FILES, SHGFP_TYPE_CURRENT, SHGetFolderPathW,
    };
    let mut buffer = [0u16; 260];
    let status = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            std::ptr::null_mut(),
            SHGFP_TYPE_CURRENT as u32,
            buffer.as_mut_ptr(),
        )
    };
    if status < 0 {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0)?;
    Some(
        PathBuf::from(String::from_utf16_lossy(&buffer[..end]))
            .join("GitHub CLI")
            .join("gh.exe"),
    )
}
