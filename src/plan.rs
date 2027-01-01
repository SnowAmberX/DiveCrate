//! Pure output planning followed by a separately confirmed export. No game discovery or game writes.
use crate::{
    fsx, model,
    package::{self, Group, OptionSource, Package, SelectedGroup},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub output: String,
    pub source: String,
    pub mod_id: String,
    pub build_id: String,
    pub mod_name: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub code: &'static str,
    pub level: &'static str,
    pub text: String,
    pub count: u64,
    pub first_resource: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<Overlap>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlap {
    pub id: String,
    pub left: Provider,
    pub right: Provider,
    pub priority_mod_id: Option<String>,
    pub can_reorder: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub mod_id: String,
    pub build_id: String,
    pub name: String,
    pub loader: bool,
    pub options: Vec<InvolvedOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvolvedOption {
    pub option: usize,
    pub variant: Option<usize>,
    pub name: String,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub profile_id: String,
    pub profile_name: String,
    pub actions: Vec<Action>,
    pub findings: Vec<Finding>,
    pub groups: usize,
    pub bytes: u64,
    pub resources: usize,
    pub unique: usize,
    pub enabled: usize,
}
pub struct Destination {
    pub parent: PathBuf,
    pub identity: fsx::Identity,
    pub name: String,
}
struct Source {
    mod_id: String,
    bid: String,
    name: String,
    pkg: Arc<Package>,
    groups: Vec<SelectedGroup>,
    loader: bool,
}

impl Source {
    fn provider(&self, options: BTreeSet<OptionSource>) -> Provider {
        Provider {
            mod_id: self.mod_id.clone(),
            build_id: self.bid.clone(),
            name: self.name.clone(),
            loader: self.loader,
            options: options
                .into_iter()
                .map(|reference| {
                    let option = &self.pkg.options[reference.option];
                    let name = reference.variant.map_or_else(
                        || option.name.clone(),
                        |variant| format!("{} · {}", option.name, option.children[variant].name),
                    );
                    InvolvedOption {
                        option: reference.option,
                        variant: reference.variant,
                        name,
                    }
                })
                .collect(),
        }
    }
}

struct Occurrence<'a> {
    slot: usize,
    bucket: &'a str,
    hash: &'a str,
    path: &'a str,
    options: &'a BTreeSet<OptionSource>,
}

struct OverlapEvidence {
    count: u64,
    first: String,
    left: BTreeSet<OptionSource>,
    right: BTreeSet<OptionSource>,
}
impl Plan {
    pub fn blocked(&self) -> bool {
        self.findings.iter().any(|f| f.level == "blocker") || self.actions.is_empty()
    }
    pub fn summary(&self) -> Value {
        json!({"profileId":self.profile_id,"profileName":self.profile_name,"files":self.actions.len(),"findings":self.findings,
            "groups":self.groups,"bytes":self.bytes,"resources":self.resources,"unique":self.unique,"enabled":self.enabled,"blocked":self.blocked()})
    }
    pub fn warn(&mut self, code: &'static str, level: &'static str, text: String) {
        self.findings.push(Finding {
            code,
            level,
            text,
            count: 1,
            first_resource: None,
            overlap: None,
        })
    }
}
fn suffix(path: &str) -> Result<&'static str> {
    let p = path.to_ascii_lowercase();
    if p.ends_with(".gpu_resources") {
        return Ok(".gpu_resources");
    }
    if p.ends_with(".stream") {
        return Ok(".stream");
    }
    let valid = p
        .rsplit_once(".patch_")
        .is_some_and(|(_, s)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    ensure!(valid, "BAD_GROUP 文件组中有不支持的文件");
    Ok("")
}
fn group_key(g: &Group, loader: bool, declaration: usize) -> (bool, usize, u32, &str) {
    let name = g.files.first().map_or("", |f| f.path.as_str());
    (
        loader && name.starts_with("MDL3/"),
        declaration,
        g.number,
        name,
    )
}

struct SelectedMdl {
    release: &'static model::MdlRelease,
    main: bool,
    hub: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum HudRequirement {
    Mdl36WithHub075,
    Unverified,
}

fn hud_requirement(description: &str) -> Option<HudRequirement> {
    if description.contains("需要 MDL3.6 和 HD2 Data Hub 0.7.5。") {
        return Some(HudRequirement::Mdl36WithHub075);
    }
    let description = description.to_ascii_lowercase();
    (description.contains("mdl") || description.contains("data hub"))
        .then_some(HudRequirement::Unverified)
}

fn hud_dependency_warning(loader: Option<&SelectedMdl>) -> Option<String> {
    let required = format!(
        "HolographicHUD 需要 MDL3.6 和 Data Hub {}。",
        model::MDL36.hub_version,
    );
    let detail = match loader {
        None => format!("请启用已核验的 MDL3 主加载器 {}。", model::MDL36.version),
        Some(mdl)
            if mdl.release.version != model::MDL36.version
                || mdl.release.hub_version != model::MDL36.hub_version =>
        {
            format!(
                "当前选择了 MDL3 {}，随包提供 Data Hub {}，与本 HUD 的已核验组合不同。",
                mdl.release.version, mdl.release.hub_version
            )
        }
        Some(mdl) if !mdl.main => "请勾选主加载器的 MDL3 主项。".into(),
        Some(mdl) if !mdl.hub => "请在主加载器的可选内容中勾选 Data Hub。".into(),
        Some(_) => return None,
    };
    Some(format!("{required}{detail}"))
}

#[cfg(test)]
mod loader_tests {
    use super::*;

    #[test]
    fn hud_requires_matching_versions_and_both_component_choices() {
        assert!(hud_dependency_warning(None).unwrap().contains("请启用"));
        let mut mdl = SelectedMdl {
            release: &model::MDL36,
            main: false,
            hub: true,
        };
        assert!(
            hud_dependency_warning(Some(&mdl))
                .unwrap()
                .contains("MDL3 主项")
        );
        mdl.main = true;
        mdl.hub = false;
        assert!(
            hud_dependency_warning(Some(&mdl))
                .unwrap()
                .contains("勾选 Data Hub")
        );
        mdl.hub = true;
        assert!(hud_dependency_warning(Some(&mdl)).is_none());

        static OTHER_HUB: model::MdlRelease = model::MdlRelease {
            hub_version: "0.7.0",
            ..model::MDL36
        };
        mdl.release = &OTHER_HUB;
        let mismatch = hud_dependency_warning(Some(&mdl)).unwrap();
        assert!(mismatch.contains("0.7.5") && mismatch.contains("0.7.0"));
    }

    #[test]
    fn different_hud_declared_versions_are_not_treated_as_the_known_pair() {
        assert_eq!(
            hud_requirement("需要 MDL3.6 和 HD2 Data Hub 0.7.5。"),
            Some(HudRequirement::Mdl36WithHub075)
        );
        for description in [
            "需要 MDL3.6 和 HD2 Data Hub 0.7.50。",
            "需要 MDL3.7 和 HD2 Data Hub 0.7.5。",
            "仅需 MDL3.7。",
        ] {
            assert_eq!(
                hud_requirement(description),
                Some(HudRequirement::Unverified)
            );
        }
        assert_eq!(hud_requirement("五项静态光效与标记。"), None);
    }
}

pub fn compute(store: &mut Store) -> Result<Plan> {
    compute_snapshot(store, store.state.clone())
}

pub(crate) fn compute_snapshot(store: &mut Store, st: model::State) -> Result<Plan> {
    let p = st.profile()?;
    let mut sources = vec![];
    let mut plan = Plan {
        profile_id: p.id.clone(),
        profile_name: p.name.clone(),
        actions: vec![],
        findings: vec![],
        groups: 0,
        bytes: 0,
        resources: 0,
        unique: 0,
        enabled: 0,
    };
    let mut members = p
        .members
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.mod_id.as_str())
        .collect::<Vec<_>>();
    if p.migration.is_some() && crate::arsenal::needs_review(store, &p.id)? {
        plan.warn(
            "MIGRATION_REVIEW",
            "blocker",
            "迁入后的共用选择有变化。请核对后继续部署或导出。".into(),
        );
    }
    let normal = members.len();
    if members.is_empty() {
        plan.warn(
            "EMPTY_SELECTION",
            "blocker",
            "还没有启用 MOD，请先在当前预设中勾选。".into(),
        );
        return Ok(plan);
    }
    if let Some(mid) = &st.loader {
        members.push(mid);
    }
    let mut loader = None;
    let mut needs_hub = false;
    // Resource IDs observed in the local MDL3 patch. An entry alone is not a trusted loader.
    const LUA: u64 = 0xa14e8dfa2cd117e2;
    const BOOT: u64 = 0xf476df93691895fa;
    let mut boot_owners = BTreeMap::<String, BTreeMap<String, String>>::new();
    for (i, mid) in members.iter().enumerate() {
        let w = st.work(mid)?;
        let pkg = store.get(&w.selected.build_id)?;
        let mut groups = package::selected_sources(&pkg, &w.selected.options.choices(&pkg)?)?;
        let recognition = model::recognize_loader(&pkg);
        let release = match recognition {
            model::LoaderRecognition::Known(release) => Some(release),
            _ => None,
        };
        ensure!(
            w.loader == (i >= normal) && w.loader == release.is_some(),
            "LOADER_UNRESOLVED 无法核实主加载器归属"
        );
        if let Some(release) = release {
            let main = w.selected.options.enabled.contains(&0);
            let hub = w.selected.options.enabled.contains(&1);
            loader = Some(SelectedMdl { release, main, hub });
            if !main {
                plan.warn(
                    "LOADER_UNRESOLVED",
                    "blocker",
                    format!("请启用 MDL3 {} 主项。", release.version),
                );
            }
        } else if matches!(recognition, model::LoaderRecognition::UnverifiedMdl) {
            plan.warn(
                "LOADER_UNVERIFIED",
                "warning",
                format!("{} · {}", w.name, model::UNVERIFIED_MDL_NOTE),
            );
        }
        let mut has_scripts = false;
        for selected in &groups {
            let group = &pkg.groups[selected.index];
            for entry in group.resources.iter().filter(|r| r.kind == LUA) {
                has_scripts = true;
                if entry.name == BOOT {
                    let owners = boot_owners.entry(group.archive.clone()).or_default();
                    if owners.insert(w.id.clone(), w.name.clone()).is_none() && !w.loader {
                        plan.warn(
                            "UNKNOWN_BOOT",
                            "warning",
                            format!(
                                "{} 带有启动脚本，尚未核实它能否作为主加载器。保留原位置。",
                                w.name
                            ),
                        );
                    }
                }
            }
        }
        if has_scripts {
            plan.warn(
                "SCRIPT_PRESENT",
                "notice",
                format!(
                    "{} 的 patch 包含脚本。导入和检查不会运行脚本，请确认来源可信。",
                    w.name
                ),
            );
        }
        if pkg.guid.as_deref() == Some("34ab766f-32fb-40f9-a278-f0d9f4efbe73")
            && groups.iter().any(|selected| {
                pkg.groups[selected.index]
                    .files
                    .iter()
                    .any(|f| f.path.starts_with("HolographicHUD/"))
            })
        {
            match hud_requirement(&pkg.description) {
                Some(HudRequirement::Mdl36WithHub075) => needs_hub = true,
                Some(HudRequirement::Unverified) => plan.warn(
                    "LOADER_REQUIREMENT_UNVERIFIED",
                    "warning",
                    format!("{} 声明了加载器或 Data Hub 要求，但该组合尚未核实。请核对作者说明与当前选择。", w.name),
                ),
                None => {}
            }
        }
        if groups.is_empty() {
            plan.warn(
                "UNRESOLVED_CHOICE",
                "blocker",
                format!(
                    "{} 没有选择可用文件。请勾选需要的内容或停用此 MOD。",
                    w.name
                ),
            );
        }
        for text in &pkg.warnings {
            plan.warn("PACKAGE_NOTICE", "notice", format!("{} · {}", w.name, text));
        }
        groups.sort_by(|a, b| {
            group_key(&pkg.groups[a.index], w.loader, a.declaration).cmp(&group_key(
                &pkg.groups[b.index],
                w.loader,
                b.declaration,
            ))
        });
        sources.push(Source {
            mod_id: w.id.clone(),
            bid: w.selected.build_id.clone(),
            name: w.name.clone(),
            pkg,
            groups,
            loader: w.loader,
        });
    }
    for owners in boot_owners.values().filter(|list| list.len() > 1) {
        plan.warn(
            "BOOT_CONFLICT",
            "blocker",
            format!(
                "{} 在同一归档提供了多个启动入口。请只保留一个，再检查。",
                owners.values().cloned().collect::<Vec<_>>().join("、")
            ),
        );
    }
    if needs_hub && let Some(text) = hud_dependency_warning(loader.as_ref()) {
        plan.warn("MISSING_PROVIDER", "warning", text);
    }
    if let Some(mdl) = loader {
        plan.warn(
            "LOADER_ORDER",
            "info",
            format!(
                "已核验 MDL3 {} 包。Data Hub {} {}。部署时将 MDL3 的启动文件排在同一归档的最后。",
                mdl.release.version,
                mdl.release.hub_version,
                if mdl.hub { "已选中" } else { "未选中" }
            ),
        );
    }
    plan.enabled = normal;
    let mut counters = BTreeMap::<String, u32>::new();
    let mut outputs = BTreeSet::new();
    let mut owners = HashMap::<(u64, u64), Vec<Occurrence>>::new();
    let mut overlaps = BTreeMap::<(&'static str, usize, usize), OverlapEvidence>::new();
    for (slot, s) in sources.iter().enumerate() {
        for selected in &s.groups {
            let g = &s.pkg.groups[selected.index];
            let options = &selected.options;
            ensure!(
                g.archive.len() == 16 && g.archive.bytes().all(|b| b.is_ascii_hexdigit()),
                "BAD_GROUP 归档名称非法"
            );
            let archive = g.archive.to_lowercase();
            let n = counters.entry(archive.clone()).or_default();
            let output = format!("{archive}.patch_{n}");
            *n = n.checked_add(1).context("SLOT_LIMIT 文件组过多")?;
            plan.groups += 1;
            for f in &g.files {
                let filename = format!("{}{}", output, suffix(&f.path)?);
                ensure!(
                    outputs.insert(filename.clone()),
                    "DUPLICATE_TARGET 输出名称重复"
                );
                plan.bytes += f.size;
                plan.actions.push(Action {
                    output: filename,
                    source: f.path.clone(),
                    mod_id: s.mod_id.clone(),
                    build_id: s.bid.clone(),
                    mod_name: s.name.clone(),
                    sha256: f.sha256.clone(),
                    size: f.size,
                });
            }
            plan.resources += g.resources.len();
            for r in &g.resources {
                let key = (r.kind, r.name);
                let previous = owners.entry(key).or_default();
                // One entry per prior provider avoids a quadratic explosion for repeated keys inside the same build.
                for other in previous.iter() {
                    let kind = if slot == other.slot {
                        "INTERNAL_REPEAT"
                    } else if other.bucket != g.archive {
                        "CROSS_ARCHIVE"
                    } else if other.hash == r.hash {
                        "SAME_CONTENT"
                    } else {
                        "OVERLAP"
                    };
                    let hit = overlaps.entry((kind, other.slot, slot)).or_insert_with(|| {
                        OverlapEvidence {
                            count: 0,
                            first: format!(
                                "{:016x} / {:016x} · {} → {}",
                                r.kind, r.name, other.path, g.files[0].path
                            ),
                            left: BTreeSet::new(),
                            right: BTreeSet::new(),
                        }
                    });
                    hit.count += 1;
                    hit.left.extend(other.options);
                    hit.right.extend(options);
                }
                if previous.last().is_some_and(|entry| entry.slot == slot) {
                    previous.pop();
                }
                previous.push(Occurrence {
                    slot,
                    bucket: &g.archive,
                    hash: &r.hash,
                    path: &g.files[0].path,
                    options,
                });
            }
        }
    }
    for ((code, a, b), hit) in overlaps {
        let count = hit.count;
        let left = &sources[a].name;
        let right = &sources[b].name;
        let (level, text) = match code {
            "INTERNAL_REPEAT" => ("info", format!("{left} 内部有 {count} 处重复资源。")),
            "SAME_CONTENT" => (
                "info",
                format!("{left} 和 {right} 提供了 {count} 处相同内容。"),
            ),
            "CROSS_ARCHIVE" => (
                "warning",
                format!(
                    "{left} 和 {right} 在不同归档中使用了 {count} 个相同资源编号，实际效果待验证。"
                ),
            ),
            _ => (
                "warning",
                format!(
                    "{left} 和 {right} 都修改了 {count} 处资源，{right} 排在后面。实际覆盖效果取决于游戏。"
                ),
            ),
        };
        plan.findings.push(Finding {
            code,
            level,
            text,
            count,
            first_resource: Some(hit.first),
            overlap: Some(Overlap {
                id: format!("{}:{code}:{a}:{b}", st.rev),
                left: sources[a].provider(hit.left),
                right: sources[b].provider(hit.right),
                priority_mod_id: (code == "OVERLAP").then(|| sources[b].mod_id.clone()),
                can_reorder: code == "OVERLAP" && !sources[a].loader && !sources[b].loader,
            }),
        });
    }
    plan.unique = owners.len();
    if let Some(w) = sources.iter().find(|s| s.loader) {
        ensure!(
            plan.actions
                .last()
                .is_some_and(|a| a.mod_id == w.mod_id && a.source.starts_with("MDL3/")),
            "BOOT_CONFLICT 加载器入口无法排在最后"
        );
    }
    Ok(plan)
}

pub fn destination(store: &Store, parent: &Path, name: &str) -> Result<Destination> {
    let parent = fsx::directory(parent)?;
    ensure!(
        !fsx::game_like(&parent) && !fsx::overlap(&parent, &store.root),
        "BAD_TARGET 请选择资料库和游戏以外的导出目录"
    );
    let safe = valid_output_name(name)?;
    let target = parent.join(&safe);
    ensure!(
        matches!(fs::symlink_metadata(&target),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        "FOREIGN_TARGET 已有同名文件夹或无权访问，请换个名称"
    );
    Ok(Destination {
        identity: fsx::directory_id(&parent)?,
        parent,
        name: safe,
    })
}
pub(crate) fn valid_output_name(s: &str) -> Result<String> {
    let n = model::label(s)?;
    let head = n
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(
        head.as_str(),
        "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|p| {
        head.strip_prefix(p)
            .is_some_and(|r| r.chars().count() == 1 && r.chars().all(|c| c.is_numeric()))
    });
    ensure!(
        n == s
            && !reserved
            && !n.ends_with('.')
            && !n.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']),
        "INVALID_NAME 请输入单个有效的文件夹名称"
    );
    Ok(n)
}

pub fn export(
    store: &Store,
    plan: &Plan,
    d: &Destination,
    key: &str,
    intent: &str,
) -> Result<Value> {
    ensure!(!plan.blocked(), "BLOCKED 请先解决检查中的问题");
    crate::publication::publish(
        store,
        d,
        key,
        intent,
        crate::publication::Content::Mods(plan),
    )
}
