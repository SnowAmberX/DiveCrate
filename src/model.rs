//! Small editable state. Asset bytes and immutable package indexes live outside this snapshot.
use crate::package::{self, Package};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;

pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    #[serde(default)]
    pub enabled: BTreeSet<usize>,
    #[serde(default)]
    pub children: BTreeMap<usize, usize>,
}

impl Options {
    pub fn groups(&self, pkg: &Package) -> Result<Vec<usize>> {
        package::selected(pkg, &self.choices(pkg)?)
    }

    pub(crate) fn choices(&self, pkg: &Package) -> Result<BTreeMap<usize, Option<usize>>> {
        for (p, c) in &self.children {
            ensure!(
                pkg.options
                    .get(*p)
                    .and_then(|o| o.children.get(*c))
                    .is_some(),
                "BAD_CHOICE 选中的子项不存在"
            );
        }
        ensure!(
            self.enabled.iter().all(|i| *i < pkg.options.len()),
            "BAD_CHOICE 可选内容已变化"
        );
        Ok(self
            .enabled
            .iter()
            .map(|i| (*i, self.children.get(i).copied()))
            .collect())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub build_id: String,
    pub options: Options,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Work {
    pub id: String,
    pub name: String,
    pub guid: Option<String>,
    pub loader: bool,
    pub selected: Selection,
    pub builds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arsenal_sources: Vec<ArsenalRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_settings: Option<crate::updates::Settings>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArsenalSource {
    pub tags: BTreeSet<String>,
    pub nexus_data: BTreeMap<String, serde_json::Value>,
}

impl ArsenalSource {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.nexus_data.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArsenalRecord {
    pub build_id: String,
    #[serde(flatten)]
    pub source: ArsenalSource,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub mod_id: String,
    pub enabled: bool,
    #[serde(default)]
    pub section: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub members: Vec<Member>,
    #[serde(default)]
    pub migration: Option<String>,
    #[serde(default)]
    pub reviewed: Option<String>,
}
impl Profile {
    pub fn new(name: &str) -> Self {
        Self {
            id: id(),
            name: name.into(),
            revision: 1,
            members: vec![],
            migration: None,
            reviewed: None,
        }
    }
    pub fn enabled(&self, mid: &str) -> bool {
        self.members.iter().any(|m| m.mod_id == mid && m.enabled)
    }
    pub fn set(&mut self, mid: &str, enabled: bool) {
        if let Some(m) = self.members.iter_mut().find(|m| m.mod_id == mid) {
            m.enabled = enabled
        } else {
            self.members.push(Member {
                mod_id: mid.into(),
                enabled,
                section: String::new(),
            })
        }
        self.revision += 1;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub id: String,
    pub rev: u64,
    pub active: String,
    pub profiles: Vec<Profile>,
    pub works: Vec<Work>,
    pub loader: Option<String>,
    #[serde(default = "check_prerelease_default")]
    pub check_prerelease: bool,
    #[serde(default = "check_on_startup_default")]
    pub check_on_startup: bool,
    #[serde(default)]
    pub auto_download: bool,
}

fn check_on_startup_default() -> bool {
    true
}

fn check_prerelease_default() -> bool {
    true
}

impl Default for State {
    fn default() -> Self {
        let p = Profile::new("默认");
        Self {
            id: id(),
            rev: 1,
            active: p.id.clone(),
            profiles: vec![p],
            works: vec![],
            loader: None,
            check_prerelease: check_prerelease_default(),
            check_on_startup: check_on_startup_default(),
            auto_download: false,
        }
    }
}

pub fn label(s: &str) -> Result<String> {
    let name = s.trim().to_owned();
    ensure!(
        !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(|c| c.is_control()),
        "INVALID_NAME 名称须为 1 到 80 个可见字符"
    );
    Ok(name)
}
fn key(s: &str) -> String {
    s.trim().nfc().collect::<String>().to_lowercase()
}

impl State {
    pub fn target(&self, pid: &str) -> Result<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.id == pid)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND 找不到预设"))
    }
    pub fn profile(&self) -> Result<&Profile> {
        self.target(&self.active)
    }
    pub fn current_mut(&mut self) -> Result<&mut Profile> {
        self.profiles
            .iter_mut()
            .find(|p| p.id == self.active)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND 找不到当前预设"))
    }
    pub fn work(&self, mid: &str) -> Result<&Work> {
        self.works
            .iter()
            .find(|m| m.id == mid)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND 找不到 MOD"))
    }
    pub fn work_mut(&mut self, mid: &str) -> Result<&mut Work> {
        self.works
            .iter_mut()
            .find(|m| m.id == mid)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND 找不到 MOD"))
    }
    pub fn check_name(&self, name: &str, except: &str) -> Result<String> {
        let n = label(name)?;
        ensure!(
            !self
                .profiles
                .iter()
                .any(|p| p.id != except && key(&p.name) == key(&n)),
            "NAME_CONFLICT 已经有同名预设"
        );
        Ok(n)
    }
    pub fn add(&mut self, name: &str, copy: Option<&str>) -> Result<String> {
        let mut p = Profile::new(&self.check_name(name, "")?);
        if let Some(source) = copy {
            let src = self.target(source)?;
            p.members = src.members.clone();
            p.migration = src.migration.clone();
            // A review belongs to the profile where the player accepted the differences.
        }
        let pid = p.id.clone();
        self.profiles.push(p);
        Ok(pid)
    }
    pub fn rename(&mut self, pid: &str, name: &str) -> Result<()> {
        let n = self.check_name(name, pid)?;
        let p = self
            .profiles
            .iter_mut()
            .find(|p| p.id == pid)
            .ok_or_else(|| anyhow::anyhow!("NOT_FOUND 找不到预设"))?;
        p.name = n;
        p.revision += 1;
        Ok(())
    }
    pub fn delete(&mut self, pid: &str, confirmed: &str) -> Result<()> {
        ensure!(
            self.profiles.len() > 1 && self.active != pid,
            "IN_USE 请先切换到其他预设"
        );
        ensure!(
            self.target(pid)?.name == confirmed,
            "STALE_CONFIRM 预设名称已变化"
        );
        self.profiles.retain(|p| p.id != pid);
        Ok(())
    }
    pub fn edit(&mut self, pid: &str, edits: &[Edit]) -> Result<()> {
        ensure!(
            pid == self.active && !edits.is_empty(),
            "STALE_PROFILE 请重新打开当前预设"
        );
        for e in edits {
            match e {
                Edit::Enable { mod_id, enabled } => {
                    ensure!(
                        !self.work(mod_id)?.loader,
                        "LOADER_GLOBAL 加载器只能在侧栏切换"
                    );
                    self.current_mut()?.set(mod_id, *enabled);
                }
                Edit::Move { mod_ids, before } => {
                    let ids = mod_ids.iter().collect::<BTreeSet<_>>();
                    ensure!(
                        !ids.is_empty()
                            && ids.len() == mod_ids.len()
                            && !before.as_ref().is_some_and(|b| ids.contains(b)),
                        "BAD_ORDER 排序项无效"
                    );
                    let p = self.current_mut()?;
                    let (chosen, mut rest): (Vec<_>, Vec<_>) =
                        p.members.drain(..).partition(|m| ids.contains(&m.mod_id));
                    ensure!(chosen.len() == ids.len(), "NOT_FOUND 部分成员已变化");
                    let dest = match before {
                        Some(b) => rest
                            .iter()
                            .position(|m| &m.mod_id == b)
                            .ok_or_else(|| anyhow::anyhow!("BAD_ORDER 目标位置已变化"))?,
                        None => rest.len(),
                    };
                    rest.splice(dest..dest, chosen);
                    p.members = rest;
                    p.revision += 1;
                }
                Edit::Remove { mod_id } => {
                    let p = self.current_mut()?;
                    let Some(i) = p.members.iter().position(|m| m.mod_id == *mod_id) else {
                        bail!("NOT_FOUND 该预设中没有此 MOD")
                    };
                    p.members.remove(i);
                    p.revision += 1;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Edit {
    Enable {
        mod_id: String,
        enabled: bool,
    },
    Move {
        mod_ids: Vec<String>,
        before: Option<String>,
    },
    Remove {
        mod_id: String,
    },
}

pub(crate) struct MdlRelease {
    pub version: &'static str,
    pub hub_version: &'static str,
    pub runtime_version: &'static str,
    #[cfg(windows)]
    pub runtime_size: u64,
    #[cfg(windows)]
    pub runtime_sha256: &'static str,
}

// BUILD.json, patch hashes and Data Hub 0.7.5 documentation from the verified distribution.
pub(crate) const MDL36: MdlRelease = MdlRelease {
    version: "3.6.0-dev.1",
    hub_version: "0.7.5",
    runtime_version: "0.5.0",
    #[cfg(windows)]
    runtime_size: 9_356_648,
    #[cfg(windows)]
    runtime_sha256: "403169283b99f93506a2848684906591a3ee9e804d73d3e7338022b65cab582a",
};

const MDL36_GUID: &str = "be5108de-20d9-4f75-bfc6-b63307c70cbe";
const MDL36_ENTRY: &str = "MDL3/9ba626afa44a3aa3.patch_0";
const MDL36_HUB: &str = "Addon/9ba626afa44a3aa3.patch_0";
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const MDL36_FILES: [(&str, &str); 5] = [
    (
        MDL36_ENTRY,
        "95815c1497022506cc49148f6b8ad6226439c5af8073afe806d5d887fa713c28",
    ),
    (
        "MDL3/9ba626afa44a3aa3.patch_0.stream",
        "2644c32088322a1953228ade0d7c53157a89c05736c806c8e076efff33091d41",
    ),
    (
        MDL36_HUB,
        "c3d3b7d0eb91ccb0b06ff5b1e825edae6dfc1c4e57251459a42a6419e48e8d88",
    ),
    ("Addon/9ba626afa44a3aa3.patch_0.stream", EMPTY_SHA256),
    ("Addon/9ba626afa44a3aa3.patch_0.gpu_resources", EMPTY_SHA256),
];

pub(crate) const UNVERIFIED_MDL_NOTE: &str =
    "文件与已核验的 MDL3 发布包不一致，可能是其他版本或内容已改动。此包不会作为主加载器启用。";

pub(crate) enum LoaderRecognition {
    Known(&'static MdlRelease),
    UnverifiedMdl,
    Other,
}

pub(crate) fn recognize_loader(pkg: &Package) -> LoaderRecognition {
    let same_guid = pkg.guid.as_deref() == Some(MDL36_GUID);
    let same_options = pkg.options.len() == 2
        && pkg.options[0].include == ["MDL3"]
        && pkg.options[1].include == ["Addon"]
        && pkg.options.iter().all(|o| o.children.is_empty());
    if !same_guid && !same_options {
        return LoaderRecognition::Other;
    }
    let files = pkg
        .groups
        .iter()
        .flat_map(|g| &g.files)
        .map(|f| (f.path.as_str(), f.sha256.as_str()))
        .collect::<BTreeMap<_, _>>();
    if same_guid
        && same_options
        && pkg.groups.iter().map(|g| g.files.len()).sum::<usize>() == MDL36_FILES.len()
        && files == BTreeMap::from(MDL36_FILES)
    {
        LoaderRecognition::Known(&MDL36)
    } else if same_guid || (files.contains_key(MDL36_ENTRY) && files.contains_key(MDL36_HUB)) {
        LoaderRecognition::UnverifiedMdl
    } else {
        LoaderRecognition::Other
    }
}

/// A name, GUID or script alone cannot assign the main loader role.
pub fn known_loader(pkg: &Package) -> bool {
    matches!(recognize_loader(pkg), LoaderRecognition::Known(_))
}

pub fn fingerprint(pkg: &Package) -> Result<String> {
    let mut files = pkg
        .groups
        .iter()
        .flat_map(|g| &g.files)
        .map(|f| (&f.path, f.size, &f.sha256))
        .collect::<Vec<_>>();
    files.sort();
    digest(&(&pkg.guid, &pkg.name, &pkg.description, &pkg.options, files))
}
pub fn stats(pkg: &Package, indices: &[usize]) -> serde_json::Value {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut rows = 0usize;
    let mut empty = 0usize;
    let mut keys = BTreeSet::new();
    for i in indices {
        let g = &pkg.groups[*i];
        files += g.files.len();
        rows += g.resources.len();
        for f in &g.files {
            bytes += f.size;
            empty += usize::from(f.size == 0)
        }
        for r in &g.resources {
            keys.insert((r.kind, r.name));
        }
    }
    serde_json::json!({"groups":indices.len(),"files":files,"bytes":bytes,"resources":rows,"unique":keys.len(),"empty":empty})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_recognition_uses_the_known_patch_and_options() {
        let mut pkg: Package = serde_json::from_value(serde_json::json!({
            "guid":MDL36_GUID,"name":"改名后的加载器","description":"其他版本号",
            "options":[
                {"name":"主项","description":"","include":["MDL3"],"children":[]},
                {"name":"Data Hub","description":"","include":["Addon"],"children":[]},
            ],
            "groups":[{
                "archive":"9ba626afa44a3aa3","number":0,"resources":[],
                "files":MDL36_FILES.map(|(path,sha)| serde_json::json!({
                    "path":path,"sha256":sha,"size":0,
                })),
            }],
            "warnings":[],
        }))
        .unwrap();
        assert!(matches!(
            recognize_loader(&pkg),
            LoaderRecognition::Known(release) if release.version == "3.6.0-dev.1"
        ));
        let correct = pkg.groups[0].files[0].clone();
        pkg.groups[0].files[0].sha256 = "00".repeat(32);
        assert!(matches!(
            recognize_loader(&pkg),
            LoaderRecognition::UnverifiedMdl
        ));
        pkg.groups[0].files[0] = correct.clone();
        pkg.groups[0].files.push(correct);
        assert!(!known_loader(&pkg));
        pkg.groups[0].files.pop();
        pkg.options.swap(0, 1);
        assert!(matches!(
            recognize_loader(&pkg),
            LoaderRecognition::UnverifiedMdl
        ));
        pkg.options.swap(0, 1);
        pkg.guid = None;
        assert!(matches!(
            recognize_loader(&pkg),
            LoaderRecognition::UnverifiedMdl
        ));
        pkg.name = "MDL3.6 预览版 3.6.0-dev.1".into();
        pkg.groups.clear();
        assert!(matches!(recognize_loader(&pkg), LoaderRecognition::Other));
    }
}
