#[cfg(windows)]
pub(crate) mod live;
#[cfg(windows)]
mod live_windows;
#[cfg(test)]
mod settings_recovery;
mod settings_schema;
#[cfg(windows)]
pub use live_windows::current_root as system_settings_root;
#[cfg(windows)]
pub(crate) use live_windows::known_directory;
pub use settings_schema::step_slider;

use crate::fsx::{self, Identity};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use settings_schema::{Definition, valid_name};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek};
use std::ops::Range;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

const DESCRIPTOR: &str = "_options.json";
const SETTINGS: &str = "_settings.txt";
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Panel {
    pub id: String,
    pub name: String,
    pub fields: Vec<Field>,
    pub notice: Option<String>,
    pub version: Option<String>,
    pub digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub value: String,
    pub choices: Vec<String>,
    pub min: Option<String>,
    pub max: Option<String>,
    pub step: Option<String>,
    pub read_only: bool,
    pub page: Option<String>,
    pub description: Option<String>,
    pub has_value: bool,
    pub default_value: Option<String>,
    pub notice: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackagePreview {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub fields: Vec<Field>,
}

impl PackagePreview {
    pub(crate) fn search_text(&self) -> String {
        self.fields
            .iter()
            .flat_map(|field| {
                [
                    field.page.as_deref().unwrap_or_default(),
                    field.key.as_str(),
                    field.label.as_str(),
                    field.description.as_deref().unwrap_or_default(),
                ]
                .into_iter()
                .chain(field.choices.iter().map(String::as_str))
            })
            .flat_map(|label| {
                label
                    .chars()
                    .take(256)
                    .flat_map(char::to_lowercase)
                    .chain([' '])
            })
            .take(32_768)
            .collect()
    }
}

pub(crate) fn description_id(name: &str) -> Option<&str> {
    name.strip_suffix(DESCRIPTOR).filter(|id| valid_stem(id))
}

/// Preview defaults from a package descriptor without accessing any live path.
pub(crate) fn package_preview(name: &str, content: &[u8]) -> Option<PackagePreview> {
    let id = description_id(name)?;
    if content.len() > MAX_BYTES {
        return None;
    }
    let definition = Definition::parse(content).ok()?;
    let settings_name = format!("{id}{SETTINGS}");
    let version = definition.valid_version()?.to_owned();
    if definition.stale || definition.settings.as_deref() != Some(settings_name.as_str()) {
        return None;
    }
    let mut fields = definition.fields().ok()?;
    if fields
        .iter()
        .all(|field| settings_schema::layout(&field.kind))
    {
        return None;
    }
    for field in &mut fields {
        field.read_only = true;
    }
    Some(PackagePreview {
        id: id.to_owned(),
        name: definition.title(id),
        version,
        fields,
    })
}

pub fn inspect(root: &Path) -> Result<Vec<Panel>> {
    let root = Source::open(root)?;
    let entries = Entries::list(&root)?;
    let mut panels = Vec::new();
    for id in &entries.panels {
        panels.push(load(&root, &entries, id).panel);
    }
    root.verify()?;
    Ok(panels)
}

pub(crate) fn game_write_pending(store: &crate::store::Store) -> Result<bool> {
    let has_journal: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='mod_settings_writes')",
        [],
        |row| row.get(0),
    )?;
    if !has_journal {
        return Ok(false);
    }
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM mod_settings_writes WHERE stage='intent')",
        [],
        |row| row.get(0),
    )?)
}

pub fn render(
    root: &Path,
    id: &str,
    digest: &str,
    edits: &BTreeMap<String, String>,
) -> Result<Vec<u8>> {
    ensure!(valid_stem(id), "BAD_SETTINGS_ID 设置名称无效");
    let root = Source::open(root)?;
    let entries = Entries::list(&root)?;
    let loaded = load(&root, &entries, id);
    let bytes = render_loaded(&loaded, digest, edits)?;
    let snapshot = loaded
        .snapshot
        .context("SETTINGS_READ_ONLY 没有可用的已配对设置")?;
    root.verify()?;
    ensure!(
        root.read(&format!("{id}{DESCRIPTOR}"))?
            .same(&snapshot.descriptor)
            && root
                .read(&format!("{id}{SETTINGS}"))?
                .same(&snapshot.values),
        "SETTINGS_SOURCE_CHANGED 生成期间来源发生变化"
    );
    Ok(bytes)
}

