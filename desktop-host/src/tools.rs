use crate::{
    app::{App, Desktop, validate_name},
    core::{bytes, flag, num, rows, short, str_at, strings},
    form::{Answers, Field, Form, Shortcut, choice, marked, value},
    import::contents,
    picker::Kind,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn finding_text(item: &Value) -> String {
    let level = match str_at(item, "level") {
        "blocker" => "需处理",
        "warning" => "请核对",
        _ => "提示",
    };
    let text = format!("{level} · {}", str_at(item, "text"));
    let resource = str_at(item, "firstResource");
    if resource.is_empty() {
        text
    } else {
        format!("{text}\n{resource}")
    }
}

impl<U: Desktop> App<U> {
    pub fn verify_output(&mut self, id: &str) -> Result<()> {
        let pending = self.pending_output(id)?;
        ensure!(flag(&pending, "canVerify"), "这次输出没有完整的核对清单");
        let title = format!("选「{}」原来的上级文件夹", str_at(&pending, "name"));
        let Some(folder) = self.ui.choose_path(Kind::Folder, &title)? else {
            return Ok(());
        };
        self.with_source("exportParent", &folder, |app, source| {
            app.core.call(
                "verifyOutput",
                json!({"receiptId":id,"exportParentRef":source}),
            )?;
            Ok(())
        })?;
        self.done("已核对清单并补记完成，原位置的文件保持不变")
    }

    pub fn dismiss_output(&mut self, id: &str) -> Result<()> {
        let pending = self.pending_output(id)?;
        if self.ui.confirm(
            format!("停止核对「{}」？", str_at(&pending, "name")),
            "这次会记为未核实。原位置的文件和临时内容会保留。",
            "保留文件并停止核对",
        )? {
            self.core.call("dismissOutput", json!({"receiptId":id}))?;
            self.done("已记为未核实 · 原位置的文件保持不变")?;
        }
        Ok(())
    }

    fn pending_output(&self, id: &str) -> Result<Value> {
        rows(&self.data.workspace, "pendingOutputs")
            .iter()
            .find(|p| p["receiptId"] == id)
            .cloned()
            .context("找不到这份待核对的输出，可能已经处理")
    }

    pub fn verify_library(&mut self) -> Result<()> {
        self.say("正在逐个核对文件内容…", false);
        self.publish();
        let v = self.core.call("verifyLibrary", json!({}))?;
        let missing: Vec<_> = strings(&v, "broken").map(short).collect();
        if missing.is_empty() {
            self.ui.message(
                "文件完整",
                format!(
                    "已核对 {} 份不同内容，共 {}。文件与入库时一致。",
                    num(&v, "objects"),
                    bytes(num(&v, "bytes"))
                ),
            )?;
            self.say("完整性检查通过", false);
        } else {
            self.ui.message(
                "有文件需要检查",
                format!(
                    "有 {} 份内容缺失或被改动。请保留原件并核对资料库。\n{}",
                    missing.len(),
                    missing.join("\n")
                ),
            )?;
            self.say("资料库有文件缺失或已改动", true);
        }
        Ok(())
    }

    pub fn export_files(&mut self) -> Result<()> {
        self.refresh_analysis()?;
        if flag(&self.data.analysis, "blocked") {
            self.open_check_page();
            self.say("先处理兼容性检查里标为「需处理」的项目", true);
            return Ok(());
        }
        ensure!(
            num(self.data.active(), "enabled") > 0,
            "请先启用至少一个 MOD"
        );
        let Some(parent) = self.ui.choose_path(Kind::Folder, "选择导出的上级目录")? else {
            return Ok(());
        };
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let f = Form::new("导出到新的文件夹", "查看操作清单")
            .text(format!(
                "上级目录：{}\n独立导出会复制文件，完成后可单独移动。",
                parent.display()
            ))
            .field(Field::input(
                "name",
                "导出文件夹名称",
                format!("DiveCrate-{stamp}"),
            ));
        let Some(answer) = self.ui.validated(f, |a| validate_name(value(a, "name")))? else {
            return Ok(());
        };
        let name = value(&answer, "name").trim().to_owned();
        self.with_source("exportParent", &parent, |app, source| {
            let p = app
                .core
                .call("makePlan", json!({"exportParentRef":source,"name":name}))?;
            let result = app.review_export(&p, &parent);
            crate::core::complete(result, app.core.release(&[str_at(&p, "previewRef").into()]))
        })
    }

    pub fn preview_deployment(&mut self) -> Result<()> {
        let preview = self.core.call("previewDeployment", json!({}))?;
        let result = self.review_deployment(&preview);
        crate::core::complete(
            result,
            self.core.release(&[str_at(&preview, "previewRef").into()]),
        )
    }

    fn review_deployment(&mut self, preview: &Value) -> Result<()> {
        let advice = if num(preview, "enabled") == 0 {
            if num(&self.data.workspace["gameTarget"], "managed") > 0 {
                "目前没有启用 MOD。启用后可部署；如要卸下旧文件，请点「清除部署」。"
            } else {
                "请先在当前预设启用想部署的 MOD。"
            }
        } else {
            "请在兼容性检查中解决标为「需处理」的项目，再重新预览。"
        };
        let mut form = Form::new("部署预览", "关闭")
            .field(Field::heading(str_at(preview, "profileName")))
            .text(format!(
                "已启用 {} 个 MOD · {}\n未执行部署。{advice}",
                num(preview, "enabled"),
                contents(preview)
            ));
        form.cancel.clear();
        form.fields.push(Field::heading("检查结果"));
        let findings = rows(preview, "findings");
        if findings.is_empty() {
            form.fields
                .push(Field::note("未发现文件层面的冲突或缺失。"));
        } else {
            for finding in findings {
                form.fields.push(Field::note(finding_text(finding)));
            }
        }
        if num(preview, "files") > 0 {
            form.fields.push(Field::heading("计划使用的文件"));
            form.fields.push(Field::note(
                "左边是预览文件名，右边是来源。部署编号需按实际游戏目录重新核对。",
            ));
            self.append_plan_files(&mut form, preview)?;
        }
        self.ui.ask(&form)?;
        Ok(())
    }

    fn review_export(&mut self, p: &Value, parent: &std::path::Path) -> Result<()> {
        if flag(p, "blocked") {
            self.open_check_page();
            self.say("导出被拦截，请先检查当前预设", true);
            return Ok(());
        }
        let target = parent.join(str_at(p, "name"));
        let mut form = Form::new("核对导出清单", "确认独立导出")
            .field(Field::heading(str_at(self.data.active(), "name")))
            .text(format!("{}\n{}", target.display(), contents(p)));
        for finding in rows(p, "findings") {
            if matches!(str_at(finding, "level"), "warning" | "blocker")
                || str_at(finding, "code") == "SCRIPT_PRESENT"
            {
                form.fields.push(Field::note(finding_text(finding)));
            }
        }
        form.fields.push(Field::heading("输出文件与来源"));
        form.fields.push(Field::note(
            "左边是新文件名，箭头右边是来源。只导出自己信任的内容。",
        ));
        self.append_plan_files(&mut form, p)?;
        if self.ui.ask(&form)?.is_some() {
            self.say("正在复制并核对文件…", false);
            self.publish();
            let result = self.core.commit("applyPlan", p)?;
            self.ui.message(
                "已导出独立副本",
                format!(
                    "{} 个文件 · {}\n{}",
                    num(&result, "files"),
                    bytes(num(&result, "bytes")),
                    target.display()
                ),
            )?;
            self.done("导出完成 · 游戏目录保持原状")?;
        }
        Ok(())
    }

    fn append_plan_files(&mut self, form: &mut Form, preview: &Value) -> Result<()> {
        let mut offset = 0_u64;
        loop {
            let page = self.core.call(
                "listActions",
                json!({"previewRef":preview["previewRef"],"offset":offset}),
            )?;
            let total = num(&page, "total");
            let items = rows(&page, "items");
            for item in items {
                form.fields.push(Field::note(format!(
                    "{} ← {} / {}",
                    str_at(item, "output"),
                    str_at(item, "modName"),
                    str_at(item, "source")
                )));
            }
            offset += items.len() as u64;
            if offset >= total {
                break;
            }
            ensure!(!items.is_empty(), "操作清单不完整，请重新预览");
        }
        Ok(())
    }

    pub fn read_settings(&mut self) -> Result<()> {
        let Some(path) = self
            .ui
            .choose_path(Kind::Folder, "选择 MOD 设置目录，仅查看配对文件")?
        else {
            return Ok(());
        };
        self.settings_override = Some(path);
        self.refresh_settings()
    }

    pub fn select_settings_candidate(&mut self, value: &str) -> Result<()> {
        let path = self
            .data
            .settings_candidates
            .get(value.parse::<usize>()?)
            .context("请刷新设置并重新选择位置")?
            .clone();
        self.settings_override = Some(path);
        self.refresh_settings()
    }

    pub fn refresh_settings(&mut self) -> Result<()> {
        self.data.settings.clear();
        self.data.settings_path.clear();
        self.data.settings_error = None;
        self.data.settings_candidates.clear();
        self.data.settings_live = false;
        self.data.settings_pending.clear();
        if let Some(reference) = self.settings_ref.take() {
            self.core.release(&[reference])?;
        }
        let path = if let Some(path) = self.settings_override.clone() {
            path
        } else {
            self.data.settings_candidates = self.ui.settings_candidates();
            if self.data.settings_candidates.len() != 1 {
                return Ok(());
            }
            self.data.settings_candidates.pop().unwrap()
        };
        self.data.settings_path = divecrate::fsx::display(&path);
        if let Err(error) = self.scan_settings(path, self.settings_override.is_none()) {
            self.data.settings_error = Some(error.to_string());
            self.say("未能读取 MOD 设置", true);
        }
        Ok(())
    }

    fn scan_settings(&mut self, path: PathBuf, automatic: bool) -> Result<()> {
        let trusted = if automatic {
            self.ui.grant_system_settings(&mut self.core)?
        } else {
            None
        };
        let (reference, live) = if let Some((reference, actual_path)) = trusted {
            if actual_path != path {
                self.core.release(&[reference])?;
                anyhow::bail!("系统设置目录已变化，请刷新。");
            }
            (reference, true)
        } else {
            (self.core.grant("modSettingsRoot", &path)?, false)
        };
        let reply = match self
            .core
            .call("scanModSettings", json!({"settingsRootRef":reference}))
        {
            Ok(reply) => reply,
            Err(error) => {
                return crate::core::complete(Err(error), self.core.release(&[reference]));
            }
        };
        self.settings_ref = Some(reference);
        self.data.settings = rows(&reply, "panels").to_vec();
        self.data.settings_live = live;
        self.data.settings_pending = strings(&reply, "pending").map(str::to_owned).collect();
        self.say(format!("识别到 {} 份设置", self.data.settings.len()), false);
        Ok(())
    }

    pub fn settings_panel(&mut self, id: &str) -> Result<()> {
        let (id, query) = id.split_once('\n').unwrap_or((id, ""));
        let panel = self
            .data
            .settings
            .iter()
            .find(|p| p["id"] == id)
            .cloned()
            .context("请重新选择设置目录")?;
        let original_ref = self.settings_ref.clone().context("请先选择设置目录")?;
        if self.data.settings_pending.contains(id) {
            return self.recover_settings_panel(&original_ref, &panel);
        }
        let (mut form, writable) = settings_form(&panel, false);
        set_initial_query(&mut form, query);
        if !writable {
            form.accept = "返回".into();
            form.cancel.clear();
            self.ui.ask(&form)?;
            return Ok(());
        }
        if self.data.settings_live {
            form.accept = "保存更改".into();
            form.shortcuts.push(Shortcut::action("另存副本", "copy"));
        }
        loop {
            let Some(answer) = self.ui.ask(&form)? else {
                return Ok(());
            };
            let edits = edited_settings(&panel, &answer);
            if edits.is_empty() {
                self.say("设置没有变化", false);
                return Ok(());
            }
            form.preserve(&answer);
            if !self.data.settings_live || value(&answer, "form-action") == "copy" {
                if self.save_settings_copy(&original_ref, &panel, &edits)? {
                    return Ok(());
                }
                continue;
            }
            if !self.confirm_settings_access(&panel)? {
                continue;
            }
            match self.save_live_settings(&original_ref, &panel, &edits) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let mut fallback = Form::new("原设置未确认保存", "返回编辑").text(format!(
                        "{error}\n已经输入的内容仍在。可以返回重试，或保存一份独立副本。"
                    ));
                    fallback
                        .shortcuts
                        .push(Shortcut::action("另存副本", "copy"));
                    if let Some(answer) = self.ui.ask(&fallback)? {
                        if value(&answer, "form-action") == "copy" {
                            if self.save_settings_copy(&original_ref, &panel, &edits)? {
                                return Ok(());
                            }
                        }
                    } else {
                        return Ok(());
                    }
                }
            }
        }
    }

    fn save_settings_copy(
        &mut self,
        original_ref: &str,
        panel: &Value,
        edits: &BTreeMap<String, String>,
    ) -> Result<bool> {
        let id = str_at(panel, "id");
        let picker = self
            .ui
            .choose_path(Kind::Folder, "选择与游戏和原设置分开的保存位置");
        let parent = match picker {
            Ok(Some(parent)) => parent,
            Ok(None) => return Ok(false),
            Err(error) => {
                self.ui.message("未能另存设置副本", error.to_string())?;
                return Ok(false);
            }
        };
        let result = self.with_source("exportParent",&parent,|app,target| {
            app.core.call("saveSettingsCopy",json!({
                "settingsRootRef":original_ref,"id":id,"digest":panel["digest"],"edits":edits,"exportParentRef":target,
            }))
        });
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.ui.message("未能另存设置副本", error.to_string())?;
                return Ok(false);
            }
        };
        self.ui.message(
            "已另存设置副本",
            format!(
                "调整 {} 项 · 原设置保持原状\n{}",
                num(&result, "count"),
                parent.join(format!("{id}_settings.txt")).display()
            ),
        )?;
        self.done("设置副本已保存")?;
        Ok(true)
    }

    fn confirm_settings_access(&mut self, panel: &Value) -> Result<bool> {
        let id = str_at(panel, "id");
        let location = PathBuf::from(&self.data.settings_path).join(format!("{id}_settings.txt"));
        self.ui.confirm(
            "保存到游戏设置？",
            format!(
                "{}\n仅在游戏关闭时保存更改。写前备份放在当前资料库，设置无需重新部署。",
                location.display()
            ),
            "确认保存",
        )
    }

    fn save_live_settings(
        &mut self,
        original_ref: &str,
        panel: &Value,
        edits: &BTreeMap<String, String>,
    ) -> Result<()> {
        let grant = self.core.authorize_settings_edit(
            original_ref,
            str_at(panel, "id"),
            str_at(panel, "digest"),
        )?;
        let changes = edits
            .iter()
            .map(|(key, value)| json!({"key":key,"value":value}))
            .collect::<Vec<_>>();
        let args = json!({
            "sourceRef":grant["sourceRef"],
            "settingsRevision":grant["settingsRevision"],
            "changes":changes,
        });
        let key = divecrate::model::id();
        let saved = self.core.call_with_key("saveModSettings", args, &key);
        let result = match saved {
            Ok(saved) => Ok(saved),
            Err(error) => match self.core.call("getJob", json!({"requestKey":key})) {
                Ok(job) if job["state"] == "committed" => Ok(job["result"].clone()),
                Ok(job) if job["state"] == "needsReview" => Err(anyhow::anyhow!(
                    "这次编辑需要核对。原件与备份均保留，请关闭游戏后从 MOD 设置页查看恢复状态。"
                )),
                _ => Err(error),
            },
        };
        let saved = crate::core::complete(
            result,
            self.core.release(&[str_at(&grant, "sourceRef").into()]),
        )?;
        ensure!(
            matches!(str_at(&saved, "state"), "saved" | "unchanged"),
            "请重新核对当前设置"
        );
        self.refresh_settings()?;
        if flag(&saved, "cleanupPending") {
            self.say("MOD 设置已保存 · 写前备份仍需核对", true);
        } else {
            self.say("MOD 设置已保存 · 下次游戏加载时读取", false);
        }
        Ok(())
    }

    fn recover_settings_panel(&mut self, original_ref: &str, panel: &Value) -> Result<()> {
        let id = str_at(panel, "id");
        let location = PathBuf::from(&self.data.settings_path).join(format!("{id}_settings.txt"));
        if !self.ui.confirm(
            "核对上次设置保存",
            format!(
                "{}\n请先关闭游戏。核对现值与本地备份，遇到外改会先展示差异。",
                location.display()
            ),
            "核对设置",
        )? {
            return Ok(());
        }
        let grant = self.core.authorize_settings_edit(
            original_ref,
            str_at(panel, "id"),
            str_at(panel, "digest"),
        )?;
        let source = str_at(&grant, "sourceRef");
        let result = (|| {
            let inspected = self
                .core
                .call("getModSettings", json!({"sourceRef":source}))?;
            let operation = &inspected["pendingWrite"]["operationId"];
            let input = json!({"sourceRef":source,"settingsRevision":grant["settingsRevision"],"operationId":operation,"action":"inspect"});
            let mut observation = self.core.call("recoverModSettings", input.clone())?;
            if observation["state"] == "needsReview" {
                let complete = flag(&observation, "complete");
                let replaced = flag(&observation, "replacement");
                let mut repair = Form::new(
                    "核对变动的设置",
                    if complete {
                        "保留完整现值"
                    } else {
                        "返回"
                    },
                )
                .text(match (replaced, complete) {
                    (true, true) => {
                        "当前设置文件已被替换。确认只结束上次保存记录。新文件和两份备份都会保留。"
                    }
                    (false, true) => {
                        "当前值和两份备份不同。确认后会保留当前文件，并结束这次写入记录。"
                    }
                    (true, false) => {
                        "替换后的文件不完整。请核对原设置和配对描述。当前文件和两份备份都会保留。"
                    }
                    (false, false) => "现值不完整。请核对原文件。当前文件和两份备份都会保留。",
                });
                if !complete {
                    repair.cancel.clear();
                }
                for row in rows(&observation, "differences") {
                    repair.fields.push(Field::heading(str_at(row, "label")));
                    let shown = |key| row[key].as_str().unwrap_or("未设置");
                    repair.fields.push(Field::note(format!(
                        "原值：{}\n预期：{}\n现值：{}",
                        shown("original"),
                        shown("expected"),
                        if flag(row, "currentReadable") {
                            shown("current")
                        } else {
                            "无法核对"
                        },
                    )));
                }
                if self.ui.ask(&repair)?.is_some() && complete {
                    let mut input = input;
                    input["action"] = json!("keepCurrent");
                    observation = self.core.call("recoverModSettings", input)?;
                } else {
                    return Ok(());
                }
            }
            self.refresh_settings()?;
            if flag(&observation, "backupRetained") {
                self.say("已保留当前设置。两份旧备份留在资料库。", false);
            } else if flag(&observation, "cleanupPending") {
                self.say("设置结果已核对 · 有备份无法安全清理，已保留", true);
            } else {
                self.say("设置保存记录已核对", false);
            }
            Ok(())
        })();
        crate::core::complete(result, self.core.release(&[source.into()]))
    }

    pub fn package_settings_panel(&mut self, source: &str) -> Result<()> {
        let (source, query) = source.split_once('\n').unwrap_or((source, ""));
        let (mod_id, index) = source.split_once('/').context("请重新打开设置")?;
        let item = self.data.find_mod(mod_id)?;
        let index = index.parse::<usize>()?;
        let row = rows(item, "settingsPreviews")
            .get(index)
            .context("当前版本没有这份设置说明")?;
        let args = json!({"modId":mod_id,"buildId":item["selected"]["buildId"],"id":row["id"]});
        let mut panel = self.core.call("getPackageSettings", args)?;
        panel["notice"] = "来自 MOD 包。显示作者提供的默认值，实际设置由游戏生成。".into();
        let (mut form, _) = settings_form(&panel, true);
        set_initial_query(&mut form, query);
        form.accept = "返回".into();
        form.cancel.clear();
        self.ui.ask(&form)?;
        Ok(())
    }
}

