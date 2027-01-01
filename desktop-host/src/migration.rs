use crate::{
    app::{App, Desktop},
    core::{error_is, flag, num, rows, short, str_at, strings},
    form::{Answers, Field, Form, Shortcut, choice, marked, value},
    import::option_name,
    picker::Kind,
};
use anyhow::{Context, Result, ensure};
use divecrate::model::Options;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub fn arsenal_metadata(source: &Value) -> Vec<String> {
    let mut output = Vec::new();
    let tags: Vec<_> = strings(source, "tags").collect();
    if !tags.is_empty() {
        output.push(format!("Arsenal 标签 · {}", tags.join("、")));
    }
    if let Some(nexus) = source["nexusData"].as_object() {
        let facts: Vec<_> = [
            ("modId", "MOD"),
            ("fileId", "文件"),
            ("version", "版本"),
            ("updateTimestamp", "更新时间"),
        ]
        .into_iter()
        .filter_map(|(key, label)| {
            nexus.get(key).map(|value| {
                let raw = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                let text = if key == "updateTimestamp" {
                    arsenal_timestamp(&raw)
                } else {
                    raw
                };
                format!("{label} {text}")
            })
        })
        .collect();
        if !facts.is_empty() {
            output.push(format!("Nexus 来源 · {}", facts.join(" · ")));
        }
    }
    output
}

fn arsenal_timestamp(text: &str) -> String {
    let Some(mut seconds) = text
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u64>().ok())
        .flatten()
    else {
        return text.into();
    };
    if seconds >= 100_000_000_000 {
        seconds /= 1000;
    }
    if seconds > 253_402_300_799 {
        return text.into();
    }
    // Treat March as the first month of each Gregorian year to handle leap days.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let hour = seconds / 3600 % 24;
    let minute = seconds / 60 % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

fn profile_hint<'a>(inventory: &Value, profiles: &'a [Value], key: &str) -> Option<&'a Value> {
    let id = inventory[key].as_str().filter(|id| !id.trim().is_empty())?;
    profiles.iter().find(|p| p["key"] == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_profile_hints_do_not_select_an_empty_key() {
        let profile = json!({"profiles":[{"key":"","name":"无键预设"},{"key":"active","name":"有键预设"}],
            "deployedProfile":null,"selectedProfile":""});
        let profiles = rows(&profile, "profiles");
        assert!(profile_hint(&profile, profiles, "deployedProfile").is_none());
        assert!(profile_hint(&profile, profiles, "selectedProfile").is_none());
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0]["key"], "");
        let available = json!({"deployedProfile":"active","selectedProfile":" "});
        assert_eq!(
            profile_hint(&available, profiles, "deployedProfile").unwrap()["name"],
            "有键预设"
        );
        assert!(profile_hint(&available, profiles, "selectedProfile").is_none());
    }

    #[test]
    fn nexus_times_show_utc_for_seconds_and_milliseconds() {
        assert_eq!(arsenal_timestamp("1735689600"), "2025-01-01 00:00 UTC");
        assert_eq!(arsenal_timestamp("1735689600000"), "2025-01-01 00:00 UTC");
        assert_eq!(arsenal_timestamp("0"), "1970-01-01 00:00 UTC");
        assert_eq!(arsenal_timestamp("951782400"), "2000-02-29 00:00 UTC");
        assert_eq!(arsenal_timestamp("not-a-time"), "not-a-time");
    }

    #[test]
    fn deployment_review_names_only_the_changed_option_on_matching_versions() {
        let work = json!({"id":"hud","name":"HUD","selected":{"buildId":"v2"},
            "builds":[{"id":"v2","name":"版本二","digest":"1234abcd"}],
            "options":[{"name":"命中表现"},{"name":"补给箱发光（可选）"}]});
        let mut review = json!({
            "currentGlobalLoader":"loader", "globalDiff":"",
            "currentSelections":{"hud":{"buildId":"v2","options":{"enabled":[0],"children":{}}}},
            "rows":[
                {"modId":"hud","name":"HUD","placement":"member","diff":"版本或选项有变化",
                 "matchingSourceChoices":{"enabled":[0,1],"children":{}},
                 "sourceVersion":"版本一","choiceSummary":"命中表现、旧版发光",
                 "sourceMetadata":{"tags":["无关标签"]}},
                {"modId":"loader","name":"MDL3","placement":"loader","diff":""}
            ]
        });
        assert_eq!(
            deployment_review_lines(&review, &[work.clone()]),
            vec!["HUD\n关闭 · 补给箱发光（可选）"]
        );
        review["rows"][0]["matchingSourceChoices"] = Value::Null;
        let output = deployment_review_lines(&review, &[work]).join("\n");
        assert!(output.contains("原来 · 版本一"), "{output}");
        assert!(output.contains("现在 · 版本二"), "{output}");
        assert!(output.contains("旧版发光"), "{output}");
        assert!(!output.contains("关闭 ·"), "{output}");
        assert!(!output.contains("MDL3"), "{output}");
        assert!(!output.contains("无关标签"), "{output}");
    }
}

