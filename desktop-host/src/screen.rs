use crate::{
    app::Data,
    core::{bytes, flag, num, rows, short, str_at, strings},
    form::{Answers, Field, FieldKind, Form},
    import::{option_name, saved_options},
    presentation::{display_text, single_line},
    protocol::StatePatch,
};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::mpsc::SyncSender};

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
struct PresetRow {
    id: String,
    name: String,
    count: i32,
    active: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
struct ModRow {
    id: String,
    name: String,
    number: String,
    meta: String,
    enabled: bool,
    selected: bool,
    up: bool,
    down: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
struct OptionRow {
    name: String,
    note: String,
    index: i32,
    on: bool,
    conflict_mark: bool,
    conflict_jump: bool,
    variants: Vec<String>,
    variant: i32,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct FormRow {
    key: String,
    label: String,
    note: String,
    kind: &'static str,
    text: String,
    checked: bool,
    choices: Vec<String>,
    pub(crate) index: i32,
    editable: bool,
    pub(crate) group_pos: i32,
    pub(crate) steppable: bool,
    pub(crate) can_decrease: bool,
    pub(crate) can_increase: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
struct ToolCard {
    title: String,
    body: String,
    label: String,
    command: String,
    priority_name: String,
    overlap_count: i32,
    argument: String,
    secondary: String,
    secondary_command: String,
    secondary_argument: String,
    show_volume: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "kebab-case")]
struct VolumeUsage {
    summary: String,
    library_label: String,
    other_label: String,
    free_label: String,
    library_share: f32,
    other_share: f32,
    available: bool,
}

pub struct ActiveForm {
    pub form: Form,
    pub response: SyncSender<Option<Answers>>,
}
impl ActiveForm {
    pub fn answer(&self) -> Answers {
        let mut values: Answers = self
            .form
            .fields
            .iter()
            .filter(|f| !f.key.is_empty())
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect();
        if self.form.searchable {
            values.insert("form-query".into(), self.form.query.clone());
        }
        values
    }
    pub fn paint_rows(&self, patch: &mut StatePatch) {
        patch.set(
            "form-rows",
            self.form.visible_fields().map(form_row).collect::<Vec<_>>(),
        );
    }
    pub fn paint(&self, patch: &mut StatePatch) {
        patch.set("dialog-title", &self.form.title);
        patch.set("dialog-accept", &self.form.accept);
        patch.set("dialog-cancel", &self.form.cancel);
        patch.set("dialog-warning", &self.form.warning);
        patch.set("form-searchable", self.form.searchable);
        patch.set("form-query", &self.form.query);
        self.paint_rows(patch);
        patch.set(
            "form-shortcuts",
            self.form
                .shortcuts
                .iter()
                .map(|s| &s.name)
                .collect::<Vec<_>>(),
        );
        patch.set("dialog", "form");
    }
}
pub(crate) fn form_row(f: &Field) -> FormRow {
    let (can_decrease, can_increase) = f.step_buttons();
    FormRow {
        key: f.key.as_str().into(),
        label: f.label.as_str().into(),
        note: f.note.as_str().into(),
        kind: match f.kind {
            FieldKind::Note => "note",
            FieldKind::Heading => "heading",
            FieldKind::Text => "text",
            FieldKind::Check => "check",
            FieldKind::Toggle => "toggle",
            FieldKind::Choice => "choice",
            FieldKind::Folder => "folder",
        },
        text: f.value.as_str().into(),
        checked: f.value == "1",
        choices: f.options.clone(),
        index: f.value.parse().unwrap_or(-1),
        editable: f.enabled,
        group_pos: f.group_pos,
        steppable: f.steppable(),
        can_decrease,
        can_increase,
    }
}
#[derive(Default)]
pub struct Screen {
    pub data: Data,
    pub selected: String,
    pub search: String,
    pub filter: i32,
    pub alphabetical: bool,
    pub settings_search: String,
    pub conflict_options: Vec<usize>,
    pub form: Option<ActiveForm>,
}
fn n32(n: u64) -> i32 {
    n.min(i32::MAX as u64) as i32
}

fn card(title: impl Into<String>, body: impl Into<String>) -> ToolCard {
    ToolCard {
        title: title.into(),
        body: body.into(),
        ..Default::default()
    }
}
fn button(mut card: ToolCard, label: &str, action: &str, arg: &str) -> ToolCard {
    card.label = label.into();
    card.command = action.into();
    card.argument = arg.into();
    card
}
fn aux(mut card: ToolCard, label: &str, action: &str) -> ToolCard {
    card.secondary = label.into();
    card.secondary_command = action.into();
    card
}

fn settings_title(panel: &Value) -> String {
    let name = str_at(panel, "name");
    let version = str_at(panel, "version");
    if version.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {version}")
    }
}

fn volume_usage(space: Option<(u64, u64)>, library: u64) -> VolumeUsage {
    let Some((total, free)) = space.filter(|(total, free)| *total > 0 && free <= total) else {
        return VolumeUsage {
            summary: "暂时无法读取磁盘容量".into(),
            ..Default::default()
        };
    };
    let used = total - free;
    let volumes_library = library.min(used);
    let other = used - volumes_library;
    let share = |part| (part as f64 / total as f64) as f32;
    VolumeUsage {
        summary: format!("所在磁盘 · 总容量 {}", bytes(total)).into(),
        library_label: if library > used {
            format!("本库 MOD {}（文件大小）", bytes(library))
        } else {
            format!("本库 MOD {}", bytes(library))
        }
        .into(),
        other_label: format!("其他已用 {}", bytes(other)).into(),
        free_label: format!("可用 {}", bytes(free)).into(),
        library_share: share(volumes_library),
        other_share: share(other),
        available: true,
    }
}

#[cfg(test)]
mod tests {
    use super::{Data, tool_cards, volume_usage};

