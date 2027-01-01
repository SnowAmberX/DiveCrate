pub(super) use crate::fsx::local_existing;
use crate::{fsx, model::ArsenalSource};
use anyhow::{Context, Result, bail, ensure};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Formatter;
use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

const MAX_SOURCE: u64 = 32 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Document {
    pub library_system_version: Option<u64>,
    pub set_top_priority: Option<bool>,
    pub selected_profile: Option<Value>,
    pub deployed_profile: Option<Value>,
    #[serde(skip)]
    pub deployment_confirmed: bool,
    pub user_mods_dir: Option<Value>,
    pub profile_order: Option<Vec<String>>,
    pub mods_library: Option<Vec<Value>>,
    pub mods_list: BTreeMap<String, SourceProfile>,
}

#[derive(Deserialize)]
pub(super) struct SourceProfile {
    pub label: Option<Value>,
    pub mods: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LibraryRow {
    pub label: Option<String>,
    pub description: Option<String>,
    pub path: Option<String>,
    pub options: Option<Vec<OptionSpec>>,
    pub tags: Option<Value>,
    pub nexus_data: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SourceRow {
    pub uuid: Option<String>,
    pub label: Option<String>,
    pub description: Option<String>,
    pub path: Option<String>,
    pub enabled: Option<Value>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub options: Option<Vec<OptionSpec>>,
    pub options_config: Option<Vec<OptionSpec>>,
    pub tags: Option<Value>,
    pub nexus_data: Option<Value>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct OptionSpec {
    pub name: String,
    pub include: Option<Vec<String>>,
    pub enabled: Option<bool>,
    pub selected: Option<i64>,
    pub suboptions: Option<Vec<OptionSpec>>,
}

#[derive(Clone)]
pub(super) struct Snapshot {
    pub path: PathBuf,
    pub identity: fsx::Identity,
    pub hash: String,
}

pub(super) fn arsenal_source(row: &SourceRow, library: Option<&LibraryRow>) -> ArsenalSource {
    let tags = row
        .tags
        .iter()
        .chain(library.and_then(|known| known.tags.as_ref()))
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .filter(|raw| valid_metadata_text(raw, 80))
        .take(64)
        .map(str::to_owned)
        .collect();
    let nexus_data = ["modId", "fileId", "version", "updateTimestamp"]
        .into_iter()
        .filter_map(|key| {
            row.nexus_data
                .iter()
                .chain(library.and_then(|known| known.nexus_data.as_ref()))
                .filter_map(|nexus| nexus.get(key))
                .find(|value| {
                    value.is_number()
                        || value
                            .as_str()
                            .is_some_and(|text| valid_metadata_text(text, 128))
                })
                .map(|value| (key.to_owned(), value.clone()))
        })
        .collect();
    ArsenalSource { tags, nexus_data }
}

fn valid_metadata_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

pub(super) fn discover_paths() -> Vec<PathBuf> {
    #[cfg(windows)]
    let bases = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .into_iter();
    bases
        .map(|path| path.join("hd2arsenal").join("hd2a_data.json"))
        .collect()
}

impl Snapshot {
    pub fn open(data: &Path) -> Result<(Self, Vec<u8>)> {
        let path = fsx::strict(data).context("ARSENAL_SOURCE 无法安全打开选定的 Arsenal 配置")?;
        let mut file = fsx::plain(&path, true).context("ARSENAL_SOURCE 源配置不可安全读取")?;
        let identity = fsx::file_id(&file)?;
        let mut read = || -> Result<Vec<u8>> {
            ensure!(
                file.metadata()?.len() <= MAX_SOURCE,
                "ARSENAL_LIMIT 源配置超过 32 MiB"
            );
            let mut bytes = Vec::new();
            file.rewind()?;
            (&file).take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_SOURCE,
                "ARSENAL_LIMIT 源配置超过 32 MiB"
            );
            Ok(bytes)
        };
        let bytes = read()?;
        ensure!(
            read()? == bytes && fsx::file_id(&fsx::plain(&path, true)?)? == identity,
            "ARSENAL_SOURCE_CHANGED 读取期间源配置发生变化"
        );
        let hash = hex::encode(Sha256::digest(&bytes));
        Ok((
            Self {
                path,
                identity,
                hash,
            },
            bytes,
        ))
    }

    pub fn verify(&self) -> Result<()> {
        let (actual, _) = Self::open(&self.path)?;
        ensure!(
            self.identity == actual.identity && self.hash == actual.hash,
            "ARSENAL_SOURCE_CHANGED 配置在预览后发生变化"
        );
        Ok(())
    }
}

impl Document {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let Unique(value) =
            serde_json::from_slice(bytes).context("ARSENAL_JSON 不是有效的 JSON 或包含重复字段")?;
        ensure!(value.is_object(), "ARSENAL_FORMAT 源配置根必须为对象");
        let deployment_confirmed = value
            .get("deployed")
            .is_none_or(|value| value == &Value::Bool(true));
        let mut doc: Self =
            serde_json::from_value(value).context("ARSENAL_FORMAT 配置字段不符合已知结构")?;
        doc.deployment_confirmed = deployment_confirmed;
        ensure!(
            doc.library_system_version.is_none_or(|v| v == 1),
            "ARSENAL_VERSION 尚未支持此 librarySystemVersion"
        );
        ensure!(
            doc.library_system_version.is_none() || doc.mods_library.is_some(),
            "ARSENAL_FORMAT 共享库配置缺少 modsLibrary"
        );
        ensure!(
            !doc.mods_list.is_empty()
                && doc
                    .mods_list
                    .values()
                    .map(|profile| profile.mods.len())
                    .sum::<usize>()
                    <= MAX_ROWS
                && doc.mods_list.len() <= MAX_ROWS
                && doc
                    .mods_library
                    .as_ref()
                    .is_none_or(|rows| rows.len() <= MAX_ROWS),
            "ARSENAL_LIMIT 空预设或成员数量超出限额"
        );
        doc.library()?;
        Ok(doc)
    }

    pub fn library(&self) -> Result<BTreeMap<&str, &Value>> {
        let mut library = BTreeMap::new();
        for item in self.mods_library.iter().flatten() {
            let uuid = item
                .get("uuid")
                .and_then(Value::as_str)
                .context("ARSENAL_FORMAT 共享库成员缺少有效 UUID 字段")?;
            ensure!(
                !uuid.is_empty() && library.insert(uuid, item).is_none(),
                "ARSENAL_DUPLICATE_ID modsLibrary 包含空 ID 或重复来源 ID"
            );
        }
        Ok(library)
    }

    pub fn ordered_profiles(&self) -> Vec<&str> {
        let mut known = BTreeSet::new();
        self.profile_order
            .iter()
            .flatten()
            .map(String::as_str)
            .chain(self.mods_list.keys().map(String::as_str))
            .filter(|key| self.mods_list.contains_key(*key) && known.insert(*key))
            .collect()
    }
}

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = Unique;
            fn expecting(&self, fmt: &mut Formatter<'_>) -> std::fmt::Result {
                fmt.write_str("JSON without duplicate object keys")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(Unique(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(Unique(Value::from(v)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Number::from_f64(v)
                    .map(Value::Number)
                    .map(Unique)
                    .ok_or_else(|| E::custom("non-finite JSON number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Unique(Value::String(v.into())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(Unique(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
                let mut list = Vec::new();
                while let Some(Unique(item)) = seq.next_element()? {
                    list.push(item);
                }
                Ok(Unique(Value::Array(list)))
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut values = Map::new();
                while let Some((key, Unique(value))) = map.next_entry::<String, Unique>()? {
                    if values.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate object key"));
                    }
                }
                Ok(Unique(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MappedPath {
    Authorized(String),
    Candidate(String),
}

pub(super) fn portable_relative(raw: &str) -> Result<String> {
    path_parts(raw, false).map(|parts| parts.join("/"))
}

fn path_parts(raw: &str, absolute: bool) -> Result<Vec<String>> {
    let ascii = raw.replace('\\', "/");
    let path = if absolute {
        if ascii.as_bytes().get(1) == Some(&b':') {
            ensure!(
                ascii
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                    && ascii.as_bytes().get(2) == Some(&b'/'),
                "ARSENAL_PATH 不支持盘符相对路径"
            );
            &ascii[3..]
        } else {
            ascii.trim_start_matches('/')
        }
    } else {
        &ascii
    };
    ensure!(path.len() <= 8192, "ARSENAL_PATH 来源路径超出限额");
    let mut parts = Vec::new();
    for part in path.split('/') {
        let device = part
            .split('.')
            .next()
            .unwrap_or(part)
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let device_num = ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|n| {
                matches!(
                    n,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        ensure!(
            !part.is_empty()
                && !part.ends_with([' ', '.'])
                && !part
                    .chars()
                    .any(|ch| ch.is_control()
                        || matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
                && !matches!(
                    device.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !device_num,
            "ARSENAL_PATH 来源路径包含不安全的路径段"
        );
        parts.push(part.to_owned());
    }
    ensure!(
        !parts.is_empty() && parts.len() <= 32,
        "ARSENAL_PATH 来源路径层数超出限额"
    );
    Ok(parts)
}

pub(super) fn resolve_path(mods: &Path, raw: &str) -> Result<MappedPath> {
    let ascii = raw.replace('\\', "/");
    let absolute = ascii.starts_with('/') || ascii.as_bytes().get(1) == Some(&b':');
    let parts = path_parts(&ascii, absolute)?;
    if !absolute {
        return Ok(MappedPath::Authorized(parts.join("/")));
    }
    let canonical_text = fsx::display(mods).replace('\\', "/");
    if let Some(relative) = ascii
        .strip_prefix(&canonical_text)
        .and_then(|suffix| suffix.strip_prefix('/'))
    {
        return Ok(MappedPath::Authorized(portable_relative(relative)?));
    }
    let basename = parts
        .last()
        .context("ARSENAL_PATH 外部绝对路径没有目录名")?;
    Ok(MappedPath::Candidate(basename.clone()))
}

pub(super) struct ModRoot<'a> {
    path: &'a Path,
}

impl<'a> ModRoot<'a> {
    pub fn check(path: &'a Path) -> Result<Self> {
        Ok(Self { path })
    }

    pub fn existing_path(&self, relative: &str, direct: bool) -> Result<PathBuf> {
        let relative = portable_relative(relative)?;
        ensure!(
            !direct || !relative.contains('/'),
            "ARSENAL_PATH 迁机候选只允许授权库的直接子目录"
        );
        let mut at = self.path.to_path_buf();
        for component in relative.split('/') {
            // Exact directory entry lookup avoids a case-insensitive filesystem silently picking a different name.
            let entry = fs::read_dir(&at)?
                .filter_map(std::result::Result::ok)
                .find(|entry| entry.file_name() == component);
            let Some(entry) = entry else {
                bail!("ARSENAL_MOD_MISSING 授权库未找到来源目录")
            };
            at = fsx::strict(&entry.path())?;
            ensure!(
                at.starts_with(self.path) && at != self.path,
                "ARSENAL_PATH 来源越过已授权的 MOD 库"
            );
            ensure!(at.is_dir(), "ARSENAL_MOD_MISSING 来源 MOD 必须为目录");
        }
        Ok(at)
    }

    pub fn game_like(&self, path: &Path) -> bool {
        fsx::game_like_with(path, |base, relative| self.game_marker(base, relative))
    }

    fn game_marker(&self, base: &Path, relative: &Path) -> bool {
        // The caller passed a checked source and these are optional marker paths.
        let mut at = base.to_path_buf();
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            at.push(component.as_os_str());
            let Ok(metadata) = fs::symlink_metadata(&at) else {
                return false;
            };
            let leaf = components.peek().is_none();
            if fsx::link(&metadata) {
                // A linked marker suffices as a warning by its name alone.
                // A linked intermediate directory is never followed.
                return leaf;
            }
            if !leaf && !metadata.is_dir() {
                return false;
            }
        }
        true
    }
}
