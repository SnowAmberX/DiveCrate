use crate::{
    app::{App, Desktop},
    core::{bytes, complete, error_is, flag, list, num, rows, str_at, token},
    form::{Field, Form, Shortcut, choice, value},
    picker::Kind,
    tools::finding_text,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;

impl<U: Desktop> App<U> {
    pub fn choose_game_target(&mut self) -> Result<bool> {
        let candidates = self.ui.game_candidates();
        let (path, confirmed) = if candidates.is_empty() {
            self.ui
                .choose_path(Kind::Folder, "选择《绝地潜兵 2》的 Steam 安装目录")?
                .map_or((None, false), |path| (Some(path), false))
        } else if let [detected] = &candidates[..] {
            let mut form = Form::new("确认 Steam 游戏目录", "记住并继续")
                .text(divecrate::fsx::display(detected))
                .text("将为当前资料库记住此目录。改动游戏文件前还会显示部署预览。");
            form.shortcuts.push(Shortcut::action("改选目录", "choose"));
            match self.ui.ask(&form)? {
                Some(answer) if value(&answer, "form-action") == "choose" => (
                    self.ui
                        .choose_path(Kind::Folder, "选择《绝地潜兵 2》的 Steam 安装目录")?,
                    false,
                ),
                Some(_) => (Some(detected.clone()), true),
                None => (None, false),
            }
        } else {
            let options = candidates
                .iter()
                .map(|path| divecrate::fsx::display(path))
                .collect();
            let form = Form::new("选择游戏目录", "记住并继续")
                .text("所选位置将记在当前资料库，改动游戏文件前还会显示部署预览。")
                .field(Field::pick(
                    "detected",
                    "找到的 Steam 安装",
                    options,
                    (candidates.len() == 1).then_some(0),
                ))
                .field(Field::folder("manual", "手动选择目录", ""));
            self.ui
                .validated(form, |answer| {
                    ensure!(
                        !value(answer, "manual").is_empty()
                            || choice(answer, "detected").is_some_and(|idx| idx < candidates.len()),
                        "请选择一个游戏目录"
                    );
                    Ok(())
                })?
                .map(|answer| {
                    let manual = value(&answer, "manual");
                    if !manual.is_empty() {
                        (Some(PathBuf::from(manual)), false)
                    } else {
                        (
                            choice(&answer, "detected")
                                .and_then(|idx| candidates.get(idx).cloned()),
                            true,
                        )
                    }
                })
                .unwrap_or((None, false))
        };
        let Some(path) = path else { return Ok(false) };
        self.with_source("gameRoot", &path, |app, target| {
            let inspected = app
                .core
                .call("inspectGameTarget", json!({"gameRootRef":target}))?;
            if !confirmed
                && !app.ui.confirm(
                    "记住游戏目录",
                    format!(
                        "{}\n这个位置会记在当前资料库。部署前仍需预览和确认。",
                        str_at(&inspected, "location")
                    ),
                    "确认游戏目录",
                )?
            {
                return Ok(false);
            }
            app.core.call(
                "bindGameTarget",
                json!({"gameRootRef":target,"digest":inspected["digest"]}),
            )?;
            app.done("已记住游戏目录")?;
            Ok(true)
        })
    }

    pub fn launch_game(&mut self) -> Result<()> {
        self.refresh_analysis()?;
        if flag(&self.data.deployment, "settingsPending") {
            self.say("请先核对 MOD 设置上次未完成的保存。", true);
            return Ok(());
        }
        if !flag(&self.data.deployment, "canLaunch") {
            self.say("请先处理部署差异，再启动游戏。", true);
            return Ok(());
        }
        if !self.ui.confirm(
            "启动游戏",
            "先核对游戏里的 MOD 文件，确认一致后交给 Steam 启动。",
            "确认启动",
        )? {
            return Ok(());
        }
        self.start_steam(false)
    }

    fn start_steam(&mut self, deployed: bool) -> Result<()> {
        self.say("正在核对游戏文件和 Steam 安装…", false);
        self.publish();
        if let Err(error) = self.ui.launch_game(&mut self.core) {
            let text = error.to_string();
            let text = text
                .split_once(' ')
                .filter(|(code, _)| code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
                .map_or(text.as_str(), |(_, message)| message);
            self.say(text, true);
            return self.ui.message(
                if deployed {
                    "部署已完成，未启动游戏"
                } else {
                    "未启动游戏"
                },
                text,
            );
        }
        self.say("已向 Steam 请求启动《绝地潜兵 2》", false);
        Ok(())
    }

    pub fn review_deployment_changes(&mut self, mod_id: &str) -> Result<()> {
        let mut form = Form::new("查看部署差异", "关闭");
        form.cancel.clear();
        let change = &self.data.deployment;
        let mut has_groups = false;
        for group in rows(change, "groups")
            .iter()
            .filter(|g| mod_id.is_empty() || g["modId"] == mod_id)
        {
            form.fields.push(Field::heading(str_at(group, "name")));
            form.fields.push(Field::note(group_description(group)));
            has_groups = true;
        }
        if !has_groups {
            form.fields
                .push(Field::note(deployment_label(str_at(change, "state"))));
        }
        if let Some(reason) = change["reason"].as_str() {
            form.fields.push(Field::note(reason));
        }
        self.ui.ask(&form)?;
        Ok(())
    }

    pub fn deploy(&mut self, operation: &str, launch: bool) -> Result<()> {
        if flag(&self.data.workspace["gameTarget"], "releasing") {
            self.data.page = "storage".into();
            self.say("请在资料库完成解除游戏目录关联", true);
            return Ok(());
        }
        if flag(&self.data.workspace["gameTarget"], "pending") {
            self.data.page = "storage".into();
            self.say("请先处理上次未核对的部署", true);
            return Ok(());
        }
        if operation == "apply" {
            self.refresh_analysis()?;
            if launch && flag(&self.data.deployment, "settingsPending") {
                self.say("请先核对 MOD 设置上次未完成的保存。", true);
                return Ok(());
            }
            if launch && flag(&self.data.deployment, "canLaunch") {
                return self.launch_game();
            }
            if rows(&self.data.analysis, "findings")
                .iter()
                .any(|finding| str_at(finding, "code") == "MIGRATION_REVIEW")
                && !self.review_migration_for_deployment()?
            {
                return Ok(());
            }
            if num(self.data.active(), "enabled") == 0 || flag(&self.data.analysis, "blocked") {
                return self.preview_deployment();
            }
        }
        if self.data.workspace["gameTarget"].is_null() && !self.choose_game_target()? {
            return Ok(());
        }
        match self.run_game_plan(operation, false, launch) {
            Err(error) if operation == "apply" && error_is(&error, "LINK_CAPABILITY_CHANGED") => {
                self.reload()?;
                if flag(&self.data.workspace["gameTarget"], "pending") {
                    return Err(error);
                }
                if self.ui.confirm(
                    "查看复制方案？",
                    "存储位置不支持刚才的硬链接方案。可以预览会复制哪些文件、占用多少空间，再决定是否部署。",
                    "查看复制方案",
                )? {
                    self.run_game_plan(operation, true, launch)?;
                }
                Ok(())
            }
            result => result,
        }
    }

    fn run_game_plan(&mut self, operation: &str, copy_only: bool, launch: bool) -> Result<()> {
        self.say("正在核对游戏文件并生成预览…", false);
        self.publish();
        let input = json!({"operation":operation,"copyOnly":copy_only});
        let p = match self.core.call("previewGameDeployment", input.clone()) {
            Err(error)
                if operation == "apply"
                    && !copy_only
                    && error_is(&error, "FOREIGN_TARGET")
                    && flag(&self.data.workspace["gameTarget"], "canAdopt")
                    && self
                        .data
                        .profiles()
                        .iter()
                        .any(|profile| !str_at(profile, "migration").is_empty()) =>
            {
                let original = error.to_string();
                let conflict = original
                    .strip_suffix("请先用 Arsenal 等原管理器清除部署，资料库请保留。")
                    .unwrap_or(&original);
                if !self.adopt_arsenal_from(Some(conflict))? {
                    self.say("已取消核对，游戏文件保留原状。", false);
                    return Ok(());
                }
                self.say("正在生成本次部署预览…", false);
                self.publish();
                self.core.call("previewGameDeployment", input)?
            }
            result => result?,
        };
        let result = self.review_game_plan(&p, launch);
        complete(
            result,
            self.core.release(&[str_at(&p, "previewRef").into()]),
        )
    }

    pub(crate) fn review_game_plan(&mut self, preview: &Value, launch: bool) -> Result<()> {
        let clearing = str_at(preview, "operation") == "purge";
        let restoring = str_at(preview, "operation") == "restoreOrigin";
        let stats = &preview["stats"];
        let changes = num(stats, "create") + num(stats, "replace") + num(stats, "remove");
        let record_updates = num(stats, "recordUpdates");
        let profile_update = flag(stats, "profileUpdate");
        let records_only = changes == 0 && (record_updates > 0 || profile_update);
        let profile = str_at(preview, "profileName");
        let mut form = Form::new(
            if launch {
                "部署并启动"
            } else if restoring {
                "还原接手前的文件"
            } else if records_only {
                "更新部署记录"
            } else if clearing {
                "清除部署预览"
            } else {
                "部署到游戏预览"
            },
            if launch {
                "确认并启动"
            } else if restoring {
                "确认还原"
            } else if records_only {
                "确认更新记录"
            } else if clearing {
                "确认清除"
            } else {
                "确认部署"
            },
        );
        if !profile.is_empty() {
            form.fields.push(Field::heading(profile));
        }
        form.fields.push(Field::note(str_at(preview, "location")));
        form.fields.push(Field::note(format!(
            "文件：新增 {} · 替换 {} · 移除 {}\n硬链接涉及 {} · 将复制 {}",
            num(stats, "create"),
            num(stats, "replace"),
            num(stats, "remove"),
            bytes(num(stats, "linkedBytes")),
            bytes(num(stats, "copyBytes")),
        )));
        if flag(preview, "copyOnly") {
            form.fields.push(Field::note("这次会创建独立副本。"));
        }
        if restoring {
            form.fields.push(Field::note(
                "按已保存的 Arsenal 原编号和内容恢复独立副本。文件身份会变化，完成后仍由 DiveCrate 管理。",
            ));
        }
        if record_updates > 0 {
            form.fields.push(Field::note(format!(
                "将更新 {record_updates} 个文件所属的 MOD 版本记录，保留这些文件原样。"
            )));
        }
        if profile_update && records_only {
            form.fields
                .push(Field::note("游戏文件相同，将更新上次部署的预设记录。"));
        }
        let space_needed = num(stats, "peakBytes").saturating_sub(num(preview, "availableBytes"));
        let no_op = changes == 0 && !records_only;
        let launch_as_is =
            launch && no_op && space_needed == 0 && flag(&self.data.deployment, "canLaunch");
        if space_needed > 0 {
            form.fields.push(Field::note(format!(
                "磁盘空间不足，还需 {}。",
                bytes(space_needed)
            )));
        } else if no_op {
            form.fields.push(Field::note(if clearing {
                "目前没有 DiveCrate 部署的文件需要清除。"
            } else {
                "游戏文件和部署记录均已一致。"
            }));
        } else if changes > 0 {
            form.fields.push(Field::note(
                "请保持游戏关闭，并暂停 Steam 更新和其他管理器。确认后会改动 DiveCrate 管理的游戏文件。",
            ));
        }
        if launch_as_is {
            form.accept = "确认启动".into();
            form.fields.push(Field::note(
                "无需改动文件。确认后会再核对游戏目录，再请求 Steam 启动。",
            ));
        } else if launch && !no_op && space_needed == 0 {
            form.fields
                .push(Field::note("部署并核对成功后，才会请 Steam 启动游戏。"));
        }
        if !clearing && !restoring {
            let diagnostic = self.ui.loader_runtime(&mut self.core, None);
            if let Some(note) = crate::import::loader_runtime_note(&diagnostic) {
                form.fields.push(Field::note(note));
            }
        }
        for finding in rows(&preview["analysis"], "findings") {
            form.fields.push(Field::note(finding_text(finding)));
        }
        let groups = rows(preview, "groups");
        if !groups.is_empty() {
            form.fields.push(Field::heading("这次会改变的 MOD"));
            for group in groups {
                form.fields.push(Field::note(format!(
                    "{}\n{}",
                    str_at(group, "name"),
                    group_description(group)
                )));
            }
            form.shortcuts.push(Shortcut::action("文件明细", "files"));
        }
        if (no_op && !launch_as_is) || space_needed > 0 {
            form.accept = "关闭".into();
            form.cancel.clear();
        }
        loop {
            let Some(answer) = self.ui.ask(&form)? else {
                return Ok(());
            };
            if value(&answer, "form-action") != "files" {
                break;
            }
            self.show_changed_files(preview)?;
        }
        if launch_as_is {
            return self.start_steam(false);
        }
        if no_op || space_needed > 0 {
            return Ok(());
        }
        self.say("正在核对并处理游戏目录，请保持游戏关闭…", false);
        self.publish();
        let result =
            self.ui
                .deploy_operation(&mut self.core, "commitGameDeployment", token(preview))?;
        let pending = flag(&result, "cleanupPending");
        let message = if pending {
            "游戏文件已提交 · 请在资料库完成中断核对"
        } else if records_only {
            "已更新部署记录"
        } else if clearing {
            "已清除 DiveCrate 的部署"
        } else if restoring {
            "已恢复接手前的文件，可核对后交还管理"
        } else {
            "已部署到游戏"
        };
        self.done(message)?;
        self.data.warning = pending;
        if launch && !pending {
            return self.start_steam(true);
        }
        if pending {
            self.ui.message(message, str_at(preview, "location"))?;
        }
        Ok(())
    }

    fn show_changed_files(&mut self, preview: &Value) -> Result<()> {
        let mut offset = 0;
        loop {
            let page = self.core.call(
                "listGameDeploymentChanges",
                json!({"previewRef":preview["previewRef"],"offset":offset}),
            )?;
            let files = list(&page["items"]);
            let total = num(&page, "total");
            let mut form = Form::new("变动文件明细", "返回部署预览");
            form.cancel.clear();
            if offset > 0 {
                form.shortcuts.push(Shortcut::action("上一页", "previous"));
            }
            let end = offset + files.len() as u64;
            if end < total {
                form.shortcuts.push(Shortcut::action("下一页", "next"));
            }
            form.fields
                .push(Field::note(format!("显示 {}–{end} / {total}", offset + 1)));
            for file in files {
                let operation = match str_at(file, "operation") {
                    "create" => "新增",
                    "replace" => "替换",
                    "remove" => "移除",
                    _ => "更新记录",
                };
                form.fields.push(Field::note(format!(
                    "{operation} · {}\n{}",
                    str_at(file, "output"),
                    str_at(file, "source"),
                )));
            }
            let answer = self.ui.ask(&form)?.unwrap_or_default();
            match value(&answer, "form-action") {
                "previous" => offset = offset.saturating_sub(200),
                "next" if end < total => offset = end,
                _ => return Ok(()),
            }
        }
    }

    pub fn recover_deployment(&mut self) -> Result<()> {
        if !self.ui.confirm(
            "核对中断的部署",
            "请完全关闭游戏。程序会核对上次操作的文件和回执，撤回未提交的变更，或清理已完成操作的暂存。",
            "开始核对",
        )? {
            return Ok(());
        }
        let result =
            self.ui
                .deploy_operation(&mut self.core, "recoverGameDeployment", json!({}))?;
        let message = match str_at(&result, "state") {
            "committed" => "部署已确认，暂存已清理",
            "rolledBack" => "已撤回未完成的部署",
            _ => "目前没有未完成的部署",
        };
        self.done(message)
    }

    pub fn release_game_target(&mut self) -> Result<()> {
        let target = &self.data.workspace["gameTarget"];
        let handing_off = flag(target, "handoffPending");
        if !self.ui.confirm(
            if handing_off {
                "完成交还管理"
            } else {
                "解除游戏目录关联"
            },
            format!(
                "{}\n{}",
                str_at(target, "location"),
                if handing_off {
                    "请关闭游戏。DiveCrate 会重新核对已有补丁，继续交还管理。"
                } else {
                    "请关闭游戏。解除后可让其他资料库使用这个安装，或在这里重新选择它。"
                }
            ),
            if handing_off {
                "继续交还"
            } else {
                "确认解除"
            },
        )? {
            return Ok(());
        }
        self.core.call("releaseGameTarget", json!({}))?;
        self.done(if handing_off {
            "已交还管理，游戏补丁保留原处"
        } else {
            "已解除游戏目录关联"
        })
    }

    pub fn handoff_arsenal(&mut self) -> Result<()> {
        let preview = self.core.call("previewArsenalHandoff", json!({}))?;
        let result = (|| {
            if !self.ui.confirm(
                "交还 Arsenal 部署管理",
                format!("{}\n已核对 {} 个独立副本。交还只释放 DiveCrate 的关联与管理记录，补丁保留在游戏目录。",
                    str_at(&preview, "location"), num(&preview, "files")),
                "确认交还",
            )? {
                return Ok(());
            }
            self.core.commit("commitArsenalHandoff", &preview)?;
            self.done("已交还管理，游戏补丁保留原处")
        })();
        complete(
            result,
            self.core.release(&[str_at(&preview, "previewRef").into()]),
        )
    }
}

pub fn deployment_label(state: &str) -> &'static str {
    match state {
        "unbound" => "尚未选择游戏目录",
        "pending" => "需要核对上次操作",
        "blocked" => "请先解决兼容性问题",
        "migrationReview" => "选择与迁入时不同 · 部署前需核对",
        "empty" => "当前预设没有启用 MOD",
        "emptyWithDeployment" => "当前预设为空 · 游戏里仍有部署记录",
        "different" => "有待部署的变更",
        "recordOnly" => "文件与记录相同 · 有记录可更新",
        "matchesRecord" => "与上次部署记录一致",
        _ => "暂时无法确认部署状态",
    }
}

pub fn deployment_state_for_screen<'a>(state: &'a str, analysis: &Value) -> &'a str {
    let mut blockers = rows(analysis, "findings")
        .iter()
        .filter(|finding| finding["level"] == "blocker");
    if matches!(state, "blocked" | "unbound")
        && blockers
            .next()
            .is_some_and(|finding| finding["code"] == "MIGRATION_REVIEW")
        && blockers.all(|finding| finding["code"] == "MIGRATION_REVIEW")
    {
        "migrationReview"
    } else {
        state
    }
}

pub fn group_description(group: &Value) -> String {
    let before = num(group, "beforeFiles");
    let after = num(group, "afterFiles");
    let added = num(group, "contentAdded");
    let removed = num(group, "contentRemoved");
    let records = num(group, "record");
    if num(group, "create") + num(group, "replace") + num(group, "remove") == 0 {
        return format!("更新 {records} 个文件的归属记录");
    }
    match (before, after, added, removed) {
        (_, 0, _, _) => format!("不再部署 · 原有 {before} 个文件"),
        (0, _, _, _) => format!("开始部署 · 共 {after} 个文件"),
        (_, _, 0, 0) => "仍启用 · 仅重新编号或更改存放方式".into(),
        (_, _, 0, _) => format!("仍启用 · 少部署 {removed} 个文件"),
        (_, _, _, 0) => format!("仍启用 · 多部署 {added} 个文件"),
        _ => format!("仍启用 · 新增 {added} 个文件 · 移除 {removed} 个旧文件"),
    }
}
