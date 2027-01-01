use super::Asset;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

pub(super) const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
pub(super) const MAX_TOTAL: u64 = 16 * 1024 * 1024 * 1024;
const MAX_MANIFEST: u64 = 2 * 1024 * 1024;
const MAX_SETTINGS_BYTES: usize = 1024 * 1024;
const MAX_SETTINGS_FILES: usize = 16;
pub(super) const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_WARNINGS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Main,
    Gpu,
    Stream,
}

pub(super) struct PatchName<'a> {
    pub archive: String,
    pub digits: &'a str,
    pub number: u32,
    pub role: Role,
}

pub(super) fn patch_name(name: &str) -> Result<Option<PatchName<'_>>> {
    let Some((archive, rest)) = name.split_once(".patch_") else {
        return Ok(None);
    };
    if archive.len() != 16 || !archive.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let (digits, suffix) = rest.split_once('.').unwrap_or((rest, ""));
    let role = match suffix {
        "" if digits == rest => Role::Main,
        "gpu_resources" => Role::Gpu,
        "stream" => Role::Stream,
        _ => return Ok(None),
    };
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return Ok(None);
    }
    let number = digits
        .parse()
        .with_context(|| format!("BAD_PATCH: patch 编号超出无符号 32 位范围 {name:?}"))?;
    Ok(Some(PatchName {
        archive: archive.to_ascii_lowercase(),
        digits,
        number,
        role,
    }))
}

pub(super) fn looks_like_patch(name: &str) -> bool {
    name.as_bytes().get(..16).is_some_and(|prefix| {
        prefix.iter().all(u8::is_ascii_hexdigit)
            && name
                .get(16..)
                .is_some_and(|suffix| suffix.to_ascii_lowercase().starts_with(".patch_"))
    })
}

pub(super) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(super) fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn relative<'a>(path: &'a str, directory: &str) -> Option<&'a str> {
    if directory.is_empty() {
        Some(path)
    } else if path == directory {
        Some("")
    } else {
        path.strip_prefix(directory)?.strip_prefix('/')
    }
}