fn render_loaded(
    loaded: &Loaded,
    digest: &str,
    edits: &BTreeMap<String, String>,
) -> Result<Vec<u8>> {
    ensure!(
        !loaded.panel.digest.is_empty(),
        "SETTINGS_READ_ONLY {}",
        loaded
            .panel
            .notice
            .as_deref()
            .unwrap_or("设置源不允许生成修改")
    );
    ensure!(
        loaded.panel.digest == digest,
        "SETTINGS_SOURCE_CHANGED 描述或原值已经变化，请先重新查看"
    );
    let snapshot = loaded
        .snapshot
        .as_ref()
        .context("SETTINGS_READ_ONLY 没有可用的已配对设置")?;
    let text = SettingsText::parse(&snapshot.values.bytes)?;
    let fields: BTreeMap<&str, &Field> = loaded
        .panel
        .fields
        .iter()
        .map(|field| (field.key.as_str(), field))
        .collect();
    let mut changes = Vec::new();
    let mut additions = String::new();
    for (key, value) in edits {
        let field = fields
            .get(key.as_str())
            .context("UNKNOWN_SETTING 修改项不在描述中")?;
        ensure!(!field.read_only, "SETTINGS_READ_ONLY 指定字段无法编辑");
        let normalized = settings_schema::normalize(field, value)?;
        if let Some(range) = text.ranges.get(key.as_str()) {
            if normalized.as_bytes() != &snapshot.values.bytes[range.clone()] {
                changes.push((range.clone(), normalized));
            }
        } else {
            additions.push_str(key);
            additions.push('=');
            additions.push_str(&normalized);
            additions.push_str(text.newline);
        }
    }
    if !additions.is_empty() {
        changes.push((text.end..text.end, additions));
    }
    changes.sort_by_key(|(range, _)| range.start);
    let mut bytes = Vec::with_capacity(snapshot.values.bytes.len());
    let mut previous_end = 0;
    for (range, value) in changes {
        bytes.extend_from_slice(&snapshot.values.bytes[previous_end..range.start]);
        bytes.extend_from_slice(value.as_bytes());
        previous_end = range.end;
    }
    bytes.extend_from_slice(&snapshot.values.bytes[previous_end..]);
    ensure!(
        bytes.len() <= MAX_BYTES,
        "SETTINGS_LIMIT 修改结果超过 1 MiB"
    );
    SettingsText::parse(&bytes)?;
    Ok(bytes)
}

struct Loaded {
    panel: Panel,
    snapshot: Option<Pair>,
}

struct Pair {
    descriptor: Snapshot,
    values: Snapshot,
}

fn load(root: &Source, entries: &Entries, id: &str) -> Loaded {
    let mut panel = Panel {
        id: id.to_owned(),
        name: id.to_owned(),
        fields: Vec::new(),
        notice: None,
        version: None,
        digest: String::new(),
    };
    match load_fields(root, entries, &mut panel) {
        Ok(snapshot) => Loaded {
            panel,
            snapshot: Some(snapshot),
        },
        Err(error) => {
            for field in &mut panel.fields {
                field.read_only = true;
            }
            // Error messages are selected by this module and never contain source values.
            panel.notice = Some(error.to_string());
            Loaded {
                panel,
                snapshot: None,
            }
        }
    }
}

