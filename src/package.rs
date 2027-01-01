mod archive;
mod index;
mod inventory;
mod manifest;
mod source_fs;

use anyhow::{Context, Result, bail, ensure};
use inventory::{Inventory, MAX_TOTAL, basename, looks_like_patch, parent, relative};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub name: String,
    pub guid: Option<String>,
    pub description: String,
    pub options: Vec<Choice>,
    pub groups: Vec<Group>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) settings_previews: Vec<crate::settings::PackagePreview>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub name: String,
    pub description: String,
    pub include: Vec<String>,
    pub children: Vec<Choice>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct OptionSource {
    pub option: usize,
    pub variant: Option<usize>,
}

pub(crate) struct SelectedGroup {
    pub index: usize,
    pub declaration: usize,
    pub options: BTreeSet<OptionSource>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub archive: String,
    pub number: u32,
    pub files: Vec<Asset>,
    pub resources: Vec<Resource>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    #[serde(skip)]
    pub source: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub name: u64,
    pub kind: u64,
    pub hash: String,
}

/// Inspect one installation root. Returned source files belong to the caller's
/// scratch directory and remain available until the caller disposes of it.
pub fn scan(source: &Path, scratch: &Path) -> Result<Package> {
    scan_with_bare_include(source, scratch, None)
}

pub(crate) fn scan_with_bare_include(
    source: &Path,
    scratch: &Path,
    arsenal_include: Option<&str>,
) -> Result<Package> {
    let mut source = source_fs::open_source(source)?;
    let scratch = source_fs::open_source(scratch)?;
    ensure!(scratch.file.metadata()?.is_dir(), "读包暂存位置不是目录");
    let is_directory = source.file.metadata()?.is_dir();
    if is_directory {
        let source_canonical = source.path.canonicalize()?;
        let scratch_canonical = scratch.path.canonicalize()?;
        ensure!(
            !scratch_canonical.starts_with(source_canonical),
            "UNSAFE_PATH: 来源目录包含读包暂存目录"
        );
    } else if source
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(looks_like_patch)
    {
        bail!("SELECT_PATCH_DIRECTORY: 请选 patch 所在文件夹，以读取同组配套文件");
    }
    let stage = tempfile::Builder::new()
        .prefix("divecrate-package-")
        .tempdir_in(&scratch.path)
        .context("无法建立读包隔离目录")?;
    let mut inventory = if is_directory {
        let mut inventory = Inventory::new(MAX_TOTAL);
        source_fs::walk(
            &source,
            stage.path(),
            source_fs::identity(&scratch.file)?,
            &mut inventory,
        )?;
        inventory
    } else {
        archive::read(&mut source.file, &source.path, stage.path())?
    };
    let root = locate(&inventory)?;
    let manifest_path = if root.is_empty() {
        "manifest.json".to_owned()
    } else {
        format!("{root}/manifest.json")
    };
    let fallback_name = if root.is_empty() {
        let name = if is_directory {
            source.path.file_name()
        } else {
            source.path.file_stem()
        };
        name.and_then(|name| name.to_str()).unwrap_or("未命名 MOD")
    } else {
        basename(&root)
    };
    let manifests = manifest_roots(&inventory);
    // Arsenal's single-directory recipe is relative to the selected MOD folder.
    // Keep that prefix only when it is exactly the bare installation root that
    // would otherwise be flattened, and its patches all use that one directory.
    let keep_bare_prefix = is_directory
        && !root.is_empty()
        && arsenal_include == Some(root.as_str())
        && !manifests.contains(&root)
        && inventory.assets.keys().all(|path| {
            basename(path) == "manifest.json"
                || relative(path, &root).is_none()
                || parent(path) == root
        });
    // Descriptors are read-only metadata from the selected manifest's directory.
    // They do not participate in patch selection, package identity or deployment.
    let settings_previews = if manifests.contains(&root) {
        std::mem::take(&mut inventory.settings)
            .into_iter()
            .flatten()
            .filter(|(path, _)| parent(path) == root)
            .filter_map(|(path, bytes)| crate::settings::package_preview(basename(&path), &bytes))
            .collect()
    } else {
        Vec::new()
    };
    let mut root_assets = Vec::new();
    for (_, mut asset) in std::mem::take(&mut inventory.assets) {
        if basename(&asset.path) == "manifest.json" {
            inventory.assets.insert(asset.path.clone(), asset);
            continue;
        }
        if let Some(short_path) = relative(&asset.path, &root)
            && enclosing_manifest(&asset.path, &manifests).is_none_or(|owner| owner == root)
        {
            if !keep_bare_prefix {
                asset.path = short_path.to_owned();
            }
            root_assets.push(asset);
        }
    }
    let groups = index::group_assets(root_assets)?;
    ensure!(
        !groups.is_empty(),
        "MISSING_PATCH: 选中的安装根没有成品 patch"
    );

    let (name, guid, description, mut options) =
        if let Some(asset) = inventory.assets.remove(&manifest_path) {
            manifest::parse(&asset, fallback_name, &groups, &mut inventory)?
        } else {
            inventory.warn("此来源没有 manifest.json，未声明前置依赖。".to_owned());
            (fallback_name.to_owned(), None, String::new(), Vec::new())
        };
    if !options.is_empty() && groups.iter().any(|group| group_directory(group).is_empty()) {
        options.push(Choice {
            name: "根目录共用文件".to_owned(),
            description: "清单未声明归属的根目录 patch。".to_owned(),
            include: vec![".".to_owned()],
            children: Vec::new(),
        });
    }
    manifest::report_incomplete(&groups, &options, &mut inventory);
    report_excluded(&root, &mut inventory);
    let package = Package {
        name,
        guid,
        description,
        options,
        groups,
        warnings: inventory.warnings,
        settings_previews,
    };
    let _ = stage.keep();
    Ok(package)
}

