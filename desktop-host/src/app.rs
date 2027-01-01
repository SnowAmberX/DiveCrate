use crate::{
    core::{Core, complete, flag, num, rows, str_at},
    form::{Dialogs, Field, Form, choice, value},
    picker::Kind,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Default)]
pub struct Data {
    pub hello: Value,
    pub workspace: Value,
    pub analysis: Value,
    pub loader_diagnostic: Value,
    pub deployment: Value,
    pub settings: Vec<Value>,
    pub settings_path: String,
    pub settings_error: Option<String>,
    pub settings_candidates: Vec<PathBuf>,
    pub settings_live: bool,
    pub settings_pending: BTreeSet<String>,
    pub volume_space: Option<(u64, u64)>,
    pub arsenal_candidate: String,
    pub page: String,
    pub focus: String,
    pub conflict_focus: String,
    pub conflict_options: Vec<usize>,
    pub conflict_jump: u64,
    pub reset: u64,
    pub status: String,
    pub warning: bool,
}

impl Data {
    pub fn bound(&self) -> bool {
        self.workspace.is_object()
    }
    pub fn mods(&self) -> &[Value] {
        rows(&self.workspace, "mods")
    }
    pub fn sidebar_loader(&self) -> Option<&Value> {
        let mut loaders = self.mods().iter().filter(|m| flag(m, "loader"));
        loaders
            .clone()
            .find(|m| flag(m, "enabled"))
            .or_else(|| loaders.next())
    }
    pub fn profiles(&self) -> &[Value] {
        rows(&self.workspace, "profiles")
    }
    pub fn active_id(&self) -> &str {
        str_at(&self.workspace, "active")
    }
    pub fn active(&self) -> &Value {
        self.profiles()
            .iter()
            .find(|p| p["id"] == self.active_id())
            .unwrap_or(&Value::Null)
    }
    pub fn find_mod(&self, id: &str) -> Result<&Value> {
        self.mods()
            .iter()
            .find(|m| m["id"] == id)
            .context("找不到这个 MOD，请重新选择")
    }
}

pub trait Desktop: Dialogs {
    fn display(&self, data: &Data);
    fn settings_candidates(&self) -> Vec<PathBuf>;
    fn game_candidates(&self) -> Vec<PathBuf>;
    fn launch_game(&self, core: &mut Core) -> Result<()>;
    fn deploy_operation(&self, core: &mut Core, method: &str, input: Value) -> Result<Value> {
        core.call(method, input)
    }
    fn loader_runtime(&self, _: &mut Core, _: Option<&str>) -> Value {
        Value::Null
    }
    fn query_update(&self, target: &crate::updates::Target) -> Result<Value> {
        target.query()
    }
    fn grant_system_settings(&self, _: &mut Core) -> Result<Option<(String, PathBuf)>> {
        Ok(None)
    }
}

pub enum Command {
    Start,
    Action(String, String),
    Import(Vec<PathBuf>),
    Toggle(String, bool),
    Move(String, i32),
    Options(String, usize, Option<usize>),
    Shutdown,
}

pub struct App<U> {
    pub core: Core,
    pub ui: U,
    pub data: Data,
    pub settings_ref: Option<String>,
    pub settings_override: Option<PathBuf>,
    pub discovered_arsenal: bool,
    program: PathBuf,
}

impl<U: Desktop> App<U> {
    pub fn new(program: &Path, ui: U) -> Result<Self> {
        let (core, hello) = Core::open(program)?;
        Ok(Self {
            core,
            ui,
            data: Data {
                hello,
                page: "library".into(),
                ..Data::default()
            },
            settings_ref: None,
            settings_override: None,
            discovered_arsenal: false,
            program: program.to_owned(),
        })
    }

    pub fn publish(&self) {
        self.ui.display(&self.data);
    }

    pub fn say(&mut self, text: impl Into<String>, warning: bool) {
        self.data.status = text.into();
        self.data.warning = warning;
    }

