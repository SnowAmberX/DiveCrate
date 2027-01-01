use crate::fsx;
use anyhow::{Context, Result, ensure};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(super) const APP_ID: &str = "553850";
pub(super) const MANIFEST: &str = "appmanifest_553850.acf";
const MAX_VDF_BYTES: u64 = 2 * 1024 * 1024;

enum Value {
    Text(String),
    Object(Vec<(String, Value)>),
}

impl Value {
    fn field(&self, name: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        let mut matching = entries
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name));
        let (_, result) = matching.next()?;
        matching.next().is_none().then_some(result)
    }

    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            Self::Object(_) => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    entries: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        loop {
            self.bytes = self.bytes.trim_ascii_start();
            if self.bytes.starts_with(b"//") {
                let offset = self
                    .bytes
                    .iter()
                    .position(|b| *b == b'\n')
                    .unwrap_or(self.bytes.len());
                self.bytes = &self.bytes[offset..];
            } else {
                break;
            }
        }
    }

    fn quoted(&mut self) -> Result<String> {
        self.skip();
        self.bytes = self
            .bytes
            .strip_prefix(b"\"")
            .context("Steam 清单缺少引号")?;
        let mut output = Vec::new();
        while let Some((&byte, rest)) = self.bytes.split_first() {
            self.bytes = rest;
            if byte == b'"' {
                return Ok(String::from_utf8(output)?);
            }
            if byte == b'\\'
                && let Some((&next, tail)) = rest.split_first()
                && matches!(next, b'\\' | b'"')
            {
                output.push(next);
                self.bytes = tail;
            } else {
                output.push(byte);
            }
        }
        anyhow::bail!("Steam 清单引号未结束")
    }

    fn object(&mut self, depth: usize) -> Result<Value> {
        ensure!(depth < 16, "Steam 清单嵌套超过限额");
        let mut entries = Vec::new();
        loop {
            self.skip();
            if self.bytes.is_empty() {
                ensure!(depth == 0, "Steam 清单块未结束");
                break;
            }
            if let Some(rest) = self.bytes.strip_prefix(b"}") {
                ensure!(depth != 0, "Steam 清单有多余结尾");
                self.bytes = rest;
                break;
            }
            self.entries += 1;
            ensure!(self.entries <= 40_000, "Steam 清单条目超过限额");
            let key = self.quoted()?;
            self.skip();
            let value = if let Some(rest) = self.bytes.strip_prefix(b"{") {
                self.bytes = rest;
                self.object(depth + 1)?
            } else {
                Value::Text(self.quoted()?)
            };
            entries.push((key, value));
        }
        Ok(Value::Object(entries))
    }
}

fn parse(bytes: &[u8]) -> Result<Value> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    Parser { bytes, entries: 0 }.object(0)
}

fn read_file(path: &Path) -> Result<Value> {
    let path =
        fsx::local_existing(path, false).context("STEAM_MANIFEST 找不到安全的 Steam 清单")?;
    let file = fsx::plain(&path, true)?;
    let mut bytes = Vec::new();
    file.take(MAX_VDF_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_VDF_BYTES,
        "STEAM_MANIFEST 清单大小超过限额"
    );
    parse(&bytes)
}

fn installation_name(document: &Value) -> Option<&str> {
    let app = document.field("AppState")?;
    if app.field("appid")?.text()? != APP_ID {
        return None;
    }
    let name = app.field("installdir")?.text()?;
    let mut parts = Path::new(name).components();
    let simple = matches!(parts.next(), Some(Component::Normal(part)) if part == name)
        && parts.next().is_none()
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control);
    simple.then_some(name)
}

pub(super) fn verify_install_manifest(path: &Path, directory_name: &str) -> Result<()> {
    let doc = read_file(path)?;
    ensure!(
        installation_name(&doc).is_some_and(|name| name.eq_ignore_ascii_case(directory_name)),
        "BAD_GAME_TARGET Steam 清单与所选的《绝地潜兵 2》目录不匹配"
    );
    Ok(())
}

