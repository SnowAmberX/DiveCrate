use crate::{
    app::{Command, Data},
    form::FieldKind,
    picker::Kind,
    protocol::{Input, Output, PickResult, StatePatch},
    screen::{ActiveForm, Screen},
};
use anyhow::{Context, Result, ensure};
use divecrate::api::{DeploymentPhase, DeploymentProgress};
use std::{
    io::Write,
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender},
    time::Duration,
};

type PickReply = SyncSender<Result<Vec<PathBuf>>>;

pub enum Message {
    Input(Input),
    Catalog(serde_json::Value),
    Display(Box<Data>),
    Ask(Box<ActiveForm>),
    Pick(Kind, String, PickReply),
    WatchDeployment(bool),
    Idle,
    Crashed,
    Disconnected,
}

enum PendingPick {
    Worker(Kind, PickReply),
    FormFolder(String),
}

pub struct Controller {
    screen: Screen,
    catalog_sender: Option<Sender<Message>>,
    checking: bool,
    form_id: u64,
    form_edits: u64,
    picker: Option<PendingPick>,
    loading: bool,
    deployment: DeploymentProgress,
    progress: Option<(&'static str, String)>,
}

impl Controller {
    pub fn new(deployment: DeploymentProgress) -> Self {
        Self {
            screen: Screen::default(),
            catalog_sender: None,
            checking: false,
            form_id: 0,
            form_edits: 0,
            picker: None,
            loading: true,
            deployment,
            progress: None,
        }
    }

    pub fn enable_catalog(&mut self, sender: Sender<Message>) {
        self.catalog_sender = Some(sender);
    }

    pub fn start(&self, output: &mut impl Write) -> Result<()> {
        let mut patch = StatePatch::default();
        patch.set("app-version", env!("CARGO_PKG_VERSION"));
        patch.set("loading", true);
        patch.set("ready", false);
        patch.set("dialog", "");
        patch.set("page", "library");
        patch.set("status", "正在打开本地资料库…");
        patch.send(output)
    }