    pub fn process(&mut self, command: Command) {
        self.say("", false);
        if let Err(error) = self.execute(command) {
            let message = error.to_string();
            if self.data.bound() {
                let _ = self.reload();
            }
            self.say(&message, true);
            self.publish();
            let _ = self.ui.message("操作未完成", &message);
        }
        if self.data.status.is_empty() {
            self.say(
                if self.data.bound() {
                    "资料保存在本机 · 修改会自动保存"
                } else {
                    "请选择一个资料库"
                },
                false,
            );
        }
        self.publish();
    }

    pub fn execute(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Start => self.start(),
            Command::Action(action, argument) => self.action(&action, &argument),
            Command::Import(paths) => self.import_paths(paths),
            Command::Toggle(id, enabled) => {
                self.edit_profile(json!({"kind":"enable","modId":id,"enabled":enabled}), &id)
            }
            Command::Move(id, delta) => self.move_mod(&id, delta),
            Command::Options(id, option, child) => self.adjust_choice(&id, option, child),
            Command::Shutdown => {
                self.core.close();
                Ok(())
            }
        }
    }

    fn action(&mut self, action: &str, argument: &str) -> Result<()> {
        match action {
            "default" => self.use_default(),
            "open" | "create" => self.pick_library(action),
            "change-library" => self.change_library(),
            "page" => {
                ensure!(
                    matches!(
                        argument,
                        "library" | "check" | "settings" | "migration" | "storage"
                    ),
                    "找不到页面"
                );
                if argument == "check" {
                    self.open_check_page();
                    return Ok(());
                }
                self.data.page = argument.into();
                if argument == "migration" && !self.discovered_arsenal {
                    self.discover_arsenal()?;
                }
                if argument == "settings" {
                    self.refresh_settings()?;
                }
                if argument == "storage" {
                    self.refresh_volume();
                }
                Ok(())
            }
            "profile" => self.switch_profile(argument),
            "new-profile" => self.profile_form("new"),
            "copy-profile" => self.profile_form("copy"),
            "rename-profile" => self.profile_form("rename"),
            "delete-profile" => self.delete_profile(),
            "rename-mod" => self.rename_mod(argument),
            "remove-member" => self.remove_member(argument),
            "versions" => self.versions(argument),
            "mod-updates" => self.mod_updates(argument),
            "app-updates" => self.app_updates(),
            "app-settings" => self.app_settings(),
            "loader" => self.manage_loader(),
            "loader-select" => self.select_loader_tab(argument),
            "packages" => self.pick_packages(Kind::Packages),
            "package-folder" => self.pick_packages(Kind::Folder),
            "analyze" => {
                self.refresh_analysis()?;
                self.say("兼容性检查完成", false);
                Ok(())
            }
            "show-conflicts" => self.show_conflicts(argument),
            "review-conflict" => self.review_conflict(argument),
            "prefer-conflict" => self.prefer_conflict(argument),
            "export" => self.export_files(),
            "deploy" => self.deploy("apply", false),
            "deploy-launch" => self.deploy("apply", true),
            "launch" => self.launch_game(),
            "deployment-changes" => self.review_deployment_changes(argument),
            "clear-deploy" => self.deploy("purge", false),
            "game-target" => self.choose_game_target().map(|_| ()),
            "release-game-target" => self.release_game_target(),
            "recover-deploy" => self.recover_deployment(),
            "adopt-arsenal" => self.adopt_arsenal(),
            "restore-arsenal" => self.deploy("restoreOrigin", false),
            "handoff-arsenal" => self.handoff_arsenal(),
            "verify-library" => self.verify_library(),
            "refresh-volume" => {
                self.refresh_volume();
                Ok(())
            }
            "verify-output" => self.verify_output(argument),
            "dismiss-output" => self.dismiss_output(argument),
            "settings-root" => self.read_settings(),
            "settings-refresh" => self.refresh_settings(),
            "settings-candidate" => self.select_settings_candidate(argument),
            "settings-panel" => self.settings_panel(argument),
            "settings-preview" => self.package_settings_panel(argument),
            "find-arsenal" => self.discover_arsenal(),
            "arsenal-manual" => self.migrate(None, false),
            "arsenal-auto" | "arsenal-last" => self.migrate(
                Some(PathBuf::from(&self.data.arsenal_candidate)),
                action == "arsenal-last",
            ),
            "use-migrated-profile" => self.use_migrated_profile(argument),
            "review-migration" => {
                let profile = if argument.is_empty() {
                    self.data.active_id().to_owned()
                } else {
                    argument.into()
                };
                self.review_migration(&profile)
            }
            _ => bail!("不支持这项操作"),
        }
    }

    fn start(&mut self) -> Result<()> {
        if flag(&self.data.hello, "canDefault") {
            if let Err(error) = self.use_default() {
                self.say(error.to_string(), true);
            }
        }
        Ok(())
    }

    fn use_default(&mut self) -> Result<()> {
        ensure!(
            flag(&self.data.hello, "canDefault"),
            "程序旁的资料库位置不可用，请另选"
        );
        let mode = if flag(&self.data.hello, "exists") {
            "open"
        } else {
            "create"
        };
        self.bind(mode, None)
    }

    pub fn bind(&mut self, mode: &str, path: Option<&Path>) -> Result<()> {
        let source = path
            .map(|p| self.core.grant("workspaceRoot", p))
            .transpose()?;
        let reply = self.core.call(
            "bindWorkspace",
            json!({"mode":mode,"workspaceRootRef":source}),
        );
        let cleanup = source.map_or(Ok(()), |id| self.core.release(&[id]));
        self.data.workspace = complete(reply, cleanup)?;
        let interrupted_deploy = flag(&self.data.workspace["gameTarget"], "pending");
        let releasing = flag(&self.data.workspace["gameTarget"], "releasing");
        let pending = interrupted_deploy
            || releasing
            || !rows(&self.data.workspace, "pendingOutputs").is_empty();
        self.data.page = if pending { "storage" } else { "library" }.into();
        self.data.volume_space = None;
        if pending {
            self.refresh_volume();
        }
        self.data.reset += 1;
        self.refresh_analysis()?;
        self.say(
            if releasing {
                "解除游戏目录关联需要继续核对"
            } else if interrupted_deploy {
                "上次部署需要核对 · 请先关闭游戏"
            } else if pending {
                "上次输出需要核对，文件已保留在原处"
            } else if self.data.workspace["gameTarget"].is_object() {
                "已打开本地资料库 · 已记住游戏目录"
            } else {
                "已打开本地资料库 · 未连接游戏目录"
            },
            pending,
        );
        Ok(())
    }

    fn pick_library(&mut self, mode: &str) -> Result<()> {
        let title = if mode == "open" {
            "选择已有的 DiveCrate 资料库"
        } else {
            "选择空文件夹作为资料库"
        };
        let Some(folder) = self.ui.choose_path(Kind::Folder, title)? else {
            return Ok(());
        };
        if cfg!(windows)
            && folder
                .to_string_lossy()
                .get(..3)
                .is_some_and(|root| root.eq_ignore_ascii_case("C:\\"))
            && !self.ui.confirm(
                "确定使用 C 盘？",
                format!(
                    "模组、预设和暂存文件都会放在你选的位置。\n{}",
                    folder.display()
                ),
                "使用这个位置",
            )?
        {
            return Ok(());
        }
        self.bind(mode, Some(&folder))
    }

    fn change_library(&mut self) -> Result<()> {
        if !self.ui.confirm(
            "打开其他资料库",
            "已保存的文件、版本和预设会留在原处。下次启动仍优先打开程序旁的 Data。",
            "前往选择",
        )? {
            return Ok(());
        }
        let (next, hello) = Core::open(&self.program)?;
        self.core.close();
        self.core = next;
        self.data = Data {
            hello,
            page: "library".into(),
            reset: self.data.reset + 1,
            ..Data::default()
        };
        self.settings_ref = None;
        self.settings_override = None;
        self.discovered_arsenal = false;
        self.say("请选择要打开或新建的资料库", false);
        Ok(())
    }

    pub fn reload(&mut self) -> Result<()> {
        self.data.workspace = self.core.call("getWorkspace", json!({}))?;
        if self.data.page == "storage" {
            self.refresh_volume();
        }
        self.refresh_analysis()
    }

    fn refresh_volume(&mut self) {
        self.data.volume_space =
            divecrate::fsx::volume_space(Path::new(str_at(&self.data.workspace, "location")));
    }

    pub fn refresh_analysis(&mut self) -> Result<()> {
        // Clear old findings first so a failed check cannot present them as current.
        self.data.analysis = Value::Null;
        self.data.loader_diagnostic = Value::Null;
        self.data.deployment = json!({"state":"unknown"});
        let mut comparison = self.core.call("compareGameDeployment", json!({}))?;
        if num(self.data.active(), "enabled") != 0 {
            self.data.analysis = comparison["analysis"].take();
        }
        self.data.deployment = comparison;
        if self.data.page == "check" {
            self.refresh_loader_diagnostic();
        }
        Ok(())
    }

    pub fn open_check_page(&mut self) {
        if self.data.page != "check" {
            self.data.page = "check".into();
            self.refresh_loader_diagnostic();
        }
    }

    fn refresh_loader_diagnostic(&mut self) {
        self.data.loader_diagnostic = if self
            .data
            .sidebar_loader()
            .is_some_and(|m| flag(m, "enabled"))
        {
            self.ui.loader_runtime(&mut self.core, None)
        } else {
            Value::Null
        };
    }

    pub fn done(&mut self, status: impl Into<String>) -> Result<()> {
        self.reload()?;
        self.say(status, false);
        Ok(())
    }

    pub fn with_source<T>(
        &mut self,
        kind: &str,
        path: &Path,
        run: impl FnOnce(&mut Self, &str) -> Result<T>,
    ) -> Result<T> {
        let source = self.core.grant(kind, path)?;
        let result = run(self, &source);
        complete(result, self.core.release(&[source]))
    }

    pub fn auto_save(
        &mut self,
        label: &str,
        mut save: impl FnMut(&mut Core) -> Result<()>,
    ) -> Result<bool> {
        let original = self.core.revision();
        let profile = self.data.active_id().to_owned();
        loop {
            let current = self.core.revision() == original && self.data.active_id() == profile;
            if !current {
                self.ui.message(
                    "这次修改已过期",
                    "资料库版本或当前预设已变化。将重新读取资料库，请在当前内容上重新调整。",
                )?;
                self.done("已重新读取资料库，未重复保存")?;
                return Ok(false);
            }
            let Err(error) = save(&mut self.core) else {
                return Ok(true);
            };
            self.say(format!("尚未保存 · {label}"), true);
            self.publish();
            loop {
                let mut form = Form::new("自动保存未完成", "重试保存").text(format!(
                    "{label}\n{error}\n这次修改仍保留，可以重试保存或放弃。"
                ));
                form.cancel = "放弃修改".into();
                if self.ui.ask(&form)?.is_some() {
                    break;
                }
                if self.ui.confirm(
                    "放弃这次未保存的修改？",
                    "已保存的修改会保留。放弃后将重新读取资料库。",
                    "确认放弃",
                )? {
                    self.done("已放弃这次修改")?;
                    return Ok(false);
                }
            }
        }
    }

    pub(crate) fn switch_profile(&mut self, id: &str) -> Result<()> {
        if id == self.data.active_id() {
            return Ok(());
        }
        self.core.call("selectProfile", json!({"profileId":id}))?;
        self.data.reset += 1;
        self.done("已切换预设 · 共用版本和可选内容保持不变")
    }

    fn profile_form(&mut self, mode: &str) -> Result<()> {
        let active = str_at(self.data.active(), "name");
        let (title, accept, note, initial) = match mode {
            "copy" => (
                "复制当前预设",
                "创建并切换",
                "复制启用名单和加载顺序。版本和可选内容仍由所有预设共用。",
                format!("{active} 副本"),
            ),
            "rename" => (
                "重命名当前预设",
                "保存名称",
                "这里更改的是预设名称。",
                active.into(),
            ),
            _ => (
                "新建预设",
                "创建并切换",
                "新预设从空名单开始，所有收藏的 MOD 仍可直接使用。",
                String::new(),
            ),
        };
        let form =
            Form::new(title, accept)
                .text(note)
                .field(Field::input("name", "预设名称", initial));
        let Some(answer) = self
            .ui
            .validated(form, |a| validate_name(value(a, "name")))?
        else {
            return Ok(());
        };
        let name = value(&answer, "name").trim();
        let id = self.data.active_id();
        if mode == "rename" {
            self.core
                .call("renameProfile", json!({"profileId":id,"name":name}))?;
        } else {
            self.core.call(
                "createProfile",
                json!({"name":name,"copyFromId":(mode=="copy").then_some(id)}),
            )?;
        }
        self.data.reset += 1;
        self.done("预设已保存")
    }

    fn delete_profile(&mut self) -> Result<()> {
        let options: Vec<_> = self
            .data
            .profiles()
            .iter()
            .filter(|p| p["id"] != self.data.active_id())
            .cloned()
            .collect();
        ensure!(!options.is_empty(), "当前预设不能删除");
        let form = Form::new("删除其他预设", "继续")
            .text("删除会移除这份启用名单与顺序。收藏的 MOD、版本和文件会继续保留。")
            .field(Field::pick(
                "profile",
                "选择预设",
                options.iter().map(|p| str_at(p, "name").into()).collect(),
                None,
            ));
        let Some(answer) = self.ui.validated(form, |a| {
            ensure!(
                choice(a, "profile").is_some_and(|i| i < options.len()),
                "请先选一套预设"
            );
            Ok(())
        })?
        else {
            return Ok(());
        };
        let p = &options[choice(&answer, "profile").unwrap()];
        let name = str_at(p, "name");
        if self.ui.confirm(
            format!("删除「{name}」？"),
            "这份预设的开关和顺序将无法找回。",
            "确认删除",
        )? {
            self.core.call(
                "deleteProfile",
                json!({"profileId":p["id"],"confirmedName":name}),
            )?;
            self.done("预设已删除")?;
        }
        Ok(())
    }

    fn edit_profile(&mut self, edit: Value, mod_id: &str) -> Result<()> {
        let id = self.data.active_id().to_owned();
        let label = format!("预设「{}」", str_at(self.data.active(), "name"));
        if self.auto_save(&label, |core| {
            let p = core.call("previewEdits", json!({"profileId":id,"edits":[edit]}))?;
            core.commit("commitEdits", &p)?;
            Ok(())
        })? {
            self.data.focus = mod_id.into();
            self.done("预设已自动保存 · 游戏文件保持原状")?;
        }
        Ok(())
    }

    fn move_mod(&mut self, id: &str, delta: i32) -> Result<()> {
        let mut rank: Vec<_> = self
            .data
            .mods()
            .iter()
            .filter_map(|m| {
                m["rank"]
                    .as_u64()
                    .map(|rank| (rank, str_at(m, "id").to_owned()))
            })
            .collect();
        rank.sort_by_key(|(r, _)| *r);
        let idx = rank
            .iter()
            .position(|(_, m)| m == id)
            .context("这个 MOD 尚未加入当前预设")?;
        let before = match delta {
            -1 if idx > 0 => Some(rank[idx - 1].1.clone()),
            1 if idx + 1 < rank.len() => rank.get(idx + 2).map(|(_, m)| m.clone()),
            _ => return Ok(()),
        };
        self.edit_profile(json!({"kind":"move","modIds":[id],"before":before}), id)
    }

    fn remove_member(&mut self, id: &str) -> Result<()> {
        if self.ui.confirm(
            "从当前预设移出？",
            "只影响这套预设的开关和位置。其他预设、版本和资料库文件会保留。",
            "移出",
        )? {
            self.edit_profile(json!({"kind":"remove","modId":id}), id)?;
        }
        Ok(())
    }

    fn rename_mod(&mut self, id: &str) -> Result<()> {
        let name = str_at(self.data.find_mod(id)?, "name");
        let form = Form::new("修改显示名", "保存")
            .text("原清单和版本会保留。")
            .field(Field::input("name", "显示名称", name));
        if let Some(answer) = self
            .ui
            .validated(form, |a| validate_name(value(a, "name")))?
        {
            self.core.call(
                "editMetadata",
                json!({"modId":id,"displayName":value(&answer,"name").trim()}),
            )?;
            self.done("显示名已保存")?;
        }
        Ok(())
    }
}

pub fn validate_name(value: &str) -> Result<()> {
    let text = value.trim();
    ensure!(!text.is_empty(), "请输入名称");
    ensure!(text.chars().count() <= 80, "名称最多 80 个字符");
    Ok(())
}