    #[test]
    fn only_a_confirmed_priority_is_highlighted() {
        let mut data = Data {
            page: "check".into(),
            analysis: serde_json::json!({"findings":[{
                "code":"OVERLAP","count":2,
                "overlap":{"left":{"modId":"a","name":"夜间能见度"},
                    "right":{"modId":"b","name":"全息作战界面"},
                    "priorityModId":"b"}
            }]}),
            ..Default::default()
        };
        let cards = tool_cards(&data, "");
        assert_eq!(cards[1].priority_name, "全息作战界面");
        assert_eq!(cards[1].overlap_count, 2);
        data.analysis["findings"][0]["code"] = "SAME_CONTENT".into();
        let cards = tool_cards(&data, "");
        assert!(cards[1].priority_name.is_empty());
        assert_eq!(cards[1].title, "夜间能见度 与 全息作战界面");
    }

    #[test]
    fn loader_check_shows_each_location_and_the_legacy_bridge() {
        let data = Data {
            page: "check".into(),
            loader_diagnostic: serde_json::json!({
                "state":"mixed",
                "loaderVersion":"3.6.0-dev.1",
                "requiredVersion":"0.5.0",
                "locations":[
                    {"root":"programData","state":"matched","legacyBridge":"missing"},
                    {"root":"localAppData","state":"mismatch","legacyBridge":"present"},
                ],
            }),
            ..Default::default()
        };
        let cards = tool_cards(&data, "");
        assert_eq!(cards[0].command, "analyze");
        let note = cards
            .iter()
            .find(|card| card.title == "MDL3 运行组件")
            .unwrap()
            .body
            .as_str();
        assert!(note.contains("需要运行组件 0.5.0"));
        assert!(note.contains("无法判断游戏会使用哪一份"));
        assert!(note.contains("%ProgramData%\\MDL3 · 匹配 0.5.0"));
        assert!(note.contains("%LocalAppData%\\MDL3 · 文件不匹配"));
        assert!(note.contains("旧版 mdl_native_bridge.dll"));
    }

