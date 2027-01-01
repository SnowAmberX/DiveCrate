use super::inventory::{Inventory, basename, clean_path, parent};
use super::{Asset, Choice, Group, group_directory};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use uuid::Uuid;

const MAX_OPTIONS: usize = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    version: Option<u64>,
    guid: Option<String>,
    name: Option<String>,
    description: Option<String>,
    options: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OptionDocument {
    name: String,
    description: Option<String>,
    include: Option<Vec<String>>,
    sub_options: Option<Vec<OptionDocument>>,
}

type Description = (String, Option<String>, String, Vec<Choice>);

pub(super) fn parse(
    asset: &Asset,
    fallback_name: &str,
    groups: &[Group],
    inventory: &mut Inventory,
) -> Result<Description> {
    let bytes = fs::read(&asset.source)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let validity = || {
        format!(
            "INVALID_MANIFEST: 清单字段或 JSON 格式不支持 {:?}",
            asset.path
        )
    };
    let document: Document = serde_json::from_slice(bytes).with_context(validity)?;
    let options = match (document.version, document.options) {
        (Some(1), Some(options)) => {
            let input: Vec<OptionDocument> =
                serde_json::from_value(options).with_context(validity)?;
            let mut remaining = MAX_OPTIONS;
            input
                .into_iter()
                .map(|item| build_choice(item, false, &mut remaining))
                .collect::<Result<_>>()?
        }
        (Some(1), None) => Vec::new(),
        (None, Some(options)) => {
            let names: Vec<String> = serde_json::from_value(options).with_context(|| {
                format!(
                    "UNSUPPORTED_MANIFEST: 无 Version 的清单仅支持传统 Options 字符串数组 {:?}",
                    asset.path
                )
            })?;
            legacy_choices(names, groups, inventory)?
        }
        (version, _) => bail!(
            "UNSUPPORTED_MANIFEST: 不支持清单 Version={version:?} {:?}",
            asset.path
        ),
    };
    let guid = document
        .guid
        .as_deref()
        .and_then(|text| Uuid::parse_str(text).ok())
        .map(|guid| guid.to_string());
    if guid.is_none() {
        inventory.warn("清单 GUID 缺失或无效，将使用本地作品身份。".to_owned());
    }
    let name = document
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| fallback_name.to_owned());
    Ok((
        name,
        guid,
        document.description.unwrap_or_default(),
        options,
    ))
}

fn build_choice(input: OptionDocument, child: bool, remaining: &mut usize) -> Result<Choice> {
    ensure!(
        *remaining > 0,
        "PACKAGE_LIMIT: 清单选项总数超过 {MAX_OPTIONS}"
    );
    *remaining -= 1;
    ensure!(
        !input.name.trim().is_empty(),
        "INVALID_MANIFEST: 清单含未命名选项"
    );
    let include = input
        .include
        .unwrap_or_default()
        .into_iter()
        .map(|path| clean_path(&path, false))
        .collect::<Result<Vec<_>>>()?;
    let children = input.sub_options.unwrap_or_default();
    ensure!(
        !child || children.is_empty(),
        "UNSUPPORTED_MANIFEST: 子选项不能再嵌套子选项 {:?}",
        input.name
    );
    let children = children
        .into_iter()
        .map(|child| build_choice(child, true, remaining))
        .collect::<Result<_>>()?;
    Ok(Choice {
        name: input.name,
        description: input.description.unwrap_or_default(),
        include,
        children,
    })
}

fn legacy_choices(
    names: Vec<String>,
    groups: &[Group],
    inventory: &mut Inventory,
) -> Result<Vec<Choice>> {
    ensure!(
        names.len() < MAX_OPTIONS,
        "PACKAGE_LIMIT: 传统清单选项总数超过 {MAX_OPTIONS}"
    );
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let directories = available_directories(groups);
    let mut by_name = BTreeMap::<&str, Vec<&str>>::new();
    for path in &directories {
        by_name.entry(basename(path)).or_default().push(path);
    }
    let mut seen = BTreeSet::new();
    let mut children = Vec::with_capacity(names.len());
    for name in names {
        let clean = clean_path(&name, false)?;
        let directory = if clean.contains('/') {
            directories.get(clean.as_str()).copied()
        } else {
            by_name
                .get(clean.as_str())
                .filter(|paths| paths.len() == 1)
                .map(|paths| paths[0])
        };
        let directory = directory.with_context(|| {
            format!("UNRESOLVED_CHOICE: 传统选项 {name:?} 无法唯一匹配大小写一致的成品目录")
        })?;
        ensure!(
            seen.insert(directory),
            "UNRESOLVED_CHOICE: 多个传统选项指向同一目录 {directory:?}"
        );
        children.push(Choice {
            name,
            description: String::new(),
            include: vec![directory.to_owned()],
            children: Vec::new(),
        });
    }
    inventory.warn("此来源使用传统清单。请选择一个已匹配的目录版本。".to_owned());
    Ok(vec![Choice {
        name: "版本".to_owned(),
        description: "清单中唯一匹配的目录版本。".to_owned(),
        include: Vec::new(),
        children,
    }])
}