fn shared_version(work: &Value, selection: &Value) -> String {
    let Some(build) = rows(work, "builds")
        .iter()
        .find(|b| b["id"] == selection["buildId"])
    else {
        return "当前共用版本已变化，请重新读取。".into();
    };
    let version = format!(
        "{} · {}",
        str_at(build, "name"),
        short(str_at(build, "digest"))
    );
    let options = rows(work, "options");
    if options.is_empty() {
        return version;
    }
    let Ok(pick) = serde_json::from_value::<Options>(selection["options"].clone()) else {
        return version;
    };
    let indices: BTreeSet<_> = pick
        .enabled
        .iter()
        .chain(pick.children.keys())
        .copied()
        .collect();
    let labels: Vec<_> = indices
        .into_iter()
        .filter_map(|i| {
            let item = options.get(i)?;
            let name = option_name(item, i);
            let child = pick
                .children
                .get(&i)
                .and_then(|c| rows(item, "children").get(*c));
            Some(match child {
                Some(child) if pick.enabled.contains(&i) => {
                    format!("{name} / {}", str_at(child, "name"))
                }
                Some(child) => format!("{name}（已关闭，记住 {}）", str_at(child, "name")),
                None => name,
            })
        })
        .collect();
    format!(
        "{version} · {}",
        if labels.is_empty() {
            "未勾选可选内容".into()
        } else {
            labels.join("、")
        }
    )
}

pub fn profile_lines(profile: &Value, mods: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    let output = &profile["currentSelections"];
    if output.is_object() {
        let id = str_at(profile, "currentGlobalLoader");
        let active = mods
            .iter()
            .find(|m| m["id"] == id)
            .filter(|_| !output[id].is_null())
            .map_or_else(
                || "未启用".to_owned(),
                |work| {
                    format!(
                        "{} · {}",
                        str_at(work, "name"),
                        shared_version(work, &output[id])
                    )
                },
            );
        lines.push(format!("当前共用主加载器 · {active}"));
    }
    let current_global = str_at(profile, "globalDiff");
    if !current_global.is_empty() {
        lines.push(current_global.into());
    }
    let earlier = str_at(profile, "initialGlobalDiff");
    if !earlier.is_empty() && earlier != current_global {
        lines.push(format!("刚迁入时 · {earlier}"));
    }
    for line in rows(profile, "rows") {
        let label = match (str_at(line, "status"), line["enabled"].as_bool()) {
            ("skipped", _) => "跳过",
            ("missing", _) => "缺少来源",
            ("needsDecision", _) => "待确认",
            (_, Some(true)) => "启用",
            (_, Some(false)) => "关闭",
            _ => "待确认",
        };
        let mut paragraph = vec![format!("[{label}] {}", str_at(line, "name"))];
        if line["placement"] == "loader" {
            paragraph.push("加载器单独入库，按全局规则加载。".into());
        } else if output.is_object() {
            if let Some(actual) = line["actualEnabled"].as_bool()
                && line["enabled"].as_bool() != Some(actual)
            {
                paragraph.push(
                    if actual {
                        "当前已启用"
                    } else {
                        "当前已关闭"
                    }
                    .into(),
                );
            }
            if let Some(actual) = line["actualRank"].as_u64()
                && line["originalMemberRank"]
                    .as_u64()
                    .is_some_and(|rank| rank != actual)
            {
                paragraph.push(format!("当前加载顺序第 {} 位", actual + 1));
            }
        }
        let original = str_at(line, "choiceSummary");
        if !original.is_empty() {
            paragraph.push(format!("原来 · {original}"));
        }
        paragraph.extend(arsenal_metadata(&line["sourceMetadata"]));
        let id = str_at(line, "modId");
        if let Some(work) = mods
            .iter()
            .find(|m| m["id"] == id)
            .filter(|_| !output[id].is_null())
        {
            paragraph.push(format!("现在 · {}", shared_version(work, &output[id])));
        }
        let current = str_at(line, "diff");
        if !current.is_empty() {
            paragraph.push(current.into());
        }
        let initial = str_at(line, "initialDiff");
        if !initial.is_empty() && initial != current {
            paragraph.push(format!("刚迁入时 · {initial}"));
        }
        lines.push(paragraph.join("\n"));
    }
    lines
}