    #[test]
    fn volume_reports_distinct_segments_and_rejects_invalid_capacity() {
        let usage = volume_usage(Some((1024, 256)), 128);
        assert!(usage.available);
        assert_eq!(usage.library_share, 0.125);
        assert_eq!(usage.other_share, 0.625);
        assert!(!volume_usage(None, 128).available);
        assert!(!volume_usage(Some((0, 0)), 0).available);
        assert!(!volume_usage(Some((100, 101)), 1).available);
        assert_eq!(volume_usage(Some((1024, 256)), 0).library_share, 0.0);

        let compressed = volume_usage(Some((1024, 256)), 800);
        assert_eq!(compressed.library_share, 0.75);
        assert_eq!(compressed.other_share, 0.0);
        assert!(compressed.library_label.contains("文件大小"));
    }
}

fn tool_cards(data: &Data, settings_query: &str) -> Vec<ToolCard> {
    let mut items = Vec::new();
    match data.page.as_str() {
        "check" => {
            let summary = button(
                card(
                    "检查当前预设",
                    format!(
                        "{} · {}",
                        str_at(data.active(), "name"),
                        crate::import::contents(&data.analysis)
                    ),
                ),
                "重新检查",
                "analyze",
                "",
            );
            items.push(
                if num(data.active(), "enabled") > 0 && !flag(&data.analysis, "blocked") {
                    aux(summary, "预览导出", "export")
                } else {
                    summary
                },
            );
            if let Some(note) = crate::import::loader_runtime_note(&data.loader_diagnostic) {
                items.push(card("MDL3 运行组件", note));
            }
            if !data.analysis.is_object() {
                items.push(card(
                    "还没有可检查的清单",
                    "启用 MOD 后可检查文件覆盖、缺失内容和前置。",
                ));
            }
            if flag(&data.analysis, "blocked") {
                items.push(card("当前不能导出", "请先处理下面标为「需处理」的项目。"));
            }
            let mut findings: Vec<_> = rows(&data.analysis, "findings").iter().collect();
            if data.analysis.is_object() && num(data.active(), "enabled") > 0 && findings.is_empty()
            {
                items.push(card("检查结果", "暂未发现冲突，实际效果仍需在游戏中确认。"));
            }
            findings.sort_by_key(|f| {
                (
                    f["overlap"]["id"] != data.conflict_focus,
                    match str_at(f, "level") {
                        "blocker" => 0,
                        "warning" => 1,
                        _ => 2,
                    },
                )
            });
            for f in findings {
                let pair = &f["overlap"];
                if pair.is_object() {
                    let id = str_at(pair, "id");
                    let summary = if f["code"] == "OVERLAP"
                        && pair["priorityModId"].is_string()
                        && pair["priorityModId"] == pair["right"]["modId"]
                    {
                        ToolCard {
                            priority_name: str_at(&pair["right"], "name").into(),
                            overlap_count: n32(num(f, "count")),
                            ..card(
                                str_at(&pair["left"], "name"),
                                crate::conflicts::option_notes(pair),
                            )
                        }
                    } else {
                        card(crate::conflicts::headline(f), crate::conflicts::details(f))
                    };
                    let mut issue = button(summary, "查看涉及项", "review-conflict", id);
                    if flag(pair, "canReorder") {
                        let left = &pair["left"];
                        issue = aux(
                            issue,
                            if str_at(left, "name").chars().count() > 8 {
                                "调整优先级"
                            } else {
                                "让左方优先"
                            },
                            "prefer-conflict",
                        );
                        issue.secondary_argument = format!("{id}/{}", str_at(left, "modId")).into();
                    }
                    items.push(issue);
                    continue;
                }
                items.push(card(
                    match str_at(f, "level") {
                        "blocker" => "需处理",
                        "warning" => "请核对",
                        _ => "提示",
                    },
                    crate::tools::finding_text(f),
                ));
            }
        }
        "settings" => {
            let empty = "找不到 MOD 设置时，请先在游戏里运行会生成设置的 MOD，再刷新。";
            let hint = match (
                data.settings_path.is_empty(),
                &data.settings_error,
                data.settings.len(),
                data.settings_candidates.len(),
            ) {
                (_, Some(error), _, _) => format!("{}\n未能读取设置 · {error}", data.settings_path),
                (true, None, _, 0) => format!("未找到常用设置目录。{empty}"),
                (true, None, _, _) => "找到多个设置位置，请选择你游玩时使用的位置。".into(),
                (false, None, 0, _) => format!("{}\n{empty}", data.settings_path),
                (false, None, count, _) => format!(
                    "{}\n已读取 {count} 份设置。{}",
                    data.settings_path,
                    if data.settings_live {
                        "授权后可直接保存。游戏需关闭。"
                    } else {
                        "修改可以另存为副本。"
                    },
                ),
            };
            items.push(aux(
                button(
                    card("读取 MOD 设置", hint),
                    "刷新设置",
                    "settings-refresh",
                    "",
                ),
                "手动选择目录",
                "settings-root",
            ));
            for (index, path) in data.settings_candidates.iter().enumerate() {
                items.push(button(
                    card("检测到设置目录", divecrate::fsx::display(path)),
                    "读取此目录",
                    "settings-candidate",
                    &index.to_string(),
                ));
            }
            let mut previews: Vec<_> = data
                .mods()
                .iter()
                .flat_map(|item| {
                    rows(item, "settingsPreviews")
                        .iter()
                        .enumerate()
                        .map(move |(i, panel)| (item, i, panel))
                })
                .collect();
            previews.sort_by_key(|(item, _, _)| !flag(item, "enabled"));
            let mut matches = BTreeMap::new();
            for (item, _, panel) in &previews {
                let entry = matches
                    .entry(str_at(panel, "id"))
                    .or_insert((0usize, false));
                entry.0 += 1;
                entry.1 |= flag(item, "enabled");
            }
            let mut installed: Vec<_> = data.settings.iter().collect();
            installed.sort_by_key(|panel| matches.get(str_at(panel, "id")) != Some(&(1, true)));
            let header_count = items.len();
            for p in installed.into_iter() {
                let mut owners = previews.iter().filter(|(_, _, candidate)| {
                    candidate["id"] == p["id"] && candidate["version"] == p["version"]
                });
                let linked = owners
                    .next()
                    .filter(|_| owners.next().is_none())
                    .map_or("", |(item, _, _)| str_at(item, "name"));
                if !crate::tools::settings_match(p, linked, settings_query) {
                    continue;
                }
                let fields = rows(p, "fields");
                let base = format!(
                    "{} 项设置 · {} 项可调整",
                    fields
                        .iter()
                        .filter(|f| !crate::tools::is_layout(f))
                        .count(),
                    fields
                        .iter()
                        .filter(|f| !crate::tools::is_layout(f) && !flag(f, "readOnly"))
                        .count()
                );
                let note = str_at(p, "notice");
                let pending = data.settings_pending.contains(str_at(p, "id"));
                items.push(button(
                    card(
                        settings_title(p),
                        if pending {
                            format!("上次保存需要核对\n{base}")
                        } else if note.is_empty() {
                            format!("本机设置 · {base}")
                        } else {
                            format!("本机设置 · {base}\n{note}")
                        },
                    ),
                    if pending {
                        "核对上次保存"
                    } else {
                        "查看设置"
                    },
                    "settings-panel",
                    &format!("{}\n{settings_query}", str_at(p, "id")),
                ));
            }
            for (item, index, panel) in previews {
                let name = str_at(item, "name");
                if !crate::tools::settings_match(panel, name, settings_query) {
                    continue;
                }
                let active = if flag(item, "enabled") {
                    "当前已启用"
                } else {
                    "当前未启用"
                };
                items.push(button(
                    card(
                        settings_title(panel),
                        format!("{name} · {active}\n包内默认设置，只读预览"),
                    ),
                    "查看默认设置",
                    "settings-preview",
                    &format!("{}/{index}\n{settings_query}", str_at(item, "id")),
                ));
            }
            if items.len() == header_count && !settings_query.trim().is_empty() {
                items.push(card(
                    "没有匹配的设置",
                    "试试 MOD 名称、项目名称或说明中的词。",
                ));
            }
        }
        "migration" => {
            if data.arsenal_candidate.is_empty() {
                items.push(aux(button(card("从 Arsenal 迁入","可手动选择 hd2a_data.json。确认后，所需文件会复制到 DiveCrate 的资料库。"),
                    "手选数据文件","arsenal-manual",""),"重新查找","find-arsenal"));
            } else {
                items.push(aux(
                    button(
                        card("找到本机 Arsenal 数据", data.arsenal_candidate.clone()),
                        "迁入已发现的数据",
                        "arsenal-auto",
                        "",
                    ),
                    "手选其他数据",
                    "arsenal-manual",
                ));
            }
            for p in data.profiles().iter().filter(|p| !p["migration"].is_null()) {
                items.push(aux(
                    button(
                        card(
                            str_at(p, "name").to_owned(),
                            format!(
                                "迁入记录 · {} 个成员 · {} 个已启用",
                                num(p, "members"),
                                num(p, "enabled")
                            ),
                        ),
                        "查看对照",
                        "review-migration",
                        str_at(p, "id"),
                    ),
                    "使用该预设",
                    "use-migrated-profile",
                ));
            }
        }
        "storage" => {
            let stats = format!(
                "{}\n{} 个 MOD · {} 个版本 · {}",
                str_at(&data.workspace, "location"),
                data.mods().len(),
                data.mods()
                    .iter()
                    .map(|m| rows(m, "builds").len())
                    .sum::<usize>(),
                bytes(num(&data.workspace, "bytes"))
            );
            let mut storage = aux(
                button(
                    card("资料库存放位置", stats),
                    "打开其他资料库",
                    "change-library",
                    "",
                ),
                "检查文件完整性",
                "verify-library",
            );
            storage.show_volume = true;
            items.push(storage);
            let target = &data.workspace["gameTarget"];
            let releasing = flag(target, "releasing");
            let adopting = flag(target, "adopted");
            let handing_off = flag(target, "handoffPending");
            let restored = flag(target, "originalsRestored");
            let (hint, action, label) = if releasing {
                (
                    format!(
                        "{}\n{}",
                        str_at(target, "location"),
                        if handing_off {
                            "交还管理尚未完成。请关闭游戏后继续核对原文件。"
                        } else {
                            "解除关联尚未完成，请关闭游戏后继续。"
                        }
                    ),
                    "release-game-target",
                    if handing_off {
                        "继续交还"
                    } else {
                        "继续解除关联"
                    },
                )
            } else if flag(target, "pending") {
                (
                    format!(
                        "{}\n上次部署需要核对。请完全关闭游戏。",
                        str_at(target, "location")
                    ),
                    "recover-deploy",
                    "核对上次部署",
                )
            } else if adopting {
                let (guide, action, label) = if restored {
                    (
                        "要换游戏目录，先核对原文件并交还管理，再选择新的目录。",
                        "handoff-arsenal",
                        "交还管理",
                    )
                } else {
                    (
                        "要换游戏目录，先还原接手时的文件，再交还管理。",
                        "restore-arsenal",
                        "还原原文件",
                    )
                };
                (
                    format!(
                        "{}\n已接续 Arsenal 部署。{guide}",
                        str_at(target, "location")
                    ),
                    action,
                    label,
                )
            } else if target.is_object() {
                (
                    format!(
                        "{}\n由 DiveCrate 管理 {} 个游戏文件",
                        str_at(target, "location"),
                        num(target, "managed")
                    ),
                    "game-target",
                    "更换游戏目录",
                )
            } else {
                (
                    "选择 Steam 中《绝地潜兵 2》的安装位置。游戏目录会记在当前资料库。".to_owned(),
                    "game-target",
                    "选择游戏目录",
                )
            };
            let target_card = button(card("游戏目录", hint), label, action, "");
            if num(target, "managed") > 0 && !flag(target, "pending") && !releasing {
                items.push(aux(target_card, "清除部署", "clear-deploy"));
            } else if target.is_object() && !flag(target, "pending") && !releasing && !adopting {
                items.push(aux(target_card, "解除关联", "release-game-target"));
            } else {
                items.push(target_card);
            }
            if target.is_null() || flag(target, "canAdopt") {
                items.push(button(
                    card(
                        "已有 Arsenal 部署？",
                        "可核对上次部署的来源并继续管理游戏里相符的文件。",
                    ),
                    "核对并接续",
                    "adopt-arsenal",
                    "",
                ));
            }
            for p in rows(&data.workspace, "pendingOutputs") {
                let id = str_at(p, "receiptId");
                let c = card(
                    format!("需要核对 · {}", str_at(p, "name")),
                    format!(
                        "原处临时名称：{}\n选择原上级目录只核对内容。",
                        str_at(p, "staging")
                    ),
                );
                items.push(if flag(p, "canVerify") {
                    aux(
                        button(c, "核对原位置", "verify-output", id),
                        "停止核对",
                        "dismiss-output",
                    )
                } else {
                    button(c, "停止核对", "dismiss-output", id)
                });
            }
            items.push(card(
                "独立导出",
                "导出的文件是可自行移动的副本。设置也只另存到指定的新位置。",
            ));
        }
        _ => {}
    }
    items
}

// Loaders live in the sidebar. A search or filter on the ordinary MOD list
// must not redirect their detail controls to the first visible MOD.
fn selected_detail<'a>(data: &'a Data, visible: &[&'a Value], selected: &str) -> Option<&'a Value> {
    visible
        .iter()
        .copied()
        .find(|m| m["id"] == selected)
        .or_else(|| {
            data.mods()
                .iter()
                .find(|m| flag(m, "loader") && m["id"] == selected)
        })
        .or_else(|| visible.first().copied())
}

#[test]
fn loader_detail_survives_filtering_but_not_removal() {
    let data = Data {
        workspace: serde_json::json!({"mods":[
            {"id":"hud"}, {"id":"night"}, {"id":"mdl","loader":true}
        ]}),
        ..Default::default()
    };
    let mods = data.mods();
    let visible = [&mods[0]];
    assert_eq!(selected_detail(&data, &visible, "mdl"), Some(&mods[2]));
    assert_eq!(selected_detail(&data, &[], "mdl"), Some(&mods[2]));
    assert_eq!(selected_detail(&data, &visible, "night"), Some(&mods[0]));
    assert_eq!(selected_detail(&data, &[], "removed"), None);
}

impl Screen {
    pub fn update(&mut self, data: Data, patch: &mut StatePatch) {
        if self.data.reset != data.reset {
            self.search.clear();
            self.filter = 0;
            patch.set("query", "");
            patch.set("filter", 0);
            patch.set("show-details", false);
            self.settings_search.clear();
            self.conflict_options.clear();
            patch.set("settings-query", "");
        }
        if !data.focus.is_empty() && data.focus != self.data.focus {
            self.selected.clone_from(&data.focus);
        }
        if data.conflict_jump != 0 && data.conflict_jump != self.data.conflict_jump {
            self.selected.clone_from(&data.focus);
            self.conflict_options.clone_from(&data.conflict_options);
            self.search.clear();
            self.filter = 0;
            patch.set("query", "");
            patch.set("filter", 0);
            patch.set("show-details", true);
        }
        if !data.bound() {
            self.selected.clear();
        }
        self.data = data;
        self.paint(patch);
    }
    pub fn paint(&mut self, patch: &mut StatePatch) {
        let data = &self.data;
        let active = data.active();
        let active_id = data.active_id();
        patch.set("page", data.page.as_str());
        patch.set("ready", data.bound());
        for (field, key) in [
            ("check-prerelease", "checkPrerelease"),
            ("check-on-startup", "checkOnStartup"),
            ("auto-download", "autoDownload"),
        ] {
            patch.set(field, flag(&data.workspace, key));
        }
        patch.set("status", data.status.as_str());
        patch.set("issue", data.warning);
        patch.set("can-default", flag(&data.hello, "canDefault"));
        patch.set("alphabetical", self.alphabetical);
        patch.set(
            "setup-hint",
            if data.warning {
                data.status.as_str()
            } else if flag(&data.hello, "onC") {
                "程序在 C 盘，请打开已有资料库，或另选空文件夹新建。"
            } else {
                "打开已有的资料库，或者在一个空文件夹里新建。"
            },
        );
        patch.set("active-name", display_text(str_at(active, "name"), 38));
        let deployment = &data.deployment;
        let deployment_state = crate::deployment::deployment_state_for_screen(
            str_at(deployment, "state"),
            &data.analysis,
        );
        let deployed = &deployment["deployed"];
        let deployed_name = str_at(&deployed["profile"], "name");
        let last = if deployed.is_null() {
            ""
        } else if deployed_name.is_empty() {
            "旧版记录 · 预设未知"
        } else {
            deployed_name
        };
        patch.set("last-deployed", display_text(last, 48));
        patch.set("deployment-state", deployment_state);
        patch.set(
            "deployment-label",
            crate::deployment::deployment_label(deployment_state),
        );
        patch.set("changed-mods", n32(rows(deployment, "groups").len() as u64));
        patch.set("can-launch", flag(deployment, "canLaunch"));
        patch.set("settings-pending", flag(deployment, "settingsPending"));
        patch.set(
            "overlap-count",
            n32(crate::conflicts::overlap_count(&data.analysis)),
        );
        patch.set("enabled-total", n32(num(active, "enabled")));
        patch.set("can-export", num(active, "enabled") > 0);
        patch.set(
            "can-clear-deployment",
            num(&data.workspace["gameTarget"], "managed") > 0
                && !flag(&data.workspace["gameTarget"], "pending")
                && !flag(&data.workspace["gameTarget"], "releasing"),
        );
        patch.set(
            "pending-count",
            rows(&data.workspace, "pendingOutputs").len() as i32,
        );
        patch.set("arsenal-found", !data.arsenal_candidate.is_empty());
        patch.set(
            "presets",
            data.profiles()
                .iter()
                .map(|p| PresetRow {
                    id: str_at(p, "id").into(),
                    name: display_text(str_at(p, "name"), 38).into(),
                    count: n32(num(p, "enabled")),
                    active: p["id"] == active_id,
                })
                .collect::<Vec<_>>(),
        );
        let sidebar_loader = data.sidebar_loader();
        patch.set("has-loader", sidebar_loader.is_some());
        patch.set(
            "loader-enabled",
            sidebar_loader.is_some_and(|m| flag(m, "enabled")),
        );
        patch.set("loader-id", sidebar_loader.map_or("", |m| str_at(m, "id")));
        patch.set(
            "loader-name",
            sidebar_loader
                .map(|m| display_text(str_at(m, "name"), 32))
                .unwrap_or_default(),
        );
        patch.set("tool-cards", tool_cards(data, &self.settings_search));
        patch.set(
            "volume-usage",
            volume_usage(data.volume_space, num(&data.workspace, "bytes")),
        );
        let mods: Vec<_> = data.mods().iter().filter(|m| !flag(m, "loader")).collect();
        patch.set("total", mods.len() as i32);
        let ranks = mods.iter().filter(|m| m["rank"].is_u64()).count() as u64;
        let query = single_line(&self.search).to_lowercase();
        let mut visible: Vec<_> = mods
            .into_iter()
            .filter(|m| {
                (self.filter == 0 || flag(m, "enabled") == (self.filter == 1))
                    && (query.is_empty()
                        || single_line(str_at(m, "name"))
                            .to_lowercase()
                            .contains(&query))
            })
            .collect();
        if self.alphabetical {
            visible.sort_by_key(|m| single_line(str_at(m, "name")).to_lowercase());
        }
        let detail = selected_detail(data, &visible, &self.selected);
        self.selected = detail.map_or("", |m| str_at(m, "id")).to_owned();
        let ordered = !self.alphabetical && self.filter == 0 && query.is_empty();
        patch.set(
            "modules",
            visible
                .iter()
                .map(|m| {
                    let rank = m["rank"].as_u64();
                    ModRow {
                        id: str_at(m, "id").into(),
                        name: display_text(str_at(m, "name"), 70).into(),
                        number: rank.map_or_else(|| "·".into(), |n| format!("{:02}", n + 1).into()),
                        meta: format!("{} 个文件", num(&m["summary"], "files")).into(),
                        enabled: flag(m, "enabled"),
                        selected: m["id"] == self.selected,
                        up: ordered && rank.is_some_and(|r| r > 0),
                        down: ordered && rank.is_some_and(|r| r + 1 < ranks),
                    }
                })
                .collect::<Vec<_>>(),
        );
        self.detail(patch, detail);
    }
    fn detail(&self, patch: &mut StatePatch, item: Option<&Value>) {
        let loader = item.filter(|m| flag(m, "loader"));
        patch.set(
            "detail-loader-tab",
            if loader.is_some() { "MDL3" } else { "" },
        );
        patch.set(
            "detail-loader-active",
            loader.is_some_and(|m| flag(m, "enabled")),
        );
        let group = item.and_then(|item| {
            rows(&self.data.deployment, "groups")
                .iter()
                .find(|change| change["modId"] == item["id"])
        });
        patch.set(
            "detail-changes",
            group
                .map(crate::deployment::group_description)
                .unwrap_or_default(),
        );
        let Some(item) = item else {
            patch.set("selected-id", "");
            patch.set("detail-overlap", false);
            patch.set(
                "detail-name",
                if self.filter == 0 && self.search.trim().is_empty() {
                    "选择一个 MOD"
                } else {
                    "没有匹配的 MOD"
                },
            );
            patch.set("detail-description", "右侧显示版本、可选内容和来源记录");
            patch.set("detail-stats", "");
            patch.set("detail-build", "");
            patch.set("detail-notes", "");
            patch.set("detail-member", false);
            patch.set("options", Vec::<OptionRow>::new());
            return;
        };
        patch.set("selected-id", self.selected.as_str());
        patch.set(
            "detail-overlap",
            rows(&self.data.analysis, "findings").iter().any(|finding| {
                str_at(finding, "code") == "OVERLAP"
                    && (finding["overlap"]["left"]["modId"] == item["id"]
                        || finding["overlap"]["right"]["modId"] == item["id"])
            }),
        );
        patch.set("detail-name", display_text(str_at(item, "name"), 70));
        patch.set(
            "detail-description",
            display_text(str_at(item, "description"), 1000),
        );
        patch.set(
            "detail-stats",
            format!(
                "{} 个文件 · {}",
                num(&item["summary"], "files"),
                bytes(num(&item["summary"], "bytes"))
            ),
        );
        patch.set("detail-member", loader.is_none() && item["rank"].is_u64());
        let current = rows(item, "builds")
            .iter()
            .find(|b| b["id"] == item["selected"]["buildId"]);
        if let Some(b) = current {
            patch.set(
                "detail-build",
                format!(
                    "{} · {} · {} 个版本",
                    display_text(str_at(b, "name"), 36),
                    short(str_at(b, "digest")),
                    rows(item, "builds").len()
                ),
            );
            let notes: Vec<_> = rows(b, "arsenalSources")
                .iter()
                .flat_map(crate::migration::arsenal_metadata)
                .chain(strings(item, "warnings").map(str::to_owned))
                .collect();
            patch.set("detail-notes", notes.join("\n"));
        } else {
            patch.set("detail-build", "");
            patch.set("detail-notes", "");
        }
        let options = saved_options(item).unwrap_or_default();
        patch.set(
            "options",
            rows(item, "options")
                .iter()
                .enumerate()
                .map(|(i, o)| OptionRow {
                    name: display_text(&option_name(o, i), 120).into(),
                    note: display_text(str_at(o, "description"), 1000).into(),
                    index: i as i32,
                    conflict_mark: self.conflict_options.contains(&i),
                    conflict_jump: self.conflict_options.first() == Some(&i),
                    on: options.enabled.contains(&i),
                    variants: rows(o, "children")
                        .iter()
                        .enumerate()
                        .map(|(n, c)| display_text(&option_name(c, n), 65).into())
                        .collect(),
                    variant: options.children.get(&i).map_or(-1, |x| *x as i32),
                })
                .collect::<Vec<_>>(),
        );
    }
}