pub fn is_layout(field: &Value) -> bool {
    matches!(str_at(field, "kind"), "heading" | "text" | "gap")
}

fn shown_value(field: &Value) -> &str {
    if flag(field, "hasValue") {
        str_at(field, "value")
    } else {
        str_at(field, "defaultValue")
    }
}

fn numbers(input: &str) -> BTreeSet<usize> {
    input
        .split(',')
        .filter_map(|value| value.trim().parse().ok())
        .filter(|v| *v > 0)
        .collect()
}

fn settings_form(panel: &Value, preview: bool) -> (Form, bool) {
    let mut form = Form::new(str_at(panel, "name"), "另存设置副本").text(str_at(panel, "notice"));
    form.searchable = true;
    let mut last_page = "";
    let mut writable = false;
    for (index, field) in rows(panel, "fields").iter().enumerate() {
        let start = form.fields.len();
        let page = str_at(field, "page");
        if !page.is_empty() && page != last_page {
            form.fields.push(Field::heading(page));
            last_page = page;
        }
        let title = str_at(field, "label");
        let kind = str_at(field, "kind");
        let description = str_at(field, "description");
        if is_layout(field) {
            if kind == "heading" && !title.is_empty() {
                form.fields.push(Field::heading(title));
            }
            if kind == "text" && !title.is_empty() {
                form.fields.push(Field::note(title));
            }
            if !description.is_empty() {
                form.fields.push(Field::note(description));
            }
            set_search_terms(&mut form.fields[start..], field);
            continue;
        }
        let title = if title.is_empty() {
            str_at(field, "key")
        } else {
            title
        };
        let initial = shown_value(field);
        let key = format!("setting-{index}");
        let note = field["notice"].as_str().unwrap_or(description);
        let mut help = note.to_owned();
        if !flag(field, "hasValue") {
            if !help.is_empty() {
                help.push('\n');
            }
            help.push_str(if field["defaultValue"].is_null() {
                "尚未保存，也没有默认值。"
            } else {
                "尚未保存，显示的是 MOD 提供的默认值。"
            });
        }
        if preview || flag(field, "readOnly") {
            form.fields
                .push(Field::note(format!("{title} · 只读  {initial}\n{help}")));
            set_search_terms(&mut form.fields[start..], field);
            continue;
        }
        writable = true;
        match kind {
            "toggle" => {
                form.fields.push(
                    Field::toggle(
                        key,
                        title,
                        match initial.trim() {
                            "true" => Some(true),
                            "false" => Some(false),
                            _ => None,
                        },
                    )
                    .help(help),
                );
            }
            "choice" => form.fields.push(
                Field::pick(
                    key,
                    title,
                    strings(field, "choices").map(Into::into).collect(),
                    initial
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| i.checked_sub(1)),
                )
                .help(help),
            ),
            "multi" => {
                form.fields.push(Field::heading(title));
                if !help.is_empty() {
                    form.fields.push(Field::note(help));
                }
                let selected = numbers(initial);
                for (index, name) in strings(field, "choices").enumerate() {
                    let mut option = Field::check(
                        format!("{key}-{index}"),
                        name,
                        selected.contains(&(index + 1)),
                    );
                    option.group_pos = (index + 1) as i32;
                    form.fields.push(option);
                }
            }
            _ => {
                let mut input = Field::input(key, title, initial);
                if kind == "slider" {
                    let [min, max, step] = ["min", "max", "step"].map(|key| str_at(field, key));
                    help.push_str(&format!("\n{min} – {max} · 步长 {step}"));
                    input = input.with_slider([min, max, step]);
                }
                form.fields.push(input.help(help));
            }
        }
        set_search_terms(&mut form.fields[start..], field);
    }
    (form, writable && !str_at(panel, "digest").is_empty())
}