fn option_changes(work: &Value, source: &Value, current: &Value) -> Option<Vec<String>> {
    if work["selected"]["buildId"] != current["buildId"] || source.is_null() {
        return None;
    }
    let before = serde_json::from_value::<Options>(source.clone()).ok()?;
    let after = serde_json::from_value::<Options>(current["options"].clone()).ok()?;
    let options = rows(work, "options");
    let indices = before
        .enabled
        .iter()
        .chain(&after.enabled)
        .chain(before.children.keys())
        .chain(after.children.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let mut changes = Vec::new();
    for index in indices {
        let option = options.get(index)?;
        let name = option["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())?;
        let child_name = |index: Option<&usize>| match index {
            Some(index) => rows(option, "children")
                .get(*index)?
                .get("name")?
                .as_str()
                .filter(|name| !name.trim().is_empty()),
            None => Some("无子选项"),
        };
        let old_child = before.children.get(&index);
        let new_child = after.children.get(&index);
        let was_enabled = before.enabled.contains(&index);
        let is_enabled = after.enabled.contains(&index);
        let line = match (was_enabled, is_enabled) {
            (true, false) => Some(format!("关闭 · {name}")),
            (false, true) if new_child.is_some() => {
                Some(format!("启用 · {name} / {}", child_name(new_child)?))
            }
            (false, true) => Some(format!("启用 · {name}")),
            (true, true) if old_child != new_child => Some(format!(
                "更换子选项 · {name}（{} → {}）",
                child_name(old_child)?,
                child_name(new_child)?
            )),
            (false, false) if old_child != new_child => Some(format!(
                "记住的子选项 · {name}（{} → {}，当前关闭）",
                child_name(old_child)?,
                child_name(new_child)?
            )),
            _ => None,
        };
        changes.extend(line);
    }
    Some(changes)
}

fn deployment_review_lines(review: &Value, mods: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    let global_diff = str_at(review, "globalDiff");
    if !global_diff.is_empty() {
        let global = &review["currentGlobalLoader"];
        let mut explanation = global_diff.to_owned();
        if let Some(work) = mods.iter().find(|work| work["id"] == *global) {
            explanation.push_str(&format!("\n当前共用主加载器 · {}", str_at(work, "name")));
        }
        lines.push(explanation);
    }
    let selections = &review["currentSelections"];
    for row in rows(review, "rows") {
        let diff = str_at(row, "diff");
        if diff.is_empty() {
            continue;
        }
        let name = str_at(row, "name");
        let id = str_at(row, "modId");
        let selection = &selections[id];
        let work = mods.iter().find(|work| work["id"] == id);
        let mut paragraph = vec![name.to_owned()];
        if let Some(changes) = work
            .and_then(|work| option_changes(work, &row["matchingSourceChoices"], selection))
            .filter(|changes| !changes.is_empty())
        {
            paragraph.extend(changes);
        } else {
            paragraph.push(diff.to_owned());
            let original = str_at(row, "choiceSummary");
            let version = str_at(row, "sourceVersion");
            let details = [version, original]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            paragraph.push(format!(
                "原来 · {}",
                if details.is_empty() {
                    "无可核实的来源选择"
                } else {
                    &details
                }
            ));
            if let Some(work) = work.filter(|_| !selection.is_null()) {
                paragraph.push(format!("现在 · {}", shared_version(work, selection)));
            }
        }
        if row["placement"] == "member" {
            if let Some(actual) = row["actualEnabled"].as_bool()
                && row["enabled"].as_bool() != Some(actual)
            {
                paragraph.push(
                    if actual {
                        "这套预设已启用此 MOD"
                    } else {
                        "这套预设已关闭此 MOD"
                    }
                    .into(),
                );
            }
            if let Some(actual) = row["actualRank"].as_u64()
                && row["originalMemberRank"]
                    .as_u64()
                    .is_some_and(|old| old != actual)
            {
                paragraph.push(format!("当前加载顺序第 {} 位", actual + 1));
            }
        }
        lines.push(paragraph.join("\n"));
    }
    lines
}

fn migration_parts(profile: &Value) -> String {
    let mut normal = 0;
    let mut loaders = 0;
    let mut skipped = 0;
    for row in rows(profile, "rows") {
        if matches!(str_at(row, "status"), "missing" | "skipped") {
            skipped += 1;
        } else if row["placement"] == "loader" {
            loaders += 1;
        } else {
            normal += 1;
        }
    }
    let mut summary = format!("{normal} 个普通 MOD");
    if loaders > 0 {
        summary.push_str(&format!(" · {loaders} 个主加载器单独处理"));
    }
    if skipped > 0 {
        summary.push_str(&format!(" · {skipped} 项缺少来源或已跳过"));
    }
    summary
}

fn resolution(preview: &Value, answer: &Answers) -> Result<BTreeMap<String, String>> {
    let decisions = rows(preview, "decisions");
    let mut selections = BTreeMap::new();
    let mut skipped = BTreeSet::new();
    for (i, decision) in decisions.iter().enumerate() {
        let key = str_at(decision, "key");
        let candidates = rows(decision, "choices");
        let selected = choice(answer, &format!("decision-{i}")).filter(|i| *i < candidates.len());
        ensure!(selected.is_some(), "请处理全部待确认的项目");
        let selected = selected.unwrap();
        if key.starts_with("duplicate:") {
            for (i, c) in candidates.iter().enumerate() {
                if i != selected {
                    skipped.insert(str_at(c, "id"));
                }
            }
        }
        selections.insert(key.into(), str_at(&candidates[selected], "id").into());
    }
    ensure!(
        !selections
            .iter()
            .any(|(k, v): (&String, &String)| k.starts_with("shared:")
                && skipped.contains(v.as_str())),
        "共用内容来自已跳过的重复行，请改选保留的来源"
    );
    Ok(selections)
}

impl<U: Desktop> App<U> {
    pub fn discover_at_open(&mut self) {
        if self.data.bound() && !self.discovered_arsenal {
            self.discovered_arsenal = true;
            if let Ok(result) = self.core.call("discoverArsenal", json!({})) {
                self.data.arsenal_candidate = str_at(&result, "candidate").into();
                self.publish();
            }
        }
    }

    pub fn discover_arsenal(&mut self) -> Result<()> {
        let result = self.core.call("discoverArsenal", json!({}))?;
        self.data.arsenal_candidate = str_at(&result, "candidate").into();
        self.discovered_arsenal = true;
        self.say(
            if self.data.arsenal_candidate.is_empty() {
                "常用位置未找到 Arsenal 数据"
            } else {
                "找到本机 Arsenal 数据"
            },
            false,
        );
        Ok(())
    }

    pub fn migrate(&mut self, path: Option<PathBuf>, prefer_deployed: bool) -> Result<()> {
        let path = match path {
            Some(path) => path,
            None => {
                let Some(path) = self
                    .ui
                    .choose_path(Kind::Arsenal, "选择 Arsenal 的 hd2a_data.json")?
                else {
                    return Ok(());
                };
                path
            }
        };
        self.with_source("arsenalData", &path, |app, data| {
            app.say("正在读取 Arsenal 预设和来源位置…", false);
            app.publish();
            let inventory = app.core.call("inspectMigration", json!({"dataRef":data}))?;
            let outcome = app.migrate_inventory(&inventory, prefer_deployed);
            crate::core::complete(
                outcome,
                app.core.release(&[str_at(&inventory, "previewRef").into()]),
            )
        })
    }

    fn pick_inventory(
        &self,
        v: &Value,
        prefer_deployed: bool,
    ) -> Result<Option<(Vec<String>, PathBuf)>> {
        let profiles = rows(v, "profiles");
        ensure!(!profiles.is_empty(), "这份 Arsenal 数据没有可迁入的预设");
        let deployed = profile_hint(v, profiles, "deployedProfile");
        let selected = profile_hint(v, profiles, "selectedProfile");
        let summary = |p: Option<&Value>| p.map_or("无记录", |p| str_at(p, "name")).to_owned();
        let mut form = Form::new("选择要迁入的预设", "确认并检查文件").text(format!(
            "共 {} 套 · 上次部署：{} · 当前选中：{}",
            profiles.len(),
            summary(deployed),
            summary(selected)
        ));
        let choices = |matches: &dyn Fn(&Value) -> bool| -> Answers {
            profiles
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    (
                        format!("profile-{i}"),
                        if str_at(row, "issue").is_empty() && matches(row) {
                            "1"
                        } else {
                            "0"
                        }
                        .into(),
                    )
                })
                .collect()
        };
        form.shortcuts.push(Shortcut {
            name: "全选".into(),
            values: choices(&|_| true),
            respond: false,
        });
        form.shortcuts.push(Shortcut {
            name: "清除勾选".into(),
            values: choices(&|_| false),
            respond: false,
        });
        for (title, row) in [("仅上次部署", deployed), ("仅当前选中", selected)] {
            if let Some(row) = row.filter(|row| str_at(row, "issue").is_empty()) {
                let key = &row["key"];
                form.shortcuts.push(Shortcut {
                    name: title.into(),
                    values: choices(&|item| &item["key"] == key),
                    respond: false,
                });
            }
        }
        form.fields.push(Field::folder(
            "root",
            "Arsenal MOD 文件夹",
            str_at(v, "suggestedModsRoot"),
        ));
        form.fields.push(Field::heading("勾选要迁入的预设"));
        let names: Vec<_> = profiles.iter().map(|p| str_at(p, "name")).collect();
        for (i, row) in profiles.iter().enumerate() {
            let label = if names.iter().filter(|n| **n == names[i]).count() > 1 {
                format!("{}（{}）", names[i], str_at(row, "key"))
            } else {
                names[i].into()
            };
            let issue = str_at(row, "issue");
            let field = Field::check(
                format!("profile-{i}"),
                format!("{label} · {} 个 MOD", num(row, "modCount")),
                prefer_deployed && deployed.is_some_and(|selected| selected["key"] == row["key"]),
            )
            .help(issue);
            form.fields.push(if issue.is_empty() {
                field
            } else {
                field.disabled()
            });
        }
        let Some(answer) = self.ui.validated(form, |a| {
            ensure!(
                profiles
                    .iter()
                    .enumerate()
                    .any(|(i, r)| str_at(r, "issue").is_empty()
                        && marked(a, &format!("profile-{i}"))),
                "至少勾选一套可用预设"
            );
            ensure!(
                std::path::Path::new(value(a, "root")).is_absolute(),
                "请选择对应的 MOD 文件夹"
            );
            Ok(())
        })?
        else {
            return Ok(None);
        };
        let keys = profiles
            .iter()
            .enumerate()
            .filter(|(i, row)| {
                str_at(row, "issue").is_empty() && marked(&answer, &format!("profile-{i}"))
            })
            .map(|(_, p)| str_at(p, "key").to_owned())
            .collect();
        Ok(Some((keys, PathBuf::from(value(&answer, "root")))))
    }

    fn migrate_inventory(&mut self, inventory: &Value, prefer_deployed: bool) -> Result<()> {
        let Some((keys, mut root)) = self.pick_inventory(inventory, prefer_deployed)? else {
            return Ok(());
        };
        let source = loop {
            match self.core.grant("modsRoot", &root) {
                Ok(r) => break r,
                Err(error) => {
                    if !self
                        .ui
                        .confirm("MOD 文件夹不可用", error.to_string(), "另选文件夹")?
                    {
                        return Ok(());
                    }
                    let Some(path) = self
                        .ui
                        .choose_path(Kind::Folder, "选择对应的 Arsenal mods 文件夹")?
                    else {
                        return Ok(());
                    };
                    root = path;
                }
            }
        };
        let result = self.preview_migration(inventory, &keys, &source);
        crate::core::complete(result, self.core.release(&[source]))
    }

    fn read_migration_preview(
        &mut self,
        inventory: &Value,
        keys: &[String],
        source: &str,
    ) -> Result<Option<Value>> {
        self.say("正在核对预设、版本和可选内容…", false);
        self.publish();
        let input = |top: Option<bool>| {
            json!({
                "inventoryRef":inventory["previewRef"],"inventoryDigest":inventory["digest"],
                "profileKeys":keys,"modsRef":source,"top":top,
            })
        };
        self.say("正在核对预设和来源文件…", false);
        self.publish();
        let preview = match self.core.call("previewMigration", input(None)) {
            Ok(p) => p,
            Err(error) if error_is(&error, "ORDER_REQUIRED") => {
                let form = Form::new("原管理器如何排序？", "继续")
                    .text("来源记录里缺少优先级方向，请按 Arsenal 当时的设置选择。")
                    .field(Field::pick(
                        "order",
                        "加载方向",
                        vec!["越靠下优先级越高".into(), "越靠上优先级越高".into()],
                        None,
                    ));
                let Some(answer) = self.ui.validated(form, |a| {
                    ensure!(choice(a, "order").is_some_and(|i| i < 2), "请选择加载方向");
                    Ok(())
                })?
                else {
                    return Ok(None);
                };
                self.core.call(
                    "previewMigration",
                    input(Some(choice(&answer, "order") == Some(1))),
                )?
            }
            Err(error) => return Err(error),
        };
        Ok(Some(preview))
    }

    fn preview_migration(
        &mut self,
        inventory: &Value,
        keys: &[String],
        source: &str,
    ) -> Result<()> {
        let Some(mut preview) = self.read_migration_preview(inventory, keys, source)? else {
            return Ok(());
        };
        let Some(mut answers) = self.resolve_migration(&preview)? else {
            return Ok(());
        };
        if flag(&preview, "needsMapping") {
            preview=self.core.call("confirmMappings",json!({
                "previewRef":preview["previewRef"],"digest":preview["digest"],"resolutions":answers,
            }))?;
            let Some(resolved) = self.resolve_migration(&preview)? else {
                return Ok(());
            };
            answers = resolved;
        }
        self.say("正在复核并复制到 DiveCrate 资料库…", false);
        self.publish();
        let reply = self.core.call(
            "commitMigration",
            json!({
                "previewRef":preview["previewRef"],"digest":preview["digest"],"resolutions":answers,
            }),
        )?;
        self.done(if flag(&reply, "replay") {
            "已找到同一份迁入记录，保留现在的选择".into()
        } else if flag(&reply, "partial") {
            format!(
                "已复制 {} 套预设，有差异或跳过项，可在迁入记录查看",
                num(&reply, "profiles")
            )
        } else {
            format!(
                "已复制 {} 套预设 · 当前预设保持不变",
                num(&reply, "profiles")
            )
        })?;
        self.migration_result(inventory, str_at(&reply, "receiptId"))
    }

    fn resolve_migration(&self, preview: &Value) -> Result<Option<BTreeMap<String, String>>> {
        let mapping = flag(preview, "needsMapping");
        let replay = flag(preview, "replay");
        let mut form = Form::new(
            if mapping {
                "核对来源目录"
            } else {
                "核对迁移内容"
            },
            if mapping {
                "确认并检查"
            } else if replay {
                "查看已有结果"
            } else {
                "确认复制"
            },
        );
        for warning in strings(preview, "warnings") {
            form.fields.push(Field::note(warning));
        }
        if mapping {
            form.fields.push(Field::note(
                "来源路径与当前位置不同。确认对应目录后，程序才会检查有关 MOD。",
            ));
        }
        if replay {
            form.fields.push(Field::note(
                "这份来源已经迁入。继续查看原结果，现有预设和共用选择会保留。",
            ));
        }
        for profile in rows(preview, "profiles") {
            form.fields.push(Field::heading(str_at(profile, "name")));
            if !rows(profile, "rows").is_empty() {
                form.fields.push(Field::note(migration_parts(profile)));
            }
            form.fields.extend(
                profile_lines(profile, self.data.mods())
                    .into_iter()
                    .map(Field::note),
            );
        }
        for (i, d) in rows(preview, "decisions").iter().enumerate() {
            form.fields.push(Field::pick(
                format!("decision-{i}"),
                str_at(d, "name"),
                rows(d, "choices")
                    .iter()
                    .map(|c| str_at(c, "label").to_owned())
                    .collect(),
                None,
            ));
        }
        let Some(answer) = self
            .ui
            .validated(form, |a| resolution(preview, a).map(|_| ()))?
        else {
            return Ok(None);
        };
        Ok(Some(resolution(preview, &answer)?))
    }

    fn migration_result(&mut self, inventory: &Value, receipt: &str) -> Result<()> {
        let mut profiles = self
            .data
            .profiles()
            .iter()
            .filter(|profile| {
                str_at(profile, "migration")
                    .split_once('/')
                    .is_some_and(|(prefix, _)| prefix == receipt)
            })
            .cloned()
            .collect::<Vec<_>>();
        if profiles.is_empty() {
            return Ok(());
        }
        let preferred = profile_hint(inventory, rows(inventory, "profiles"), "deployedProfile")
            .map(|profile| str_at(profile, "key"))
            .unwrap_or_default();
        profiles.sort_by_key(|profile| {
            !str_at(profile, "migration")
                .split_once('/')
                .is_some_and(|(_, key)| key == preferred)
        });
        loop {
            let mut candidates = BTreeMap::<String, Options>::new();
            let mut ambiguous = false;
            let mut form = Form::new("迁入结果", "使用迁入预设")
                .text("来源资料与文件已核对。切换预设后可预览需要部署的改动。");
            form.cancel = "稍后处理".into();
            if profiles.len() > 1 {
                form.fields.push(Field::pick(
                    "profile",
                    "要使用的预设",
                    profiles
                        .iter()
                        .map(|p| str_at(p, "name").to_owned())
                        .collect(),
                    Some(0),
                ));
            }
            for p in &profiles {
                let review = self
                    .core
                    .call("listMigrationRows", json!({"profileId":p["id"]}))?;
                form.fields.push(Field::heading(str_at(p, "name")));
                form.fields.push(Field::note(migration_parts(&review)));
                for row in rows(&review, "rows")
                    .iter()
                    .filter(|row| row["placement"] == "loader" && row["enabled"] == true)
                {
                    let id = str_at(row, "modId");
                    let opts =
                        serde_json::from_value::<Options>(row["loaderSelection"].clone()).ok();
                    if let Some(opts) =
                        opts.filter(|opts| !id.is_empty() && opts.enabled.contains(&0))
                    {
                        if candidates.get(id).is_some_and(|other| other != &opts) {
                            ambiguous = true;
                        }
                        candidates.insert(id.to_owned(), opts);
                    } else {
                        ambiguous = true;
                    }
                    form.fields.push(Field::note(format!(
                        "加载器 {} 单独入库，各预设共用当前选择。",
                        str_at(row, "name")
                    )));
                }
            }
            let configured = self.data.workspace["loader"].is_string();
            if !configured && !ambiguous && candidates.len() == 1 {
                form.shortcuts
                    .push(Shortcut::action("设为共用主加载器", "loader"));
            }
            let Some(answer) = self.ui.ask(&form)? else {
                return Ok(());
            };
            if value(&answer, "form-action") == "loader"
                && !configured
                && !ambiguous
                && candidates.len() == 1
            {
                let (id, options) = candidates.into_iter().next().context("来源加载器已变化")?;
                let loader = self.data.find_mod(&id)?.clone();
                self.confirm_loader(&loader, &options)?;
                continue;
            }
            let chosen = profiles
                .get(choice(&answer, "profile").unwrap_or(0))
                .context("请先选择迁入的预设")?;
            return self.use_migrated_profile(str_at(chosen, "id"));
        }
    }

    pub fn use_migrated_profile(&mut self, profile: &str) -> Result<()> {
        ensure!(
            self.data
                .profiles()
                .iter()
                .any(|p| p["id"] == profile && p["migration"].is_string()),
            "请重新选择迁入的预设"
        );
        self.switch_profile(profile)?;
        self.data.page = "library".into();
        Ok(())
    }

    pub fn review_migration_for_deployment(&mut self) -> Result<bool> {
        let active = self.data.active_id().to_owned();
        let review = self
            .core
            .call("listMigrationRows", json!({"profileId":active}))?;
        if !flag(&review, "needsReview") {
            return Ok(true);
        }
        let mut form = Form::new("核对迁入后的变化", "接受并继续预览").text(
            "以下是这套预设当前使用的共用版本、可选内容和主加载器的差异。现在确认只记录核对结果。",
        );
        form.fields.extend(
            deployment_review_lines(&review, self.data.mods())
                .into_iter()
                .map(Field::note),
        );
        if self.ui.ask(&form)?.is_none() {
            return Ok(false);
        }
        self.core.call(
            "reviewMigration",
            json!({"profileId":active,"digest":review["reviewDigest"]}),
        )?;
        self.reload()?;
        Ok(true)
    }

    pub fn adopt_arsenal(&mut self) -> Result<()> {
        self.adopt_arsenal_from(None).map(drop)
    }

    pub fn adopt_arsenal_from(&mut self, conflict: Option<&str>) -> Result<bool> {
        if self.data.workspace["gameTarget"].is_null() && !self.choose_game_target()? {
            return Ok(false);
        }
        let candidate = PathBuf::from(&self.data.arsenal_candidate);
        let context = "可以先核对 Arsenal 上次部署并接续管理。若对不上，请用原管理器清除其部署，保留原资料库。";
        let source = if candidate.is_absolute() {
            let mut form = if let Some(reason) = conflict {
                Form::new("发现已有游戏补丁", "核对 Arsenal 部署")
                    .text(reason)
                    .text(context)
            } else {
                Form::new("核对 Arsenal 来源", "继续核对")
                    .text("只核对来源记录中上次实际部署的那套预设。")
            };
            form.fields
                .push(Field::note(divecrate::fsx::display(&candidate)));
            form.shortcuts
                .push(Shortcut::action("改选数据文件", "choose"));
            match self.ui.ask(&form)? {
                Some(answer) if value(&answer, "form-action") == "choose" => self
                    .ui
                    .choose_path(Kind::Arsenal, "选择 Arsenal 的 hd2a_data.json")?,
                Some(_) => Some(candidate),
                None => None,
            }
        } else {
            if let Some(reason) = conflict {
                if !self.ui.confirm(
                    "发现已有游戏补丁",
                    format!("{reason}\n{context}"),
                    "核对 Arsenal 部署",
                )? {
                    return Ok(false);
                }
            }
            self.ui
                .choose_path(Kind::Arsenal, "选择 Arsenal 的 hd2a_data.json")?
        };
        let Some(source) = source else {
            return Ok(false);
        };
        self.with_source("arsenalData", &source, |app, data| {
            let inventory = app.core.call("inspectMigration", json!({"dataRef":data}))?;
            let result = app.adopt_inventory(&inventory);
            crate::core::complete(
                result,
                app.core.release(&[str_at(&inventory, "previewRef").into()]),
            )
        })
    }

    fn adopt_inventory(&mut self, inventory: &Value) -> Result<bool> {
        let deployed = profile_hint(inventory, rows(inventory, "profiles"), "deployedProfile")
            .context("Arsenal 没有可核对的上次部署预设。请在原管理器确认后再试。")?;
        let key = str_at(deployed, "key");
        let imported = self
            .data
            .profiles()
            .iter()
            .filter(|p| {
                str_at(p, "migration")
                    .split_once('/')
                    .is_some_and(|(_, source)| source == key)
            })
            .cloned()
            .collect::<Vec<_>>();
        ensure!(
            !imported.is_empty(),
            "请先将 Arsenal 上次部署的预设迁入 DiveCrate。"
        );
        let form = Form::new("核对上次部署的预设", "检查已安装文件")
            .text(format!(
                "Arsenal 上次部署「{}」。",
                str_at(deployed, "name")
            ))
            .field(Field::pick(
                "profile",
                "对应迁入预设",
                imported
                    .iter()
                    .map(|p| str_at(p, "name").to_owned())
                    .collect(),
                Some(0),
            ))
            .field(Field::folder(
                "root",
                "Arsenal MOD 文件夹",
                str_at(inventory, "suggestedModsRoot"),
            ));
        let Some(answer) = self.ui.validated(form, |answer| {
            ensure!(
                choice(answer, "profile").is_some_and(|index| index < imported.len())
                    && std::path::Path::new(value(answer, "root")).is_absolute(),
                "请选择对应迁入预设和来源 MOD 文件夹。"
            );
            Ok(())
        })?
        else {
            return Ok(false);
        };
        let profile = str_at(&imported[choice(&answer, "profile").unwrap()], "id");
        let root = PathBuf::from(value(&answer, "root"));
        self.with_source("modsRoot", &root, |app, mods| {
            let Some(mut preview) = app.read_migration_preview(inventory, &[key.into()], mods)? else { return Ok(false) };
            if flag(&preview, "needsMapping") {
                let Some(answers) = app.resolve_migration(&preview)? else { return Ok(false) };
                preview = app.core.call("confirmMappings", json!({
                    "previewRef":preview["previewRef"],"digest":preview["digest"],"resolutions":answers,
                }))?;
            }
            app.say("正在逐项核对游戏里的 Arsenal 补丁…", false);
            app.publish();
            let adoption = app.core.call("previewArsenalAdoption", json!({
                "migrationPreviewRef":preview["previewRef"],"migrationDigest":preview["digest"],"profileId":profile
            }))?;
            let result = app.confirm_adoption(&adoption);
            crate::core::complete(result, app.core.release(&[str_at(&adoption, "previewRef").into()]))
        })
    }

    fn confirm_adoption(&mut self, plan: &Value) -> Result<bool> {
        let mut form = Form::new("继续管理 Arsenal 部署", "确认接续管理")
            .text(format!("{}\n来源预设「{}」 · 已完整核对 {} 个文件。",
                str_at(plan, "location"), str_at(plan, "profileName"), num(plan, "files")))
            .text("这一步只记录归属。以后换预设或清除时，DiveCrate 可以移动这些已核对的文件。Arsenal 的源文件和设置保留在原处。");
        if flag(plan, "swappedLoader") {
            form.fields.push(Field::note(
                "已核对主加载器两个整体文件组的位置差异，也记录了原编号。",
            ));
        }
        if self.ui.ask(&form)?.is_none() {
            return Ok(false);
        }
        self.say("正在重新核对并登记补丁归属…", false);
        self.publish();
        self.core.commit("commitArsenalAdoption", plan)?;
        self.done("已接续管理原有文件。可按需部署，也可还原后交还。")?;
        Ok(true)
    }

    pub fn review_migration(&mut self, profile: &str) -> Result<()> {
        let v = self
            .core
            .call("listMigrationRows", json!({"profileId":profile}))?;
        let pending = flag(&v, "needsReview");
        let may_review = pending && self.data.active_id() == profile;
        let mut form = Form::new(
            "迁移对照",
            if may_review {
                "接受共用结果"
            } else {
                "返回"
            },
        )
        .field(Field::heading(str_at(&v, "name")))
        .text("迁入记录保留 Arsenal 原始选择。当前实际使用的版本和可选内容由所有预设共用。");
        if pending && !may_review {
            form.fields
                .push(Field::note("要接受共用结果，请先切换到这套预设。"));
        }
        form.fields.extend(
            profile_lines(&v, self.data.mods())
                .into_iter()
                .map(Field::note),
        );
        if !may_review {
            form.cancel.clear();
        }
        if self.ui.ask(&form)?.is_some() && may_review {
            self.core.call(
                "reviewMigration",
                json!({"profileId":profile,"digest":v["reviewDigest"]}),
            )?;
            self.done("已接受共用结果，来源记录仍可回看")?;
        }
        Ok(())
    }
}
