use super::source::{OptionSpec, portable_relative};
use crate::model::Options;
use crate::package::{Choice, Package};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub(super) fn synthesize(package: &mut Package, definitions: &[OptionSpec]) -> Result<()> {
    let mut directories = BTreeSet::new();
    for group in &package.groups {
        for file in &group.files {
            let mut path = file.path.as_str();
            while let Some((directory, _)) = path.rsplit_once('/') {
                directories.insert(directory.to_owned());
                path = directory;
            }
        }
    }
    package.options = recipe(definitions, &directories, false)?;
    if !package.options.is_empty()
        && package.groups.iter().any(|group| {
            group
                .files
                .first()
                .is_some_and(|file| !file.path.contains('/'))
        })
    {
        // The recipe supplies no trusted attribution for the remaining root patch files.
        package.options.push(Choice {
            name: "根目录共用文件".to_owned(),
            description: "源选择没有声明根目录文件归属。".to_owned(),
            include: vec![".".to_owned()],
            children: Vec::new(),
        });
    }
    Ok(())
}

fn recipe(
    definitions: &[OptionSpec],
    directories: &BTreeSet<String>,
    child: bool,
) -> Result<Vec<Choice>> {
    let mut names = BTreeSet::new();
    definitions
        .iter()
        .map(|definition| {
            ensure!(
                names.insert(&definition.name),
                "ARSENAL_OPTION 外部配方有重复选项名"
            );
            let include = paths(definition.include.as_deref().unwrap_or_default())?
                .into_iter()
                .collect::<Vec<_>>();
            ensure!(
                include.iter().all(|path| directories.contains(path)),
                "ARSENAL_OPTION 外部配方无法验证 Include 目录"
            );
            let children = definition.suboptions.as_deref().unwrap_or_default();
            ensure!(
                !child || children.is_empty(),
                "ARSENAL_OPTION 外部配方含未支持的多层子选项"
            );
            let children = recipe(children, directories, true)?;
            ensure!(
                !include.is_empty() || !children.is_empty(),
                "ARSENAL_OPTION 外部配方缺少可验证目录"
            );
            Ok(Choice {
                name: definition.name.clone(),
                description: String::new(),
                include,
                children,
            })
        })
        .collect()
}

fn paths(paths: &[String]) -> Result<BTreeSet<String>> {
    paths.iter().map(|path| portable_relative(path)).collect()
}

fn locate(source: &OptionSpec, target: &[Choice]) -> Result<usize> {
    let mut matches = target
        .iter()
        .enumerate()
        .filter(|(_, choice)| choice.name == source.name);
    let (index, matched) = matches
        .next()
        .context("ARSENAL_OPTION 按原名无法定位选项")?;
    ensure!(
        matches.next().is_none(),
        "ARSENAL_OPTION 按原名定位到多个选项"
    );
    if let Some(include) = source.include.as_ref().filter(|paths| !paths.is_empty()) {
        ensure!(
            paths(include)? == paths(&matched.include)?,
            "ARSENAL_OPTION 选项名称与 Include 路径证据矛盾"
        );
    }
    Ok(index)
}

fn validate_level(source: &[OptionSpec], target: &[Choice]) -> Result<()> {
    let mut mapped = BTreeSet::new();
    for item in source {
        let index = locate(item, target)?;
        ensure!(
            mapped.insert(index),
            "ARSENAL_OPTION 来源层级使用了重复的选项名"
        );
        if let Some(children) = &item.suboptions {
            validate_level(children, &target[index].children)?;
        }
    }
    Ok(())
}

pub(super) fn restore(package: &Package, layers: [&[OptionSpec]; 3]) -> Result<Options> {
    for layer in layers {
        validate_level(layer, &package.options)?;
    }
    let mut result = Options::default();
    for (index, target) in package.options.iter().enumerate() {
        let candidates = layers.map(|layer| layer.iter().find(|item| item.name == target.name));
        if candidates.iter().flatten().find_map(|item| item.enabled) == Some(true) {
            result.enabled.insert(index);
        }
        for (origin, candidate) in candidates.iter().enumerate() {
            let Some(source) = candidate else { continue };
            let source_children = source.suboptions.as_deref().unwrap_or_default();
            let on = source_children
                .iter()
                .filter(|c| c.enabled == Some(true))
                .collect::<Vec<_>>();
            ensure!(on.len() <= 1, "ARSENAL_OPTION 同一父选项启用了多个子项");
            let selected = if let Some(selected) = source.selected {
                let definitions = candidates[origin..]
                    .iter()
                    .flatten()
                    .find_map(|item| item.suboptions.as_ref().filter(|items| !items.is_empty()))
                    .context("ARSENAL_OPTION 无来源子项定义，无法解释 selected 零基下标")?;
                let child = usize::try_from(selected)
                    .ok()
                    .and_then(|index| definitions.get(index))
                    .context("ARSENAL_OPTION selected 子项零基下标越界")?;
                ensure!(
                    on.first().is_none_or(|other| other.name == child.name)
                        && !source_children
                            .iter()
                            .any(|other| other.name == child.name && other.enabled == Some(false)),
                    "ARSENAL_OPTION selected 与子项开关互相矛盾"
                );
                Some(child)
            } else {
                on.first().copied()
            };
            if let Some(selected) = selected {
                result
                    .children
                    .insert(index, locate(selected, &target.children)?);
                break;
            }
            if source_children.iter().any(|child| child.enabled.is_some()) {
                break;
            }
        }
    }
    result
        .groups(package)
        .context("ARSENAL_OPTION 来源选择不能生成有效文件组")?;
    Ok(result)
}

pub(super) fn summary(package: &Package, options: &Options) -> String {
    if package.options.is_empty() {
        return "整包".to_owned();
    }
    let names = package
        .options
        .iter()
        .enumerate()
        .filter_map(|(idx, option)| {
            let enabled = options.enabled.contains(&idx);
            let child = options
                .children
                .get(&idx)
                .and_then(|child| option.children.get(*child));
            if let Some(child) = child {
                let status = if enabled { "启用" } else { "关闭，记住" };
                Some(format!("{}（{status} {}）", option.name, child.name))
            } else {
                enabled.then(|| option.name.clone())
            }
        })
        .collect::<Vec<_>>();
    if names.is_empty() {
        "未选可选内容".to_owned()
    } else {
        names.join("、")
    }
}