fn configured_libraries(steam_root: &Path) -> Result<Vec<PathBuf>> {
    let config = steam_root.join("steamapps/libraryfolders.vdf");
    if let Err(error) = std::fs::symlink_metadata(&config) {
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(Vec::new());
        }
        return Err(error.into());
    }
    let doc = read_file(&config)?;
    let Some(Value::Object(libraries)) = doc.field("libraryfolders") else {
        anyhow::bail!("STEAM_MANIFEST 无法核对 Steam 的库列表");
    };
    Ok(libraries
        .iter()
        .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|(_, value)| {
            value
                .field("path")
                .and_then(Value::text)
                .or_else(|| value.text())
        })
        .map(PathBuf::from)
        .collect())
}

pub(super) fn local_clients() -> Vec<PathBuf> {
    #[cfg(windows)]
    let roots = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|p| PathBuf::from(p).join("Steam")))
        .chain(steam_registry());
    roots.collect()
}

pub fn local_libraries() -> Vec<PathBuf> {
    libraries_from(local_clients())
}

fn libraries_from(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    for root in roots {
        let Some(root) = fsx::local_existing(&root, true) else {
            continue;
        };
        for candidate in
            std::iter::once(root.clone()).chain(configured_libraries(&root).unwrap_or_default())
        {
            if let Some(path) = fsx::local_existing(&candidate, true)
                && !libraries.contains(&path)
            {
                libraries.push(path);
                if libraries.len() == 64 {
                    return libraries;
                }
            }
        }
    }
    libraries
}

pub fn installations() -> Vec<PathBuf> {
    local_libraries()
        .into_iter()
        .filter_map(|root| installed_in(&root).ok().flatten())
        .collect()
}

fn installed_in(root: &Path) -> Result<Option<PathBuf>> {
    let steamapps = root.join("steamapps");
    let Some(steamapps) = fsx::local_existing(&steamapps, true) else {
        return Ok(None);
    };
    let manifest = steamapps.join(MANIFEST);
    if let Err(error) = std::fs::symlink_metadata(&manifest) {
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error.into());
    }
    let document = read_file(&manifest)?;
    let name = installation_name(&document).context("STEAM_MANIFEST 安装记录不可识别")?;
    let path = steamapps.join("common").join(name);
    Ok(Some(
        fsx::local_existing(&path, true).context("STEAM_MANIFEST 安装目录不可用")?,
    ))
}

pub(super) fn verify_client_target(client: &Path, selected: &Path) -> Result<bool> {
    let mut matches = false;
    let libraries = configured_libraries(client)?;
    ensure!(libraries.len() <= 64, "STEAM_MANIFEST Steam 库数量超过限额");
    for root in std::iter::once(client.to_owned()).chain(libraries) {
        let Some(root) = fsx::local_existing(&root, true) else {
            continue;
        };
        if let Some(install) = installed_in(&root)? {
            if install != selected {
                return Ok(false);
            }
            matches = true;
        }
    }
    Ok(matches)
}

#[cfg(windows)]
fn steam_registry() -> Option<PathBuf> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let key: Vec<u16> = "Software\\Valve\\Steam\0".encode_utf16().collect();
    let name: Vec<u16> = "SteamPath\0".encode_utf16().collect();
    let mut contents = [0_u16; 1024];
    let mut bytes = std::mem::size_of_val(&contents) as u32;
    // SAFETY: the terminated keys and bounded UTF-16 buffer live across the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            contents.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 || bytes % 2 != 0 || bytes < 4 {
        return None;
    }
    let units = contents.get(..bytes as usize / 2)?;
    let value = units.strip_suffix(&[0])?;
    if value.contains(&0) {
        return None;
    }
    Some(PathBuf::from(String::from_utf16(value).ok()?))
}