fn available_directories(groups: &[Group]) -> BTreeSet<&str> {
    let mut directories = BTreeSet::new();
    for group in groups {
        let mut directory = group_directory(group);
        if directory.is_empty() {
            directories.insert(".");
        }
        while !directory.is_empty() {
            if !directories.insert(directory) {
                break;
            }
            directory = parent(directory);
        }
    }
    directories
}

fn choices_and_children(options: &[Choice]) -> impl Iterator<Item = &Choice> {
    options
        .iter()
        .flat_map(|choice| std::iter::once(choice).chain(&choice.children))
}

fn declared_directories(options: &[Choice]) -> BTreeSet<&str> {
    choices_and_children(options)
        .flat_map(|choice| choice.include.iter().map(String::as_str))
        .collect()
}

fn owner<'a>(group: &'a Group, declared: &BTreeSet<&str>) -> Option<&'a str> {
    let mut directory = group_directory(group);
    if directory.is_empty() {
        return declared.contains(".").then_some(".");
    }
    while !directory.is_empty() {
        if declared.contains(directory) {
            return Some(directory);
        }
        directory = parent(directory);
    }
    None
}

pub(super) fn report_incomplete(groups: &[Group], options: &[Choice], inventory: &mut Inventory) {
    if options.is_empty() {
        return;
    }
    let available = available_directories(groups);
    let declared = declared_directories(options);
    for choice in choices_and_children(options) {
        for path in &choice.include {
            if !available.contains(path.as_str()) {
                inventory.warn(format!(
                    "选项 {:?} 的目录 {path:?} 未找到成品 patch，名称区分大小写。",
                    choice.name
                ));
            }
        }
    }
    let omitted = groups
        .iter()
        .filter(|group| owner(group, &declared).is_none())
        .count();
    if omitted != 0 {
        inventory.warn(format!(
            "有 {omitted} 组 patch 位于清单未声明的目录，未纳入可选内容。"
        ));
    }
}

pub(super) struct IncludedDirectory {
    pub declaration: usize,
    pub options: BTreeSet<super::OptionSource>,
}

pub(super) fn selected<T>(
    groups: &[Group],
    options: &[Choice],
    choices: &BTreeMap<usize, Option<usize>>,
    map: impl Fn(usize, Option<&IncludedDirectory>) -> T,
) -> Result<Vec<T>> {
    if options.is_empty() {
        return Ok((0..groups.len()).map(|index| map(index, None)).collect());
    }
    if choices.is_empty() {
        return Ok(Vec::new());
    }
    let declared = declared_directories(options);
    let available = available_directories(groups);
    let mut requested = BTreeMap::<&str, IncludedDirectory>::new();
    let mut declaration = 0;
    for (&index, &child_index) in choices {
        let choice = options
            .get(index)
            .with_context(|| format!("UNRESOLVED_CHOICE: 主项编号 {index} 超出范围"))?;
        let child = match (choice.children.is_empty(), child_index) {
            (true, None) => None,
            (false, Some(child)) => Some(choice.children.get(child).with_context(|| {
                format!(
                    "UNRESOLVED_CHOICE: 选项 {:?} 的子项编号 {child} 超出范围",
                    choice.name
                )
            })?),
            (false, None) => bail!(
                "UNRESOLVED_CHOICE: 选项 {:?} 启用时必须选一个子项",
                choice.name
            ),
            (true, Some(_)) => bail!("UNRESOLVED_CHOICE: 选项 {:?} 没有子项", choice.name),
        };
        let parent = (choice, None);
        let child = child.map(|item| (item, child_index));
        for (item, variant) in std::iter::once(parent).chain(child) {
            for path in &item.include {
                ensure!(
                    available.contains(path.as_str()),
                    "UNRESOLVED_CHOICE: 选项 {:?} 的目录 {path:?} 缺少成品 patch",
                    item.name
                );
                requested
                    .entry(path)
                    .or_insert_with(|| {
                        let first = declaration;
                        declaration += 1;
                        IncludedDirectory {
                            declaration: first,
                            options: BTreeSet::new(),
                        }
                    })
                    .options
                    .insert(super::OptionSource {
                        option: index,
                        variant,
                    });
            }
        }
    }
    let mut satisfied = BTreeSet::new();
    let mut selected = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        if let Some(reasons) = owner(group, &declared).and_then(|path| requested.get(path)) {
            selected.push(map(index, Some(reasons)));
            satisfied.extend(reasons.options.iter().map(|source| source.option));
        }
    }
    for choice in choices.keys() {
        ensure!(
            satisfied.contains(choice),
            "UNRESOLVED_CHOICE: 选项 {:?} 没有可部署文件",
            options[*choice].name
        );
    }
    Ok(selected)
}