fn load_fields(root: &Source, entries: &Entries, panel: &mut Panel) -> Result<Pair> {
    let description_name = format!("{}{DESCRIPTOR}", panel.id);
    let values_name = format!("{}{SETTINGS}", panel.id);
    entries.verify_name(&description_name)?;
    let descriptor = root
        .read(&description_name)
        .context("SETTINGS_DESCRIPTION_UNSAFE 无法安全读取设置描述")?;
    let definition = Definition::parse(&descriptor.bytes)?;
    panel.name = definition.title(&panel.id);
    panel.version = definition.valid_version().map(str::to_owned);
    panel.fields = definition.fields()?;
    ensure!(
        definition.settings.as_deref() == Some(&values_name),
        "SETTINGS_TARGET_MISMATCH 描述没有精确指向同名设置文件"
    );
    entries.verify_name(&values_name)?;
    let values = root
        .read(&values_name)
        .context("SETTINGS_VALUE_UNSAFE 无法安全读取配对设置")?;
    let text = SettingsText::parse(&values.bytes)?;
    let mut matches = 0usize;
    let mut bindings = BTreeMap::<String, usize>::new();
    for field in &mut panel.fields {
        if settings_schema::layout(&field.kind) {
            continue;
        }
        if let Some(value) = text.value(&field.key) {
            field.has_value = true;
            field.value = value.to_owned();
            match settings_schema::normalize(field, value) {
                Ok(normalized) => {
                    matches += 1;
                    if field.kind == "key" && !normalized.is_empty() {
                        *bindings.entry(normalized).or_default() += 1;
                    }
                }
                Err(_) => {
                    field.read_only = true;
                    field
                        .notice
                        .get_or_insert_with(|| "现有值与支持的格式不一致，保留原值。".to_owned());
                }
            }
        }
    }
    for field in &mut panel.fields {
        if field.kind == "key"
            && bindings
                .get(&field.value.trim().to_ascii_lowercase())
                .is_some_and(|&count| count > 1)
        {
            field
                .notice
                .get_or_insert_with(|| "此按键也用于本面板的其他字段。".to_owned());
        }
    }
    ensure!(
        !definition.stale,
        "SETTINGS_DESCRIPTION_STALE 描述已过期，请让 MOD 重新生成并核对配置"
    );
    let version = definition
        .valid_version()
        .context("SETTINGS_VERSION_UNSUPPORTED 描述版本缺失或不受支持")?;
    ensure!(
        text.value("settings_version")
            .is_none_or(|declared| declared == version),
        "SETTINGS_VERSION_MISMATCH 描述与现有设置版本不一致"
    );
    ensure!(
        matches != 0,
        "SETTINGS_NOT_INITIALIZED 没有可核实的配置值，请让 MOD 生成并核对配置"
    );
    panel.digest = pair_digest(root.id, &descriptor, &values);
    Ok(Pair { descriptor, values })
}

struct Entries {
    panels: Vec<String>,
    names: BTreeSet<String>,
    equivalent: BTreeMap<String, usize>,
}

impl Entries {
    fn list(source: &Source) -> Result<Self> {
        let mut panels = Vec::new();
        let mut names = BTreeSet::new();
        let mut equivalent = BTreeMap::new();
        for entry in fs::read_dir(source.anchor()).context("SETTINGS_ROOT 无法列出已选设置目录")?
        {
            let entry = entry.context("SETTINGS_ROOT 无法列出已选设置目录")?;
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            let lowercase = name.to_ascii_lowercase();
            if !lowercase.ends_with(SETTINGS) && !lowercase.ends_with(DESCRIPTOR) {
                continue;
            }
            if let Some(id) = description_id(&name) {
                panels.push(id.to_owned());
            }
            *equivalent.entry(equivalent_name(&name)).or_default() += 1;
            names.insert(name);
        }
        panels.sort();
        Ok(Self {
            panels,
            names,
            equivalent,
        })
    }

    fn verify_name(&self, name: &str) -> Result<()> {
        ensure!(
            self.names.contains(name),
            "SETTINGS_FILE_MISSING 未找到精确配对的文件"
        );
        ensure!(
            self.equivalent.get(&equivalent_name(name)) == Some(&1),
            "SETTINGS_NAME_COLLISION 存在等价的设置文件名"
        );
        Ok(())
    }
}

fn equivalent_name(name: &str) -> String {
    name.trim_end_matches(['.', ' '])
        .nfc()
        .flat_map(char::to_uppercase)
        .nfc()
        .collect()
}