fn manifest_roots(inventory: &Inventory) -> BTreeSet<String> {
    inventory
        .assets
        .keys()
        .filter(|path| basename(path) == "manifest.json")
        .map(|path| parent(path).to_owned())
        .collect()
}

fn enclosing_manifest<'a>(path: &'a str, manifests: &BTreeSet<String>) -> Option<&'a str> {
    let mut directory = parent(path);
    loop {
        if manifests.contains(directory) {
            return Some(directory);
        }
        if directory.is_empty() {
            return None;
        }
        directory = parent(directory);
    }
}

fn locate(inventory: &Inventory) -> Result<String> {
    let manifests = manifest_roots(inventory);
    let mut roots = BTreeSet::new();
    let mut bare = BTreeSet::new();
    for path in inventory
        .assets
        .keys()
        .filter(|path| basename(path) != "manifest.json")
    {
        if let Some(root) = enclosing_manifest(path, &manifests) {
            roots.insert(root);
        } else {
            bare.insert(parent(path));
        }
    }
    if let Some(mut common) = bare.first().copied() {
        for directory in &bare {
            while relative(directory, common).is_none() {
                common = parent(common);
            }
        }
        ensure!(
            bare.contains(common),
            "MULTIPLE_PACKAGES: 多个目录含有独立 patch，请选择各自的安装根"
        );
        roots.insert(common);
    }
    if roots.len() > 1 {
        let names: Vec<_> = roots.iter().take(8).collect();
        bail!("MULTIPLE_PACKAGES: 发现多个安装根 {names:?}，请选择较小范围");
    }
    if let Some(root) = roots.pop_first() {
        return Ok(root.to_owned());
    }
    if !manifests.is_empty() {
        bail!("MISSING_PATCH: 发现清单但没有可达成品，来源可能只含源码或缺少资源");
    }
    if !inventory.nested.is_empty() {
        let names = &inventory.nested[..inventory.nested.len().min(5)];
        bail!("NESTED_ARCHIVES: 外层没有成品 patch，请选择内层归档 {names:?}");
    }
    bail!("MISSING_PATCH: 来源没有可用的清单和成品 patch");
}

fn report_excluded(root: &str, inventory: &mut Inventory) {
    let executable: Vec<_> = inventory
        .excluded
        .iter()
        .filter(|path| relative(path, root).is_some())
        .take(5)
        .collect();
    if !executable.is_empty() {
        inventory.warn(format!("发现独立脚本或程序，读包已跳过 {executable:?}"));
    }
    if !inventory.nested.is_empty() {
        let names = &inventory.nested[..inventory.nested.len().min(5)];
        inventory.warn(format!("发现其他归档，未并入当前安装根 {names:?}"));
    }
}

fn group_directory(group: &Group) -> &str {
    group.files.first().map_or("", |file| parent(&file.path))
}

pub fn selected(pkg: &Package, choices: &BTreeMap<usize, Option<usize>>) -> Result<Vec<usize>> {
    manifest::selected(&pkg.groups, &pkg.options, choices, |index, _| index)
}

pub(crate) fn selected_sources(
    pkg: &Package,
    choices: &BTreeMap<usize, Option<usize>>,
) -> Result<Vec<SelectedGroup>> {
    manifest::selected(&pkg.groups, &pkg.options, choices, |index, sources| {
        SelectedGroup {
            index,
            declaration: sources.map_or(0, |source| source.declaration),
            options: sources
                .map(|source| source.options.clone())
                .unwrap_or_default(),
        }
    })
}