fn field_search_terms(field: &Value) -> String {
    ["page", "key", "label", "description"]
        .map(|k| str_at(field, k))
        .into_iter()
        .chain(strings(field, "choices"))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn set_search_terms(fields: &mut [Field], field: &Value) {
    let terms = field_search_terms(field);
    for control in fields {
        control.search.clone_from(&terms);
    }
}

fn set_initial_query(form: &mut Form, query: &str) {
    let query = query.trim().to_lowercase();
    form.query = query
        .split_whitespace()
        .filter(|word| form.fields.iter().any(|field| field.search.contains(word)))
        .collect::<Vec<_>>()
        .join(" ");
    if !form.visible_fields().any(|field| !field.search.is_empty()) {
        form.query.clear();
    }
}

pub fn settings_match(panel: &Value, mod_name: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let matches = |terms: &str| query.split_whitespace().all(|word| terms.contains(word));
    let name = format!(
        "{} {} {mod_name}",
        str_at(panel, "name"),
        str_at(panel, "id")
    )
    .to_lowercase();
    matches(&name)
        || matches(&format!("{name} {}", str_at(panel, "searchText")))
        || rows(panel, "fields")
            .iter()
            .any(|field| matches(&format!("{name} {}", field_search_terms(field))))
}

fn edited_settings(panel: &Value, answer: &Answers) -> BTreeMap<String, String> {
    let mut edits = BTreeMap::new();
    for (index, f) in rows(panel, "fields").iter().enumerate() {
        if flag(f, "readOnly") || is_layout(f) {
            continue;
        }
        let key = format!("setting-{index}");
        let initial = shown_value(f);
        let updated = match str_at(f, "kind") {
            "toggle" => choice(answer, &key)
                .and_then(|i| ["true", "false"].get(i))
                .map(|x| (*x).to_owned()),
            "choice" => choice(answer, &key)
                .filter(|i| *i < rows(f, "choices").len())
                .map(|i| (i + 1).to_string()),
            "multi" => {
                let tracked = numbers(initial);
                let selected: BTreeSet<_> = (0..rows(f, "choices").len())
                    .filter(|i| {
                        let option = format!("{key}-{i}");
                        if answer.contains_key(&option) {
                            marked(answer, &option)
                        } else {
                            tracked.contains(&(i + 1))
                        }
                    })
                    .map(|i| i + 1)
                    .collect();
                (selected != tracked).then(|| {
                    selected
                        .iter()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                })
            }
            _ => answer.get(&key).cloned(),
        };
        if let Some(updated) = updated.filter(|v| match str_at(f, "kind") {
            "toggle" => v != initial.trim(),
            "choice" => v.parse::<usize>().ok() != initial.trim().parse::<usize>().ok(),
            _ => v != initial,
        }) {
            edits.insert(str_at(f, "key").into(), updated);
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::FieldKind;

    #[test]
    fn searching_settings_does_not_drop_unseen_multi_choice_drafts() {
        let panel = json!({"name":"Beacons","digest":"token","fields":[
            {"key":"color","page":"Display","kind":"multi","label":"Color","hasValue":true,"value":"1,3","choices":["Blue","Green","Red"]},
            {"key":"delay","page":"Timing","kind":"slider","label":"Duration","description":"Wait before switching","hasValue":true,"value":"3"}
        ]});
        let (mut form, writable) = settings_form(&panel, false);
        assert!(writable);
        assert_eq!(
            form.fields
                .iter()
                .filter(|field| field.kind == FieldKind::Check)
                .map(|field| crate::screen::form_row(field).group_pos)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(Field::check("standalone", "独立选项", false).group_pos, 0);
        assert!(settings_match(&panel, "Strobe", "strobe timing duration"));
        set_initial_query(&mut form, "Beacons Timing Wait");
        assert_eq!(form.query, "timing wait");
        assert!(form.visible_fields().any(|field| field.key == "setting-1"));
        set_initial_query(&mut form, "Beacons");
        assert!(form.query.is_empty());
        assert!(settings_match(
            &json!({
                "name":"同名设置","version":"2.0.0","searchText":"blue color duration"
            }),
            "新作品名",
            "新作品名 duration"
        ));
        let mut draft: Answers = form
            .fields
            .iter()
            .filter(|f| !f.key.is_empty())
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect();
        draft.insert("setting-0-1".into(), "1".into());
        draft.insert("form-query".into(), "timing wait".into());
        form.preserve(&draft);
        let visible = form
            .visible_fields()
            .map(|field| field.key.as_str())
            .collect::<Vec<_>>();
        assert!(visible.contains(&"setting-1"));
        assert!(!visible.contains(&"setting-0-1"));
        let hidden = edited_settings(&panel, &draft);
        assert_eq!(hidden.get("color").map(String::as_str), Some("1,2,3"));
        assert!(!edited_settings(&panel, &Answers::new()).contains_key("color"));
    }

    #[test]
    fn settings_form_preserves_semantically_unchanged_values() {
        let panel = json!({"name":"测试","digest":"token","fields":[
            {"key":"zero_padded","kind":"choice","hasValue":true,"value":"01","choices":["一","二"]},
            {"key":"whitespace_choice","kind":"choice","hasValue":true,"value":" 1","choices":["一","二"]},
            {"key":"spaced_toggle","kind":"toggle","hasValue":true,"value":" true "},
            {"key":"range","kind":"slider","hasValue":true,"value":"3"},
        ]});
        let (form, can_edit) = settings_form(&panel, false);
        assert!(can_edit);
        let mut answers: Answers = form
            .fields
            .iter()
            .filter(|f| !f.key.is_empty())
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect();
        assert_eq!(answers["setting-0"], "0");
        assert_eq!(answers["setting-1"], "0");
        assert_eq!(answers["setting-2"], "0");
        assert!(edited_settings(&panel, &answers).is_empty());
        answers.insert("setting-3".into(), "4".into());
        assert_eq!(
            edited_settings(&panel, &answers),
            Answers::from([("range".into(), "4".into())])
        );
    }

    #[test]
    fn settings_toggle_preserves_unset_and_serializes_only_explicit_changes() {
        let panel = json!({"name":"测试","digest":"token","fields":[
            {"key":"unknown","kind":"toggle","label":"提示"},
            {"key":"default_off","kind":"toggle","label":"默认关闭","defaultValue":"false"},
            {"key":"locked","kind":"toggle","label":"只读","hasValue":true,"value":"true","readOnly":true}
        ]});
        let (form, writable) = settings_form(&panel, false);
        assert!(writable);
        let unknown = form.fields.iter().find(|f| f.key == "setting-0").unwrap();
        let off = form.fields.iter().find(|f| f.key == "setting-1").unwrap();
        assert!(unknown.kind == FieldKind::Toggle && off.kind == FieldKind::Toggle);
        assert_eq!(crate::screen::form_row(unknown).index, -1);
        assert_eq!(crate::screen::form_row(off).index, 1);
        let mut answers = Answers::from([
            (unknown.key.clone(), unknown.value.clone()),
            (off.key.clone(), off.value.clone()),
            ("setting-2".into(), "1".into()),
        ]);
        assert!(edited_settings(&panel, &answers).is_empty());
        answers.insert(unknown.key.clone(), "0".into());
        assert_eq!(
            edited_settings(&panel, &answers),
            Answers::from([("unknown".into(), "true".into())])
        );
        answers.insert(unknown.key.clone(), "1".into());
        assert_eq!(
            edited_settings(&panel, &answers),
            Answers::from([("unknown".into(), "false".into())])
        );
        let (defaults, _) = settings_form(&panel, true);
        assert!(defaults.fields.iter().all(|f| f.kind != FieldKind::Toggle));
    }

    #[test]
    fn slider_step_is_exact_bounded_and_only_changes_the_draft() {
        let panel = json!({"name":"测试","digest":"token","fields":[
            {"key":"scale","kind":"slider","hasValue":true,"value":"0.2","min":"-0.1","max":"0.35","step":"0.1"}
        ]});
        let (mut form, writable) = settings_form(&panel, false);
        assert!(writable);
        let scale = form
            .fields
            .iter_mut()
            .find(|f| f.key == "setting-0")
            .unwrap();
        let row = crate::screen::form_row(scale);
        assert!(row.steppable && row.can_decrease && row.can_increase);
        assert_eq!(scale.step(1).as_deref(), Some("0.3"));
        assert_eq!(scale.value, "0.2");
        scale.value = scale.step(1).unwrap();
        let row = crate::screen::form_row(scale);
        assert!(row.can_decrease && !row.can_increase);
        assert_eq!(scale.step(1), None);
        assert_eq!(scale.step(-1).as_deref(), Some("0.2"));
        assert_eq!(
            edited_settings(
                &panel,
                &Answers::from([(scale.key.clone(), scale.value.clone())])
            ),
            Answers::from([("scale".into(), "0.3".into())])
        );
        scale.value = "-0.1".into();
        assert_eq!(scale.step(-1), None);
        assert_eq!(scale.step(1).as_deref(), Some("0"));
        for bad in ["", "0.", "0.25", "0.4", "1e-1", "0.2\n"] {
            scale.value = bad.into();
            assert_eq!(scale.step_buttons(), (false, false));
        }
        assert_eq!(
            divecrate::settings::step_slider(
                "0",
                "1",
                "0.000000000001",
                "0.200000000001",
                1,
                "0.2"
            )
            .as_deref(),
            Some("0.200000000002")
        );
        scale.value = "0.2".into();
        assert_eq!(scale.step(0), None);
        scale.enabled = false;
        assert_eq!(scale.step_buttons(), (false, false));
    }

    #[test]
    fn slider_round_trip_retains_saved_text_and_does_not_write_defaults() {
        for (saved, baseline) in [(true, "1.0"), (false, " 1.00 ")] {
            let panel = json!({"name":"测试","digest":"token","fields":[
                {"key":"scale","kind":"slider","hasValue":saved,
                 "value":saved.then_some(baseline),"defaultValue":baseline,
                 "min":"0.5","max":"1.5","step":"0.1"}
            ]});
            let (mut form, _) = settings_form(&panel, false);
            let scale = form
                .fields
                .iter_mut()
                .find(|f| f.key == "setting-0")
                .unwrap();
            assert_eq!(scale.value, baseline);
            scale.value = scale.step(1).unwrap();
            assert_eq!(scale.value, "1.1");
            scale.value = scale.step(-1).unwrap();
            assert_eq!(scale.value, baseline);
            assert!(
                edited_settings(
                    &panel,
                    &Answers::from([(scale.key.clone(), scale.value.clone())])
                )
                .is_empty()
            );
        }
    }
}