fn valid_stem(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 240
        && name != "."
        && name != ".."
        && !name.ends_with([' ', '.'])
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

struct Snapshot {
    identity: Identity,
    bytes: Vec<u8>,
}

impl Snapshot {
    fn same(&self, other: &Self) -> bool {
        self.identity == other.identity && self.bytes == other.bytes
    }
}

fn pair_digest(root: Identity, descriptor: &Snapshot, values: &Snapshot) -> String {
    let mut sha = Sha256::new();
    sha.update(b"DiveCrate MOD settings preview v1\0");
    sha.update(root.volume.to_le_bytes());
    sha.update(root.index.to_le_bytes());
    for snapshot in [descriptor, values] {
        sha.update(snapshot.identity.volume.to_le_bytes());
        sha.update(snapshot.identity.index.to_le_bytes());
        sha.update((snapshot.bytes.len() as u64).to_le_bytes());
        sha.update(&snapshot.bytes);
    }
    hex::encode(sha.finalize())
}

struct Source {
    directory: PathBuf,
    id: Identity,
    #[cfg(windows)]
    _handles: Vec<File>,
}

impl Source {
    fn open(path: &Path) -> Result<Self> {
        let directory = fsx::directory(path).context("SETTINGS_ROOT 设置目录无效或无法访问")?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };
            let mut components = directory
                .ancestors()
                .filter(|p| p.has_root())
                .collect::<Vec<_>>();
            components.reverse();
            let mut handles = Vec::new();
            for path in components {
                let handle = OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
                    .context("SETTINGS_ROOT 无法安全打开设置目录")?;
                let meta = handle.metadata()?;
                ensure!(
                    meta.is_dir() && !fsx::link(&meta),
                    "SETTINGS_ROOT 设置目录经过重解析点"
                );
                handles.push(handle);
            }
            let id = fsx::file_id(handles.last().context("SETTINGS_ROOT 设置目录没有身份")?)?;
            let source = Self {
                directory,
                id,
                _handles: handles,
            };
            source.verify()?;
            Ok(source)
        }
    }

    fn verify(&self) -> Result<()> {
        fsx::is_dir_id(&self.directory, self.id)
            .context("SETTINGS_ROOT_CHANGED 原设置目录已变化，请重新选择")
    }

    fn anchor(&self) -> PathBuf {
        #[cfg(windows)]
        {
            self.directory.clone()
        }
    }

    fn read(&self, name: &str) -> Result<Snapshot> {
        let path = self.anchor().join(name);
        let mut file = fsx::plain(&path, true)?;
        let identity = fsx::file_id(&file)?;
        let initial = read_limited(&mut file)?;
        file.rewind()?;
        let checked = read_limited(&mut file)?;
        ensure!(
            initial == checked
                && fsx::file_id(&file)? == identity
                && fsx::file_id(&fsx::plain(&path, true)?)? == identity,
            "SETTINGS_SOURCE_CHANGED 设置读取期间发生变化"
        );
        Ok(Snapshot {
            identity,
            bytes: initial,
        })
    }
}

fn read_limited(file: &mut File) -> Result<Vec<u8>> {
    ensure!(
        file.metadata()?.len() <= MAX_BYTES as u64,
        "SETTINGS_LIMIT 单个描述或设置文件超过 1 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "SETTINGS_LIMIT 单个描述或设置文件超过 1 MiB"
    );
    Ok(bytes)
}

struct SettingsText<'a> {
    data: &'a str,
    ranges: BTreeMap<&'a str, Range<usize>>,
    newline: &'a str,
    end: usize,
}

impl<'a> SettingsText<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        let data = std::str::from_utf8(bytes).context("SETTINGS_ENCODING 设置须为 UTF-8")?;
        ensure!(!data.contains('\0'), "SETTINGS_ENCODING 设置含 NUL");
        let text = data.strip_prefix('\u{feff}').unwrap_or(data);
        let mut offset = data.len() - text.len();
        let mut ranges = BTreeMap::new();
        let mut eol = "\n";
        let mut end = None;
        for raw in text.split_inclusive('\n') {
            ensure!(
                end.is_none(),
                "SETTINGS_MISSING_END 设置结尾须为独立的 #end"
            );
            let (line, newline) = if let Some(line) = raw.strip_suffix("\r\n") {
                (line, Some("\r\n"))
            } else if let Some(line) = raw.strip_suffix('\n') {
                (line, Some("\n"))
            } else {
                (raw, None)
            };
            ensure!(
                !line.contains('\r'),
                "SETTINGS_ENCODING 设置包含不支持的换行"
            );
            if line == "#end" {
                end = Some(offset);
            } else {
                if let Some((key, value)) = line.split_once('=').filter(|(key, _)| valid_name(key))
                {
                    let start = offset + key.len() + 1;
                    ensure!(
                        ranges.insert(key, start..start + value.len()).is_none(),
                        "SETTINGS_DUPLICATE_KEY 设置文件包含重复键"
                    );
                }
                if let Some(newline) = newline {
                    eol = newline;
                }
            }
            offset += raw.len();
        }
        let end = end.context("SETTINGS_MISSING_END 设置结尾须为独立的 #end")?;
        Ok(Self {
            data,
            ranges,
            newline: eol,
            end,
        })
    }

    fn value(&self, name: &str) -> Option<&'a str> {
        self.ranges.get(name).map(|range| &self.data[range.clone()])
    }
}