    pub fn run(
        &mut self,
        inbox: &Receiver<Message>,
        commands: &Sender<Command>,
        output: &mut impl Write,
    ) -> Result<bool> {
        loop {
            let received = if self.progress.is_some() {
                inbox.recv_timeout(Duration::from_millis(100))
            } else {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match received {
                Ok(Message::Disconnected) | Err(RecvTimeoutError::Disconnected) => {
                    return Ok(false);
                }
                Ok(message) => {
                    if self.handle(message, commands, output)? {
                        return Ok(true);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let mut patch = StatePatch::default();
                    self.poll_progress(&mut patch);
                    patch.send(output)?;
                }
            }
        }
    }

    fn handle(
        &mut self,
        message: Message,
        commands: &Sender<Command>,
        output: &mut impl Write,
    ) -> Result<bool> {
        let mut patch = StatePatch::default();
        match message {
            Message::Input(input) => {
                if self.input(input, commands, &mut patch, output)? {
                    return Ok(true);
                }
            }
            Message::Display(data) => self.screen.update(*data, &mut patch),
            Message::Catalog(info) => {
                self.checking = false;
                patch.set("manager-catalog", info);
            }
            Message::Ask(form) => {
                self.form_id = self.form_id.checked_add(1).context("表单编号已用完")?;
                self.form_edits = 0;
                patch.set("form-id", self.form_id);
                form.paint(&mut patch);
                self.screen.form = Some(*form);
            }
            Message::Pick(kind, title, response) => {
                self.picker = Some(PendingPick::Worker(kind, response));
                Output::Pick {
                    kind,
                    title: &title,
                }
                .send(output)?;
            }
            Message::WatchDeployment(active) => {
                let label = if active {
                    "正在核对游戏目录"
                } else {
                    ""
                };
                self.progress = active.then(|| (label, String::new()));
                patch.set("deployment-progress", label);
                patch.set("deployment-count", "");
            }
            Message::Idle => {
                self.loading = false;
                patch.set("loading", false);
            }
            Message::Crashed => {
                self.screen.form = None;
                self.picker = None;
                self.progress = None;
                self.loading = false;
                patch.set("dialog", "");
                patch.set("deployment-progress", "");
                patch.set("deployment-count", "");
                patch.set("ready", false);
                patch.set("loading", false);
                patch.set("issue", true);
                patch.set("status", "资料库处理意外中断，请关闭窗口后重新打开。");
            }
            Message::Disconnected => unreachable!("handled before dispatch"),
        }
        if patch.contains("form-rows") {
            patch.set("form-edits", self.form_edits);
        }
        patch.send(output)?;
        Ok(false)
    }

    fn input(
        &mut self,
        input: Input,
        commands: &Sender<Command>,
        patch: &mut StatePatch,
        output: &mut impl Write,
    ) -> Result<bool> {
        if input.form_id().is_some_and(|id| {
            id != self.form_id || self.screen.form.is_none() || self.picker.is_some()
        }) {
            return Ok(false);
        }
        match input {
            Input::ManagerCatalog((manual,)) => {
                if !self.checking
                    && let Some(tx) = self.catalog_sender.clone()
                {
                    self.checking = true;
                    std::thread::spawn(move || {
                        let _ = tx.send(Message::Catalog(crate::updates::catalog(manual)));
                    });
                }
            }
            Input::Shutdown(_) => {
                if self.screen.form.is_some() {
                    patch.set("dialog-warning", "请先完成或取消当前步骤。");
                } else if self.loading {
                    patch.set("status", "请等当前操作完成后再关闭。");
                } else {
                    return Ok(true);
                }
            }
            Input::Action(key, arg) => self.queue(Command::Action(key, arg), commands, patch),
            Input::PickProfile((id,)) => {
                self.queue(Command::Action("profile".into(), id), commands, patch);
            }
            Input::ToggleMod(id, enabled) => {
                self.queue(Command::Toggle(id, enabled), commands, patch)
            }
            Input::MoveMod(id, delta) => self.queue(Command::Move(id, delta), commands, patch),
            Input::ToggleOption(id, index) => {
                self.queue(Command::Options(id, index, None), commands, patch);
            }
            Input::PickVariant(id, index, child) => {
                self.queue(Command::Options(id, index, Some(child)), commands, patch);
            }
            Input::ImportFiles((paths,)) if self.screen.data.bound() && !paths.is_empty() => {
                match validate_paths(paths, Kind::Packages) {
                    Ok(paths) => self.queue(Command::Import(paths), commands, patch),
                    Err(error) => {
                        patch.set("issue", true);
                        patch.set("status", error.to_string());
                    }
                }
            }
            Input::ImportFiles(_) => {}
            Input::FilterChanged(query, filter) => {
                self.screen.search = query;
                self.screen.filter = filter;
                self.screen.paint(patch);
            }
            Input::SettingsFilter((query,)) => {
                self.screen.settings_search = query;
                self.screen.paint(patch);
            }
            Input::SortChanged(_) => {
                self.screen.alphabetical = !self.screen.alphabetical;
                self.screen.paint(patch);
            }
            Input::PickMod((id,)) => {
                self.screen.selected = id;
                self.screen.conflict_options.clear();
                self.screen.paint(patch);
            }
            Input::Picked(result) => self.picked(result, patch),

            Input::FormChange(_, key, text) => {
                self.form_edits = self
                    .form_edits
                    .checked_add(1)
                    .context("表单编辑次数已用完")?;
                self.form_change(&key, text, patch);
            }
            Input::FormStep(_, key, direction) => self.form_step(&key, direction, patch),
            Input::FormFilter(_, query) => {
                if let Some(form) = &mut self.screen.form {
                    form.form.query = query;
                    form.paint_rows(patch);
                }
            }
            Input::FormShortcut(_, index) => self.form_shortcut(index, patch),
            Input::FormFolder(_, key) => {
                if self.screen.form.as_ref().is_some_and(|form| {
                    form.form
                        .fields
                        .iter()
                        .any(|f| f.key == key && f.enabled && f.kind == FieldKind::Folder)
                }) {
                    self.picker = Some(PendingPick::FormFolder(key));
                    Output::Pick {
                        kind: Kind::Folder,
                        title: "选择要使用的文件夹",
                    }
                    .send(output)?;
                }
            }
            Input::FormFinish(_, accept) => {
                if let Some(form) = self.screen.form.take() {
                    let values = accept.then(|| form.answer());
                    patch.set("dialog", "");
                    let _ = form.response.send(values);
                }
            }
        }
        Ok(false)
    }

    fn queue(&mut self, command: Command, commands: &Sender<Command>, patch: &mut StatePatch) {
        if self.loading || self.screen.form.is_some() || self.picker.is_some() {
            return;
        }
        if commands.send(command).is_err() {
            patch.set("status", "工作线程已停止，请关闭窗口后重新打开。");
            patch.set("issue", true);
            return;
        }
        self.loading = true;
        patch.set("loading", true);
        patch.set("issue", false);
        patch.set("status", "正在处理…");
    }

    fn form_change(&mut self, key: &str, text: String, patch: &mut StatePatch) {
        let Some(form) = &mut self.screen.form else {
            return;
        };
        let Some(field) = form
            .form
            .fields
            .iter_mut()
            .find(|f| f.key == key && f.enabled)
        else {
            return;
        };
        field.value = text;
        if matches!(field.kind, FieldKind::Check | FieldKind::Toggle) || field.steppable() {
            form.paint_rows(patch);
        }
        patch.set("dialog-warning", "");
    }

    fn form_step(&mut self, key: &str, direction: i32, patch: &mut StatePatch) {
        let Some(form) = &mut self.screen.form else {
            return;
        };
        if let Some(field) = form.form.fields.iter_mut().find(|f| f.key == key)
            && let Some(next) = field.step(direction)
        {
            field.value = next;
            form.paint_rows(patch);
            patch.set("dialog-warning", "");
        }
    }

    fn form_shortcut(&mut self, index: usize, patch: &mut StatePatch) {
        let Some(form) = &mut self.screen.form else {
            return;
        };
        let Some(shortcut) = form.form.shortcuts.get(index) else {
            return;
        };
        let values = shortcut.values.clone();
        if shortcut.respond {
            let form = self
                .screen
                .form
                .take()
                .expect("shortcut belongs to the active form");
            let mut draft = form.answer();
            draft.extend(values);
            patch.set("dialog", "");
            let _ = form.response.send(Some(draft));
        } else {
            form.form.preserve(&values);
            form.paint_rows(patch);
            patch.set("dialog-warning", "");
        }
    }

    fn picked(&mut self, result: PickResult, patch: &mut StatePatch) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        let kind = match &picker {
            PendingPick::Worker(kind, _) => *kind,
            PendingPick::FormFolder(_) => Kind::Folder,
        };
        let paths = match result {
            PickResult::Paths((paths,)) => validate_paths(paths, kind),
            PickResult::Failed((_, reason)) => Err(anyhow::Error::msg(reason)),
        };
        match picker {
            PendingPick::Worker(_, response) => {
                let _ = response.send(paths);
            }
            PendingPick::FormFolder(key) => match paths {
                Ok(paths) => {
                    if let Some(path) = paths.first()
                        && let Some(form) = &mut self.screen.form
                        && let Some(field) = form.form.fields.iter_mut().find(|f| f.key == key)
                    {
                        field.value = path.to_string_lossy().into_owned();
                        form.paint_rows(patch);
                        patch.set("dialog-warning", "");
                    }
                }
                Err(error) => patch.set("dialog-warning", error.to_string()),
            },
        }
    }

    fn poll_progress(&mut self, patch: &mut StatePatch) {
        let Some(update) = self.deployment.snapshot() else {
            return;
        };
        let label = match update.phase {
            DeploymentPhase::Checking => "正在核对游戏目录",
            DeploymentPhase::Preparing => "正在准备文件",
            DeploymentPhase::MovingOld => "正在移开原文件",
            DeploymentPhase::Publishing => "正在放入新文件",
            DeploymentPhase::Verifying => "正在核对文件与部署记录",
            DeploymentPhase::RollingBack => "正在撤回未完成的改动",
            DeploymentPhase::Finishing => "正在清理暂存文件",
        };
        let count = update.files.map_or_else(String::new, |(done, total)| {
            format!("{done} / {total} 个文件")
        });
        if self
            .progress
            .as_ref()
            .is_some_and(|current| *current != (label, count.clone()))
        {
            patch.set("deployment-progress", label);
            patch.set("deployment-count", &count);
            self.progress = Some((label, count));
        }
    }
}

fn validate_paths(paths: Vec<PathBuf>, kind: Kind) -> Result<Vec<PathBuf>> {
    ensure!(
        (kind == Kind::Packages || paths.len() <= 1)
            && paths
                .iter()
                .all(|p| p.is_absolute() && p.to_str().is_some()),
        "无法完整读取所选路径，请换到可识别的位置再试"
    );
    Ok(paths)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::{Field, Form};
    use serde_json::{Value, json};

    fn input(event: &str, args: Value) -> Message {
        Message::Input(serde_json::from_value(json!({ "event": event, "args": args })).unwrap())
    }

    fn last_packet(output: &[u8]) -> Value {
        let line = std::str::from_utf8(output).unwrap().lines().last().unwrap();
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn forms_and_picker_keep_the_worker_busy_until_the_operation_finishes() -> Result<()> {
        let mut controller = Controller::new(DeploymentProgress::default());
        let (commands, queue) = std::sync::mpsc::channel();
        let (response, answers) = std::sync::mpsc::sync_channel(1);
        let mut output = Vec::new();

        controller.start(&mut output)?;
        assert_eq!(last_packet(&output)["data"]["loading"], true);
        assert!(!controller.handle(input("shutdown", json!([])), &commands, &mut output)?);
        assert_eq!(
            last_packet(&output)["data"]["status"],
            "请等当前操作完成后再关闭。"
        );
        controller.handle(Message::Idle, &commands, &mut output)?;
        controller.handle(
            input("action", json!(["rename-profile", ""])),
            &commands,
            &mut output,
        )?;
        assert!(matches!(queue.try_recv()?, Command::Action(key, _) if key == "rename-profile"));
        assert_eq!(last_packet(&output)["data"]["loading"], true);

        let mut form = Form::new("预设", "保存");
        form.fields.push(Field::input("name", "名称", "旧"));
        form.fields.push(Field::folder("location", "文件夹", ""));
        controller.handle(
            Message::Ask(Box::new(ActiveForm { form, response })),
            &commands,
            &mut output,
        )?;
        let shown = last_packet(&output);
        assert_eq!(shown["data"]["dialog"], "form");
        let form_id = shown["data"]["form-id"].as_u64().unwrap();
        assert_eq!(form_id, 1);
        assert_eq!(shown["data"]["form-rows"][0]["group-pos"], 0);
        controller.handle(
            input("form-change", json!([form_id, "name", "新"])),
            &commands,
            &mut output,
        )?;
        assert_eq!(last_packet(&output)["data"], json!({"dialog-warning": ""}));

        controller.handle(
            input("form-folder", json!([form_id, "location"])),
            &commands,
            &mut output,
        )?;
        assert_eq!(last_packet(&output)["type"], "pick");
        assert_eq!(last_packet(&output)["kind"], "folder");
        controller.handle(
            input("form-finish", json!([form_id, true])),
            &commands,
            &mut output,
        )?;
        assert!(matches!(
            answers.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        controller.handle(
            input("picked", json!([["relative/path"]])),
            &commands,
            &mut output,
        )?;
        assert_eq!(
            last_packet(&output)["data"]["dialog-warning"],
            "无法完整读取所选路径，请换到可识别的位置再试"
        );
        controller.handle(
            input("form-folder", json!([form_id, "location"])),
            &commands,
            &mut output,
        )?;
        let path = std::env::current_dir()?.join("测试");
        controller.handle(input("picked", json!([[path]])), &commands, &mut output)?;
        assert_eq!(
            last_packet(&output)["data"]["form-rows"][1]["text"],
            path.to_str().unwrap()
        );
        assert!(!controller.handle(input("shutdown", json!([])), &commands, &mut output)?);
        assert_eq!(
            last_packet(&output)["data"]["dialog-warning"],
            "请先完成或取消当前步骤。"
        );
        controller.handle(
            input("form-finish", json!([form_id, true])),
            &commands,
            &mut output,
        )?;
        let answer = answers.try_recv()?.unwrap();
        assert_eq!(answer["name"], "新");
        assert_eq!(answer["location"], path.to_str().unwrap());
        assert_eq!(last_packet(&output)["data"], json!({"dialog": ""}));

        controller.handle(input("move-mod", json!(["id", 1])), &commands, &mut output)?;
        assert!(queue.try_recv().is_err());
        assert!(!controller.handle(input("shutdown", json!([])), &commands, &mut output)?);
        controller.handle(Message::Idle, &commands, &mut output)?;
        assert_eq!(last_packet(&output)["data"]["loading"], false);
        assert!(controller.handle(input("shutdown", json!([])), &commands, &mut output)?);
        Ok(())
    }

    #[test]
    fn cancel_after_folder_picker_ignores_only_the_early_finish() -> Result<()> {
        let mut controller = Controller::new(DeploymentProgress::default());
        let (commands, _) = std::sync::mpsc::channel();
        let (response, answers) = std::sync::mpsc::sync_channel(1);
        let mut output = Vec::new();
        let form = Form::new("选择目录", "确认").field(Field::folder("location", "文件夹", ""));
        controller.handle(
            Message::Ask(Box::new(ActiveForm { form, response })),
            &commands,
            &mut output,
        )?;
        let id = last_packet(&output)["data"]["form-id"].as_u64().unwrap();
        for event in [
            input("form-folder", json!([id, "location"])),
            input("form-finish", json!([id, true])),
            input("picked", json!([[]])),
            input("form-finish", json!([id, false])),
        ] {
            controller.handle(event, &commands, &mut output)?;
        }
        assert!(answers.try_recv()?.is_none());
        assert_eq!(last_packet(&output)["data"]["dialog"], "");
        Ok(())
    }

    #[test]
    fn stale_events_cannot_answer_or_change_the_next_form() -> Result<()> {
        let mut controller = Controller::new(DeploymentProgress::default());
        let (commands, _) = std::sync::mpsc::channel();
        let mut output = Vec::new();
        let form = Form::new("预设", "保存")
            .field(Field::check("enabled", "启用", false))
            .field(Field::input("name", "名称", "初始值"));
        let (first_response, first_answers) = std::sync::mpsc::sync_channel(1);
        controller.handle(
            Message::Ask(Box::new(ActiveForm {
                form: form.clone(),
                response: first_response,
            })),
            &commands,
            &mut output,
        )?;
        let first = last_packet(&output)["data"]["form-id"].as_u64().unwrap();
        controller.handle(
            input("form-change", json!([first, "enabled", "1"])),
            &commands,
            &mut output,
        )?;
        assert_eq!(last_packet(&output)["data"]["form-edits"], 1);
        controller.handle(
            input("form-finish", json!([first, true])),
            &commands,
            &mut output,
        )?;
        assert_eq!(first_answers.try_recv()?.unwrap()["enabled"], "1");

        let (response, answers) = std::sync::mpsc::sync_channel(1);
        controller.handle(
            Message::Ask(Box::new(ActiveForm { form, response })),
            &commands,
            &mut output,
        )?;
        let shown = last_packet(&output);
        let second = shown["data"]["form-id"].as_u64().unwrap();
        assert_eq!(second, first + 1);
        assert_eq!(shown["data"]["form-edits"], 0);

        let before_stale = output.len();
        controller.handle(
            input("form-finish", json!([first, true])),
            &commands,
            &mut output,
        )?;
        controller.handle(
            input("form-change", json!([first, "name", "过期"])),
            &commands,
            &mut output,
        )?;
        assert_eq!(output.len(), before_stale);
        assert!(matches!(
            answers.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));

        controller.handle(
            input("form-change", json!([second, "enabled", "1"])),
            &commands,
            &mut output,
        )?;
        let toggle = last_packet(&output);
        assert_eq!(toggle["data"]["form-edits"], 1);
        assert_eq!(toggle["data"]["form-rows"][0]["checked"], true);
        controller.handle(
            input("form-change", json!([second, "name", "新值"])),
            &commands,
            &mut output,
        )?;
        assert_eq!(last_packet(&output)["data"], json!({"dialog-warning": ""}));
        controller.handle(
            input("form-filter", json!([second, ""])),
            &commands,
            &mut output,
        )?;
        let refreshed = last_packet(&output);
        assert_eq!(refreshed["data"]["form-edits"], 2);
        assert_eq!(refreshed["data"]["form-rows"][1]["text"], "新值");

        controller.handle(
            input("form-finish", json!([second, true])),
            &commands,
            &mut output,
        )?;
        let saved = answers.try_recv()?.unwrap();
        assert_eq!(saved["name"], "新值");
        assert_eq!(saved["enabled"], "1");
        assert!(
            serde_json::from_value::<Input>(json!({"event": "form-finish", "args": [true]}))
                .is_err()
        );
        Ok(())
    }
}