fn windows_segment(segment: &str) -> bool {
    let device = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        device.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !segment.is_empty()
        && !segment.ends_with([' ', '.'])
        && !segment
            .chars()
            .any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
        && !matches!(
            device.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !numbered_device
}

pub(super) fn clean_path(raw: &str, directory: bool) -> Result<String> {
    // Reject rather than rewrite names that could resolve differently after deployment.
    let slashes = raw.replace('\\', "/");
    let path = if directory {
        slashes.strip_suffix('/').unwrap_or(&slashes)
    } else {
        &slashes
    };
    ensure!(
        path.len() <= 8192
            && path.split('/').count() <= MAX_DEPTH
            && path.split('/').all(windows_segment),
        "UNSAFE_PATH: 包内路径无效或超过 32 层目录限额 {raw:?}"
    );
    Ok(path.to_owned())
}

struct Name {
    original: String,
    directory: bool,
    explicit: bool,
}

pub(super) struct Inventory {
    names: BTreeMap<String, Name>,
    pub assets: BTreeMap<String, Asset>,
    pub nested: Vec<String>,
    pub excluded: Vec<String>,
    pub warnings: Vec<String>,
    pub settings: Option<BTreeMap<String, Vec<u8>>>,
    settings_bytes: usize,
    listed: usize,
    pub decoded: u64,
    max_decoded: u64,
}

impl Inventory {
    pub fn new(max_decoded: u64) -> Self {
        Self {
            names: BTreeMap::new(),
            assets: BTreeMap::new(),
            nested: Vec::new(),
            excluded: Vec::new(),
            warnings: Vec::new(),
            settings: Some(BTreeMap::new()),
            settings_bytes: 0,
            listed: 0,
            decoded: 0,
            max_decoded,
        }
    }

    pub fn register(&mut self, path: &str, directory: bool) -> Result<()> {
        self.listed += 1;
        ensure!(
            self.listed <= MAX_ENTRIES,
            "PACKAGE_LIMIT: 条目数超过 {MAX_ENTRIES}"
        );
        for (end, ch) in path.char_indices() {
            if ch == '/' {
                self.register_name(&path[..end], true, false)?;
            }
        }
        self.register_name(path, directory, true)
    }

    fn register_name(&mut self, path: &str, directory: bool, explicit: bool) -> Result<()> {
        // Apply a conservative case and NFC equivalence.
        let key = path.nfc().flat_map(char::to_uppercase).nfc().collect();
        let count = self.names.len();
        match self.names.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                ensure!(
                    count < MAX_ENTRIES,
                    "PACKAGE_LIMIT: 路径数超过 {MAX_ENTRIES}"
                );
                entry.insert(Name {
                    original: path.to_owned(),
                    directory,
                    explicit,
                });
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let known = entry.get_mut();
                ensure!(
                    known.original == path
                        && known.directory == directory
                        && !(explicit && known.explicit),
                    "UNSAFE_PATH: 路径重名或目录类型冲突 {:?} / {path:?}",
                    known.original
                );
                known.explicit |= explicit;
            }
        }
        Ok(())
    }

    pub fn materialize(&mut self, path: &str) -> Result<bool> {
        let name = basename(path);
        if name == "manifest.json" || patch_name(name)?.is_some() {
            return Ok(true);
        }
        let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
        match ext.to_ascii_lowercase().as_str() {
            "zip" | "rar" | "7z" => self.nested.push(path.to_owned()),
            "exe" | "dll" | "lua" | "bat" | "cmd" | "ps1" | "sh" | "msi" => {
                self.excluded.push(path.to_owned());
            }
            _ if looks_like_patch(name) => {
                self.warn(format!("忽略了不符合 patch 文件名规则的条目 {path:?}"));
            }
            _ => {}
        }
        Ok(false)
    }

    pub fn warn(&mut self, warning: String) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(warning);
        } else if self.warnings.len() == MAX_WARNINGS {
            self.warnings.push("已省略更多同类读包提示。".to_owned());
        }
    }

    fn capture_settings(&self, path: &str, size: Option<u64>) -> bool {
        self.settings.is_some()
            && crate::settings::description_id(basename(path)).is_some()
            && size.is_none_or(|size| size <= MAX_SETTINGS_BYTES as u64)
    }

    fn remember_settings(&mut self, path: &str, bytes: Vec<u8>) {
        if let Some(settings) = &mut self.settings {
            self.settings_bytes += bytes.len();
            if self.settings_bytes > MAX_SETTINGS_BYTES || settings.len() >= MAX_SETTINGS_FILES {
                // Avoid selecting a subset that depends on archive entry order.
                self.settings = None;
            } else {
                settings.insert(path.to_owned(), bytes);
            }
        }
    }

    pub fn read_optional_settings(&mut self, path: &str, size: u64, file: File) {
        if self.capture_settings(path, Some(size)) {
            let mut bytes = Vec::new();
            let mut bounded = file.take(MAX_SETTINGS_BYTES as u64 + 1);
            if bounded.read_to_end(&mut bytes).is_ok() && bytes.len() as u64 == size {
                self.remember_settings(path, bytes);
            }
        }
    }

    pub fn ingest(
        &mut self,
        staging: &Path,
        path: &str,
        keep: bool,
        declared_size: Option<u64>,
        mut input: impl Read,
    ) -> Result<()> {
        let limit = if basename(path) == "manifest.json" {
            MAX_MANIFEST
        } else {
            MAX_FILE
        };
        ensure!(
            declared_size.is_none_or(|size| size <= limit),
            "PACKAGE_LIMIT: {path:?} 超过单文件限额 {limit} 字节"
        );
        let mut output = if keep {
            let staged = staging.join(self.listed.to_string());
            // Archive names never participate in the staging path.
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged)
                .context("无法创建读包暂存文件")?;
            Some((file, staged, Sha256::new()))
        } else {
            None
        };
        let mut size = 0_u64;
        let mut settings = self.capture_settings(path, declared_size).then(Vec::new);
        let mut buf = [0; 64 * 1024];
        loop {
            let n = input
                .read(&mut buf)
                .with_context(|| format!("读取包内文件失败 {path:?}"))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            self.decoded += n as u64;
            ensure!(
                size <= limit,
                "PACKAGE_LIMIT: {path:?} 超过单文件限额 {limit} 字节"
            );
            ensure!(
                self.decoded <= self.max_decoded,
                "PACKAGE_LIMIT: {path:?} 超过此来源的累计解码限额 {} 字节",
                self.max_decoded
            );
            if let Some((file, _, sha256)) = &mut output {
                file.write_all(&buf[..n]).context("无法写入读包暂存文件")?;
                sha256.update(&buf[..n]);
            }
            if size > MAX_SETTINGS_BYTES as u64 {
                settings = None;
            } else if let Some(bytes) = &mut settings {
                bytes.extend_from_slice(&buf[..n]);
            }
        }
        if let Some(declared) = declared_size {
            ensure!(
                declared == size,
                "SOURCE_CHANGED_OR_DAMAGED: {path:?} 的实读长度不一致"
            );
        }
        if let Some((file, source, sha256)) = output {
            drop(file);
            self.assets.insert(
                path.to_owned(),
                Asset {
                    path: path.to_owned(),
                    sha256: hex::encode(sha256.finalize()),
                    size,
                    source,
                },
            );
        }
        if let Some(bytes) = settings {
            self.remember_settings(path, bytes);
        }
        Ok(())
    }
}

pub(super) fn reject_special(path: &str) -> Result<()> {
    bail!("UNSAFE_PATH: 包内条目为链接或特殊设备 {path:?}")
}

pub(super) fn file_size(file: &File, path: &str) -> Result<u64> {
    let size = file.metadata()?.len();
    ensure!(
        size <= MAX_FILE,
        "PACKAGE_LIMIT: {path:?} 超过单文件限额 {MAX_FILE} 字节"
    );
    Ok(size)
}
