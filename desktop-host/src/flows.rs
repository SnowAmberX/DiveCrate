use crate::{
    app::{App, Command, Data, Desktop},
    core::{error_is, flag, num, rows, str_at},
    form::{Answers, Dialogs, Form},
    picker::Kind,
};
use anyhow::Result;
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

enum Step {
    Form(String, Option<Answers>),
    ReadOnly(&'static str, Vec<&'static str>),
    Pick(Kind, PathBuf),
    CancelPick(Kind),
    ReviewText(&'static str, Vec<&'static str>, Vec<&'static str>),
    Draft(String, String, String, String),
    Shortcut(String, String),
}
#[derive(Default)]
struct Script {
    steps: RefCell<VecDeque<Step>>,
    settings_candidates: Vec<PathBuf>,
    game_candidates: Vec<PathBuf>,
    launches: Cell<usize>,
    loader_checks: Cell<usize>,
    app_releases: RefCell<Vec<serde_json::Value>>,
    app_update_checks: Cell<usize>,
}
impl Script {
    fn add(&self, items: impl IntoIterator<Item = Step>) {
        self.steps.borrow_mut().extend(items);
    }
    fn checked(&self) {
        assert!(
            self.steps.borrow().is_empty(),
            "expected more dialog or picker steps"
        );
    }
}
impl Dialogs for Script {
    fn ask(&self, form: &Form) -> Result<Option<Answers>> {
        let step = self.steps.borrow_mut().pop_front();
        match step {
            Some(Step::Shortcut(title, action)) => {
                assert_eq!(form.title, title);
                let shortcut = form
                    .shortcuts
                    .iter()
                    .find(|s| s.values.get("form-action") == Some(&action))
                    .expect("requested shortcut");
                assert!(shortcut.respond);
                Ok(Some(shortcut.values.clone()))
            }
            Some(Step::Draft(title, query, key, value)) => {
                assert_eq!(form.title, title);
                assert_eq!(form.query, query);
                assert_eq!(
                    form.fields
                        .iter()
                        .find(|field| field.key == key)
                        .unwrap()
                        .value,
                    value
                );
                let mut reply: Answers = form
                    .fields
                    .iter()
                    .filter(|field| !field.key.is_empty())
                    .map(|field| (field.key.clone(), field.value.clone()))
                    .collect();
                reply.insert("form-query".into(), form.query.clone());
                Ok(Some(reply))
            }
            Some(Step::ReadOnly(title, fragments)) => {
                assert_eq!(form.title, title);
                assert_eq!(form.accept, "关闭");
                assert!(form.cancel.is_empty());
                assert!(form.fields.iter().all(|field| field.key.is_empty()));
                let text = form
                    .fields
                    .iter()
                    .map(|field| field.note.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                for fragment in fragments {
                    assert!(text.contains(fragment), "missing {fragment:?} in {text}");
                }
                assert!(!text.contains("确认后会直接改动游戏目录"));
                Ok(Some(Answers::new()))
            }
            Some(Step::ReviewText(title, present, absent)) => {
                assert_eq!(form.title, title);
                let body = form
                    .fields
                    .iter()
                    .map(|field| field.note.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                for text in present {
                    assert!(body.contains(text), "missing {text:?} in {body}");
                }
                for text in absent {
                    assert!(!body.contains(text), "unexpected {text:?} in {body}");
                }
                Ok(None)
            }
            Some(Step::Form(title, answer)) => {
                assert_eq!(
                    form.title,
                    title,
                    "body: {}",
                    form.fields
                        .iter()
                        .map(|f| f.note.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                Ok(answer.map(|custom| {
                    let mut defaults: Answers = form
                        .fields
                        .iter()
                        .filter(|f| !f.key.is_empty())
                        .map(|f| (f.key.clone(), f.value.clone()))
                        .collect();
                    for (key, value) in custom {
                        assert!(
                            form.fields.iter().any(|f| f.key == key && f.enabled),
                            "unavailable field {key}"
                        );
                        defaults.insert(key, value);
                    }
                    defaults
                }))
            }
            _ => panic!(
                "unexpected modal: {} · {}",
                form.title,
                form.fields
                    .iter()
                    .map(|f| f.note.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        }
    }
    fn pick_paths(&self, kind: Kind, title: &str) -> Result<Vec<PathBuf>> {
        match self.steps.borrow_mut().pop_front() {
            Some(Step::CancelPick(expected)) => {
                assert_eq!(kind, expected, "{title}");
                Ok(Vec::new())
            }
            Some(Step::Pick(expected, path)) => {
                assert_eq!(kind, expected, "{title}");
                Ok(vec![path])
            }
            _ => panic!("unexpected picker: {title}"),
        }
    }
}
impl Desktop for Script {
    fn display(&self, _: &Data) {}
    fn settings_candidates(&self) -> Vec<PathBuf> {
        self.settings_candidates.clone()
    }
    fn game_candidates(&self) -> Vec<PathBuf> {
        self.game_candidates.clone()
    }
    fn launch_game(&self, _: &mut crate::core::Core) -> Result<()> {
        self.launches.set(self.launches.get() + 1);
        Ok(())
    }
    fn loader_runtime(&self, _: &mut crate::core::Core, _: Option<&str>) -> serde_json::Value {
        let check = self.loader_checks.get() + 1;
        self.loader_checks.set(check);
        json!({"state":"matched","check":check})
    }
    fn query_update(&self, target: &crate::updates::Target) -> Result<serde_json::Value> {
        match target {
            crate::updates::Target::ModGitHub(repo) => {
                assert_eq!(repo, "Owner/Project");
                anyhow::bail!("GitHub 无法连接")
            }
            crate::updates::Target::Nexus(id) => {
                assert_eq!(*id, 20017);
                Ok(json!({"data":{"mod":{"modId":20017,"version":"2.8.10"}}}))
            }
            crate::updates::Target::DiveCrate => {
                self.app_update_checks.set(self.app_update_checks.get() + 1);
                Ok(json!(&*self.app_releases.borrow()))
            }
        }
    }
}
fn accept(title: &str) -> Step {
    Step::Form(title.into(), Some(Answers::new()))
}
fn cancel(title: &str) -> Step {
    Step::Form(title.into(), None)
}
fn fill(title: &str, fields: &[(&str, &str)]) -> Step {
    Step::Form(
        title.into(),
        Some(
            fields
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        ),
    )
}

struct TestApp {
    base: PathBuf,
    program: PathBuf,
    app: App<Script>,
    _temp: TempDir,
}
impl TestApp {
    fn new() -> Self {
        let fallback = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/formal-tests");
        let parent = std::env::var_os("DIVECRATE_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or(fallback);
        fs::create_dir_all(&parent).unwrap();
        let temp = tempfile::Builder::new()
            .prefix("desktop-host-")
            .tempdir_in(parent)
            .unwrap();
        let base = temp.path().canonicalize().unwrap();
        let program = base.join("program");
        fs::create_dir(&program).unwrap();
        let mut app = App::new(&program, Script::default()).unwrap();
        app.execute(Command::Start).unwrap();
        assert!(app.data.bound(), "{}", app.data.status);
        assert_eq!(
            fs::canonicalize(str_at(&app.data.workspace, "location")).unwrap(),
            program.join("Data")
        );
        assert!(app.data.mods().is_empty());
        Self {
            base,
            program,
            app,
            _temp: temp,
        }
    }
    fn command(&mut self, key: &str, arg: &str) {
        self.app
            .execute(Command::Action(key.into(), arg.into()))
            .unwrap();
        self.app.ui.checked();
    }
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}

#[test]
fn loader_tabs_switch_without_a_dialog_and_keep_core_validation() {
    let mut t = TestApp::new();
    let initial = t.app.core.revision();
    t.command("loader-select", "停用");
    assert!(t.app.select_loader_tab("Boot").is_err());
    assert!(t.app.select_loader_tab("MDL3").is_err());
    // A stale sidebar row must not activate a package absent from the store.
    t.app.data.workspace["mods"] = json!([
        {"id":"mdl","loader":true,"enabled":false,"selected":{"options":{"enabled":[1]}}},
        {"id":"other","loader":true,"enabled":false}
    ]);
    let error = t.app.select_loader_tab("MDL3").unwrap_err();
    assert!(error_is(&error, "NOT_FOUND"), "{error}");
    t.app.data.workspace["mods"][1]["enabled"] = json!(true);
    t.command("loader-select", "MDL3");
    assert_eq!(t.app.core.revision(), initial);
    t.command("loader-select", "停用");
    assert!(t.app.data.workspace["loader"].is_null());
    assert!(t.app.core.revision() > initial);
}

#[test]
fn startup_download_preferences_are_opt_in_and_saved_without_network() {
    let mut t = TestApp::new();
    assert_eq!(t.app.data.workspace["checkOnStartup"], true);
    assert_eq!(t.app.data.workspace["autoDownload"], false);
    t.app.ui.add([fill(
        "管理器设置",
        &[("check-on-startup", "1"), ("auto-download", "0")],
    )]);
    t.command("app-settings", "");
    let workspace = t.app.core.call("getWorkspace", json!({})).unwrap();
    assert_eq!(workspace["checkOnStartup"], false);
    assert_eq!(workspace["autoDownload"], true);
    assert_eq!(t.app.ui.app_update_checks.get(), 0);
}

#[test]
fn manager_update_settings_only_change_on_save_and_filter_one_manual_query() {
    let mut t = TestApp::new();
    let rev = t.app.core.revision();
    t.app.ui.add([Step::Form("管理器设置".into(), None)]);
    t.command("app-settings", "");
    t.app.ui.add([accept("管理器设置")]);
    t.command("app-settings", "");
    assert_eq!(t.app.core.revision(), rev);
    assert_eq!(t.app.ui.app_update_checks.get(), 0);

    t.app.ui.app_releases.replace(vec![
        json!({"tag_name":"v0.4.0","draft":false,"prerelease":false}),
        json!({"tag_name":"v0.5.0-beta.2","draft":false,"prerelease":true}),
        json!({"tag_name":"v0.5.0-beta.10","draft":false,"prerelease":false}),
        json!({"tag_name":"v9.0.0","draft":true,"prerelease":false}),
    ]);
    t.app.ui.add([Step::ReviewText(
        "更新结果",
        vec![
            "公开版本与当前版本相同 · v0.4.0",
            "发现更新 · v0.5.0-beta.10",
        ],
        vec!["v9.0.0"],
    )]);
    t.command("app-updates", "");
    assert_eq!(t.app.ui.app_update_checks.get(), 1);
    assert_eq!(t.app.core.revision(), rev);

    t.app
        .ui
        .add([fill("管理器设置", &[("check-prerelease", "1")])]);
    t.command("app-settings", "");
    assert_eq!(t.app.core.revision(), rev + 1);
    assert_eq!(t.app.data.workspace["checkPrerelease"], false);
    assert_eq!(t.app.ui.app_update_checks.get(), 1);
    t.app.ui.app_releases.borrow_mut().remove(0);
    t.app.ui.add([Step::ReviewText(
        "更新结果",
        vec!["本次查询未找到正式版"],
        vec!["v0.5.0-beta.10", "发现更新", "本次查询未找到发布版本"],
    )]);
    t.command("app-updates", "");
    assert_eq!(t.app.ui.app_update_checks.get(), 2);
    assert_eq!(t.app.core.revision(), rev + 1);
}

#[test]
fn update_checks_are_read_only_and_one_provider_failure_keeps_the_other_result() {
    let mut t = TestApp::new();
    let folder = t.base.join("updates");
    package(
        &folder,
        "测试 MOD",
        "821ad98f-26ce-411e-9932-17f1428d703c",
        1,
        false,
    );
    t.app
        .ui
        .add([fill("检查导入内容", &[("enable", "1")]), accept("确认入库")]);
    t.app.execute(Command::Import(vec![folder])).unwrap();
    let id = str_at(&t.app.data.workspace["mods"][0], "id").to_owned();
    let rev = t.app.core.revision();
    t.app.ui.add([
        fill(
            "检查 MOD 更新",
            &[
                ("github", "Owner/Project"),
                ("nexus", "20017"),
                ("version", "2.1"),
            ],
        ),
        Step::ReviewText(
            "更新结果",
            vec!["GitHub 无法连接", "发现更新 · 2.8.10"],
            vec![],
        ),
    ]);
    t.command("mod-updates", &id);
    t.app.ui.add([Step::ReviewText(
        "更新结果",
        vec![
            concat!("当前版本 · ", env!("CARGO_PKG_VERSION")),
            "本次查询未找到发布版本",
        ],
        vec![],
    )]);
    t.command("app-updates", "");
    t.app.ui.checked();
    assert_eq!(t.app.core.revision(), rev);
    assert!(t.app.data.workspace["mods"][0]["update"]["github"].is_null());
}

#[test]
fn loader_check_refreshes_once_when_entering_from_library_or_a_blocked_export() {
    let mut t = TestApp::new();
    for (name, guid) in [
        ("脚本 A", "290958f1-40b6-4802-9f2c-31a9a80644bc"),
        ("脚本 B", "886a3424-13ed-44e8-a196-4cb784db1ebb"),
    ] {
        let folder = t.base.join(name);
        package(&folder, name, guid, 1, false);
        let patch = folder.join("9ba626afa44a3aa3.patch_0");
        let mut bytes = fs::read(&patch).unwrap();
        bytes[72..80].copy_from_slice(&0xf476df93691895fau64.to_le_bytes());
        bytes[80..88].copy_from_slice(&0xa14e8dfa2cd117e2u64.to_le_bytes());
        fs::write(patch, bytes).unwrap();
        t.app
            .ui
            .add([fill("检查导入内容", &[("enable", "1")]), accept("确认入库")]);
        t.app.execute(Command::Import(vec![folder])).unwrap();
        t.app.ui.checked();
    }
    assert!(flag(&t.app.data.analysis, "blocked"));
    // The two scripts live in the synthetic store. The loader summary and its
    // read-only diagnostic are supplied by the desktop test double.
    t.app.data.workspace["mods"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"mdl","loader":true,"enabled":true}));
    let revision = t.app.core.revision();
    for (index, (action, arg)) in [("page", "check"), ("show-conflicts", ""), ("export", "")]
        .into_iter()
        .enumerate()
    {
        t.command("page", "library");
        t.command(action, arg);
        assert_eq!(t.app.data.page, "check");
        assert_eq!(t.app.data.loader_diagnostic["check"], index + 1);
        assert_eq!(t.app.ui.loader_checks.get(), index + 1);
    }
    t.command("export", "");
    assert_eq!(t.app.ui.loader_checks.get(), 4);
    assert_eq!(t.app.data.loader_diagnostic["check"], 4);
    assert_eq!(t.app.core.revision(), revision);
}

fn package(path: &Path, name: &str, guid: &str, resource: u32, variants: bool) {
    fs::create_dir_all(path).unwrap();
    let mut doc = json!({"Version":1,"Guid":guid,"Name":name});
    if variants {
        doc["Options"] = json!([{"Name":"可选效果","Include":["option"]},{"Name":"额外色彩","Include":["extra"]}]);
    }
    fs::write(path.join("manifest.json"), doc.to_string()).unwrap();
    for (i, dir) in if variants {
        vec!["option", "extra"]
    } else {
        vec![""]
    }
    .into_iter()
    .enumerate()
    {
        let target = path.join(dir);
        fs::create_dir_all(&target).unwrap();
        let mut data = vec![0u8; 152];
        data[..4].copy_from_slice(&0xf0000011_u32.to_le_bytes());
        data[8..12].copy_from_slice(&1u32.to_le_bytes());
        data[72..76].copy_from_slice(&(resource + i as u32).to_le_bytes());
        data[80..88].copy_from_slice(&10u64.to_le_bytes());
        data[88..96].copy_from_slice(&152u64.to_le_bytes());
        data[128..132].copy_from_slice(&1u32.to_le_bytes());
        data.push(11 + i as u8);
        fs::write(target.join("9ba626afa44a3aa3.patch_0"), data).unwrap();
    }
}

fn synthetic_game(f: &TestApp) -> PathBuf {
    let steamapps = f.folder("steam/steamapps");
    let game = steamapps.join("common/Helldivers 2");
    fs::create_dir_all(game.join("bin")).unwrap();
    fs::create_dir_all(game.join("data")).unwrap();
    fs::write(
        steamapps.join("appmanifest_553850.acf"),
        r#""AppState" { "appid" "553850" "installdir" "Helldivers 2" }"#,
    )
    .unwrap();
    fs::write(game.join("bin/helldivers2.exe"), b"MZ synthetic executable").unwrap();
    fs::write(game.join("data/bundles.nxa"), b"bundle fixture").unwrap();
    fs::write(game.join("data/bundles.00.nxa"), b"segment fixture").unwrap();
    game
}

#[test]
fn independent_library_reopens_presets_shared_options_and_export_without_source() {
    let mut f = TestApp::new();
    let alpha = f.base.join("alpha");
    let beta = f.base.join("beta");
    package(
        &alpha,
        "灯光",
        "81bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        1,
        true,
    );
    package(
        &beta,
        "声音",
        "81ea3ef0-de50-462e-ad2a-231899e6ad59",
        10,
        false,
    );
    f.app.ui.add([
        fill("检查导入内容", &[("enable", "1"), ("opt-0", "1")]),
        accept("确认入库"),
        accept("检查导入内容"),
        accept("确认入库"),
    ]);
    f.app
        .execute(Command::Import(vec![alpha.clone(), beta.clone()]))
        .unwrap();
    f.app.ui.checked();
    assert_eq!(f.app.data.mods().len(), 2);
    assert_eq!(num(f.app.data.active(), "enabled"), 2);
    let original_profile = f.app.data.active_id().to_owned();
    let a = str_at(&f.app.data.mods()[0], "id").to_owned();
    let b = str_at(&f.app.data.mods()[1], "id").to_owned();
    f.app.ui.add([fill("复制当前预设", &[("name", "拍照")])]);
    f.command("copy-profile", "");
    let copy = f.app.data.active_id().to_owned();
    f.app.execute(Command::Move(b.clone(), -1)).unwrap();
    f.app.execute(Command::Toggle(b.clone(), false)).unwrap();
    f.app.execute(Command::Options(a.clone(), 1, None)).unwrap();
    f.command("profile", &original_profile);
    assert_eq!(f.app.data.mods()[0]["id"], a);
    assert!(flag(f.app.data.find_mod(&b).unwrap(), "enabled"));
    assert_eq!(
        f.app.data.find_mod(&a).unwrap()["selected"]["options"]["enabled"],
        json!([0, 1])
    );
    f.command("profile", &copy);
    assert_eq!(f.app.data.mods()[0]["id"], b);
    assert!(!flag(f.app.data.find_mod(&b).unwrap(), "enabled"));
    f.app.core.close();
    f.app = App::new(&f.program, Script::default()).unwrap();
    f.app.execute(Command::Start).unwrap();
    assert_eq!(f.app.data.active_id(), copy);
    assert_eq!(f.app.data.mods()[0]["id"], b);
    assert_eq!(
        f.app.data.find_mod(&a).unwrap()["selected"]["options"]["enabled"],
        json!([0, 1])
    );
    fs::rename(&alpha, f.base.join("source-removed-a")).unwrap();
    fs::rename(&beta, f.base.join("source-removed-b")).unwrap();
    let target = f.folder("export");
    f.app.ui.add([
        Step::Pick(Kind::Folder, target.clone()),
        fill("导出到新的文件夹", &[("name", "snapshot")]),
        accept("核对导出清单"),
        accept("已导出独立副本"),
    ]);
    f.command("export", "");
    assert!(target.join("snapshot/DiveCrate.json").is_file());
    assert!(target.join("snapshot/data").is_dir());
}

#[test]
fn deployment_cancellation_confirmation_and_clear_use_a_synthetic_steam_installation() {
    let mut f = TestApp::new();
    let initial_revision = f.app.core.revision();
    f.app.ui.add([Step::ReadOnly(
        "部署预览",
        vec!["已启用 0 个 MOD", "还没有启用 MOD", "未执行部署"],
    )]);
    f.command("deploy", "");
    assert_eq!(f.app.core.revision(), initial_revision);

    let source = f.base.join("tone");
    package(
        &source,
        "来电",
        "14bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        3,
        false,
    );
    f.app.ui.add([accept("检查导入内容"), accept("确认入库")]);
    f.app.execute(Command::Import(vec![source])).unwrap();
    f.app.ui.checked();
    let before = f.app.data.workspace.clone();
    let before_revision = f.app.core.revision();
    f.app.ui.add([Step::CancelPick(Kind::Folder)]);
    f.command("deploy", "");
    f.app.reload().unwrap();
    assert_eq!(f.app.data.workspace, before);
    assert_eq!(f.app.core.revision(), before_revision);

    let game = synthetic_game(&f);
    f.app.ui.game_candidates = vec![game.clone()];
    f.app.ui.add([cancel("确认 Steam 游戏目录")]);
    f.command("deploy", "");
    assert!(f.app.data.workspace["gameTarget"].is_null());
    f.app
        .ui
        .add([accept("确认 Steam 游戏目录"), cancel("部署到游戏预览")]);
    f.command("deploy", "");
    assert_eq!(f.app.data.workspace["gameTarget"]["managed"], 0);
    assert!(!game.join(".divecrate-deploy").exists());
    let patch = game.join("data/9ba626afa44a3aa3.patch_0");
    assert!(!patch.exists());

    f.app.ui.add([cancel("部署并启动")]);
    f.command("deploy-launch", "");
    assert!(!patch.exists());
    assert_eq!(f.app.ui.launches.get(), 0);
    f.app.ui.add([accept("部署并启动")]);
    f.command("deploy-launch", "");
    assert!(patch.is_file());
    assert_eq!(f.app.ui.launches.get(), 1);
    assert_eq!(f.app.data.workspace["gameTarget"]["managed"], 1);
    assert_eq!(f.app.data.deployment["state"], "matchesRecord");
    f.app.ui.add([cancel("启动游戏")]);
    f.command("launch", "");
    assert_eq!(f.app.ui.launches.get(), 1);
    f.app.ui.add([accept("启动游戏")]);
    f.command("launch", "");
    assert_eq!(f.app.ui.launches.get(), 2);
    let no_change = f
        .app
        .core
        .call("previewGameDeployment", json!({"operation":"apply"}))
        .unwrap();
    let file = fs::read(&patch).unwrap();
    let rev = f.app.core.revision();
    f.app.ui.add([cancel("部署并启动")]);
    f.app.review_game_plan(&no_change, true).unwrap();
    assert_eq!(f.app.ui.launches.get(), 2);
    f.app.ui.add([accept("部署并启动")]);
    f.app.review_game_plan(&no_change, true).unwrap();
    assert_eq!(f.app.ui.launches.get(), 3);
    assert_eq!(f.app.core.revision(), rev);
    assert_eq!(fs::read(&patch).unwrap(), file);
    f.app.ui.checked();
    f.app.ui.add([Step::ReadOnly(
        "部署到游戏预览",
        vec!["游戏文件和部署记录均已一致"],
    )]);
    f.command("deploy", "");
    f.app.ui.add([accept("清除部署预览")]);
    f.command("clear-deploy", "");
    assert!(!patch.exists());
    assert_eq!(f.app.data.workspace["gameTarget"]["managed"], 0);
    f.app.ui.add([cancel("解除游戏目录关联")]);
    f.command("release-game-target", "");
    assert!(game.join(".divecrate-deploy").exists());
    f.app.ui.add([accept("解除游戏目录关联")]);
    f.command("release-game-target", "");
    assert!(!game.join(".divecrate-deploy").exists());
    assert!(f.app.data.workspace["gameTarget"].is_null());
    assert_eq!(
        fs::read(game.join("data/bundles.nxa")).unwrap(),
        b"bundle fixture"
    );

    let preview = f.app.core.call("previewDeployment", json!({})).unwrap();
    let error = f.app.core.commit("applyPlan", &preview).unwrap_err();
    assert!(error_is(&error, "REF_MISMATCH"), "{error:?}");
    assert_eq!(f.app.core.revision(), before_revision);
}

#[test]
fn overlap_resolution_uses_current_order_and_only_moves_the_preferred_mod() {
    let mut f = TestApp::new();
    let left = f.base.join("left");
    let middle = f.base.join("middle");
    let right = f.base.join("right");
    package(
        &left,
        "灯光",
        "81bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        1,
        true,
    );
    package(
        &middle,
        "音色",
        "36bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        20,
        false,
    );
    package(
        &right,
        "色彩",
        "28bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        1,
        true,
    );
    let file = right.join("option/9ba626afa44a3aa3.patch_0");
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() = 21;
    fs::write(file, bytes).unwrap();
    for (pkg, custom) in [(left, true), (middle, false), (right, true)] {
        let fields = if custom {
            vec![("enable", "1"), ("opt-0", "1")]
        } else {
            vec![("enable", "1")]
        };
        f.app
            .ui
            .add([fill("检查导入内容", &fields), accept("确认入库")]);
        f.app.execute(Command::Import(vec![pkg])).unwrap();
        f.app.ui.checked();
    }
    f.command("show-conflicts", "");
    let issue = rows(&f.app.data.analysis, "findings")
        .iter()
        .find(|finding| finding["code"] == "OVERLAP")
        .unwrap()["overlap"]
        .clone();
    let id = str_at(&issue, "id");
    let a = str_at(&issue["left"], "modId");
    let b = str_at(&issue["right"], "modId");
    assert_eq!(issue["left"]["options"][0]["name"], "可选效果");
    assert_eq!(issue["right"]["options"][0]["name"], "可选效果");
    let initial = f.app.core.revision();
    f.app
        .ui
        .add([Step::Shortcut("灯光 与 色彩".into(), "right".into())]);
    f.command("review-conflict", id);
    assert_eq!(f.app.data.focus, b);
    assert_eq!(f.app.data.conflict_options, vec![0]);
    assert_ne!(f.app.data.conflict_jump, 0);
    f.command("prefer-conflict", &format!("{id}/{b}"));
    assert_eq!(f.app.core.revision(), initial);
    let move_a = format!("{id}/{a}");
    f.app.ui.add([cancel("调整重叠项的优先级")]);
    f.command("prefer-conflict", &move_a);
    assert_eq!(f.app.core.revision(), initial);
    f.app.ui.add([accept("调整重叠项的优先级")]);
    f.command("prefer-conflict", &move_a);
    let order = f
        .app
        .data
        .mods()
        .iter()
        .map(|m| str_at(m, "name"))
        .collect::<Vec<_>>();
    assert_eq!(order, ["音色", "色彩", "灯光"]);
    assert_eq!(
        rows(&f.app.data.analysis, "findings")
            .iter()
            .find(|finding| finding["code"] == "OVERLAP")
            .unwrap()["overlap"]["priorityModId"],
        a
    );
    f.app.execute(Command::Toggle(b.into(), false)).unwrap();
    let result = f
        .app
        .execute(Command::Action("prefer-conflict".into(), move_a));
    assert!(result.unwrap_err().to_string().contains("结果已经变化"));
    assert_eq!(crate::conflicts::overlap_count(&f.app.data.analysis), 0);
}
#[test]
fn canceled_or_failed_auto_save_keeps_the_committed_workspace() {
    let mut f = TestApp::new();
    let pkg = f.base.join("tone");
    package(
        &pkg,
        "来电",
        "14bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        3,
        false,
    );
    f.app.ui.add([cancel("检查导入内容")]);
    f.app.execute(Command::Import(vec![pkg.clone()])).unwrap();
    assert!(f.app.data.mods().is_empty());
    let before = f.app.core.revision();
    f.app.ui.add([
        accept("自动保存未完成"),
        cancel("自动保存未完成"),
        accept("放弃这次未保存的修改？"),
    ]);
    f.app
        .execute(Command::Toggle("not-a-mod".into(), true))
        .unwrap();
    assert_eq!(f.app.core.revision(), before);
    assert!(f.app.data.mods().is_empty());
    f.app.ui.checked();
    assert!(pkg.join("manifest.json").is_file());
}
#[test]
fn settings_edit_writes_an_independent_copy_without_protected_values_changing() {
    let mut f = TestApp::new();
    let root = f.folder("settings");
    let output = f.folder("other");
    let description = json!({
        "title":"自检设置","settings":"test_settings.txt","version":"1.2.3",
        "menu_owned":["protected"],
        "options":[
            {"key":"glow","type":"toggle","en":"Glow","default":true},
            {"key":"protected","type":"toggle","en":"Protected"},
            {"key":"choice_padded","type":"choice","en":"Padded choice","choices":["One","Two"]},
            {"key":"choice_spaced","type":"choice","en":"Spaced choice","choices":["One","Two"]},
            {"key":"toggle_spaced","type":"toggle","en":"Spaced toggle"}
        ]
    });
    fs::write(root.join("test_options.json"), description.to_string()).unwrap();
    let original = concat!(
        "settings_version=1.2.3\r\n",
        "glow=true\r\n",
        "protected=true\r\n",
        "choice_padded=01\r\n",
        "choice_spaced= 1\r\n",
        "toggle_spaced= true \r\n",
        "#end\r\n",
    );
    fs::write(root.join("test_settings.txt"), original).unwrap();
    f.app.ui.add([Step::Pick(Kind::Folder, root.clone())]);
    f.command("settings-root", "");
    let panel = f.app.data.settings[0].clone();
    let id = str_at(&panel, "id").to_owned();
    assert!(!str_at(&panel, "digest").is_empty(), "{}", panel["notice"]);
    let fields = rows(&panel, "fields");
    let index = fields.iter().position(|v| v["key"] == "glow").unwrap();
    assert!(!flag(&fields[index], "readOnly"));
    assert!(flag(
        fields.iter().find(|v| v["key"] == "protected").unwrap(),
        "readOnly"
    ));
    let key = format!("setting-{index}");
    f.app.ui.add([
        fill(str_at(&panel, "name"), &[(&key, "1")]),
        Step::CancelPick(Kind::Folder),
        Step::Draft(
            str_at(&panel, "name").into(),
            "glow".into(),
            key.clone(),
            "1".into(),
        ),
        Step::Pick(Kind::Folder, output.clone()),
        accept("已另存设置副本"),
    ]);
    f.command("settings-panel", &format!("{id}\nGlow"));
    assert_eq!(
        fs::read_to_string(root.join("test_settings.txt")).unwrap(),
        original
    );
    assert_eq!(
        fs::read_to_string(output.join("test_settings.txt")).unwrap(),
        original.replacen("glow=true", "glow=false", 1)
    );
}

fn game_settings(root: &Path, id: &str) {
    let desc = json!({
        "title": id,
        "settings": format!("{id}_settings.txt"),
        "version": "1.2.3",
        "options": [{"key":"glow","type":"toggle","en":"Glow","default":true}]
    });
    fs::write(root.join(format!("{id}_options.json")), desc.to_string()).unwrap();
    fs::write(
        root.join(format!("{id}_settings.txt")),
        "settings_version=1.2.3\r\nglow=false\r\n#end\r\n",
    )
    .unwrap();
}

#[test]
fn settings_page_reads_one_default_refreshes_and_honors_manual_choice() {
    let mut f = TestApp::new();
    let default = f.folder("game-settings");
    let manual = f.folder("manual-settings");
    game_settings(&default, "first");
    game_settings(&manual, "second");
    f.app.ui.settings_candidates = vec![default.clone()];

    f.command("page", "settings");
    assert_eq!(f.app.data.settings[0]["id"], "first");
    assert_eq!(f.app.data.settings[0]["fields"][0]["value"], "false");
    let before = f.app.settings_ref.clone().unwrap();
    fs::write(
        default.join("first_settings.txt"),
        "settings_version=1.2.3\r\nglow=true\r\n#end\r\n",
    )
    .unwrap();
    f.command("settings-refresh", "");
    assert_ne!(f.app.settings_ref.as_deref(), Some(before.as_str()));
    assert_eq!(f.app.data.settings[0]["fields"][0]["value"], "true");

    f.app.ui.add([Step::Pick(Kind::Folder, manual.clone())]);
    f.command("settings-root", "");
    f.command("page", "library");
    f.command("page", "settings");
    assert_eq!(f.app.data.settings[0]["id"], "second");
    assert_eq!(f.app.data.settings_path, divecrate::fsx::display(&manual));

    fs::rename(&manual, f.base.join("moved-settings")).unwrap();
    f.command("settings-refresh", "");
    assert!(f.app.data.settings.is_empty());
    assert!(f.app.settings_ref.is_none());
    assert!(f.app.data.settings_error.is_some());
    assert_eq!(f.app.data.settings_path, divecrate::fsx::display(&manual));

    f.app.ui.add([accept("打开其他资料库")]);
    f.command("change-library", "");
    assert!(f.app.settings_override.is_none());
    assert!(f.app.data.settings_path.is_empty());
}

#[test]
fn settings_page_asks_which_of_multiple_candidates_to_use() {
    let mut f = TestApp::new();
    let other = f.folder("other-profile");
    let target = f.folder("current-profile");
    game_settings(&target, "current");
    game_settings(&other, "other");
    f.app.ui.settings_candidates = vec![other, target.clone()];

    f.command("page", "settings");
    assert_eq!(f.app.data.settings_candidates.len(), 2);
    assert!(f.app.data.settings.is_empty());
    assert!(f.app.settings_ref.is_none());

    f.command("settings-candidate", "1");
    assert_eq!(f.app.data.settings[0]["id"], "current");
    assert_eq!(f.app.data.settings_path, divecrate::fsx::display(&target));
    assert!(f.app.data.settings_candidates.is_empty());
}

#[test]
fn storage_page_checks_the_bound_volume_and_refreshes() {
    let mut f = TestApp::new();
    assert!(f.app.data.volume_space.is_none());
    f.command("page", "storage");
    let (total, free) = f.app.data.volume_space.expect("local test volume capacity");
    assert!(total > 0 && free <= total);
    assert_eq!(num(&f.app.data.workspace, "bytes"), 0);
    f.command("refresh-volume", "");
    assert_eq!(f.app.data.volume_space.unwrap().0, total);
}

#[test]
fn selected_package_defaults_survive_restart_and_stay_out_of_the_export() {
    let mut f = TestApp::new();
    let source = f.base.join("package-settings");
    package(
        &source,
        "灯光",
        "81bc901c-00e5-4cd1-9d50-d45ed39d0b25",
        1,
        false,
    );
    f.app.ui.add([accept("检查导入内容"), accept("确认入库")]);
    f.app
        .execute(Command::Import(vec![source.clone()]))
        .unwrap();
    f.app.ui.checked();
    let original_mod = f.app.data.mods()[0].clone();
    assert!(rows(&original_mod, "settingsPreviews").is_empty());
    game_settings(&source, "preview");
    let invalid = json!({
        "title":"非法路径",
        "settings":"../foreign_settings.txt",
        "version":"1.2.3",
        "options":[{"key":"flag","type":"toggle","default":true}]
    });
    fs::write(source.join("invalid_options.json"), invalid.to_string()).unwrap();
    fs::create_dir(source.join("nested")).unwrap();
    game_settings(&source.join("nested"), "nested");
    f.app.ui.add([accept("检查导入内容")]);
    f.app
        .execute(Command::Import(vec![source.clone()]))
        .unwrap();
    f.app.ui.checked();
    let id = str_at(&f.app.data.mods()[0], "id").to_owned();
    let build_id = str_at(&f.app.data.mods()[0]["selected"], "buildId").to_owned();
    let package_digest = str_at(&f.app.data.mods()[0]["builds"][0], "digest").to_owned();
    assert_eq!(original_mod["id"], id);
    assert_eq!(original_mod["selected"], f.app.data.mods()[0]["selected"]);
    assert_eq!(original_mod["builds"][0]["digest"], package_digest);
    assert_eq!(original_mod["enabled"], f.app.data.mods()[0]["enabled"]);
    assert_eq!(rows(&f.app.data.mods()[0], "settingsPreviews").len(), 1);
    fs::rename(&source, f.base.join("source-disconnected")).unwrap();
    f.app.core.close();
    f.app = App::new(&f.program, Script::default()).unwrap();
    f.app.execute(Command::Start).unwrap();
    f.command("page", "settings");
    assert!(f.app.data.settings.is_empty());
    assert!(f.app.settings_ref.is_none());
    let item = f.app.data.find_mod(&id).unwrap();
    assert_eq!(item["builds"][0]["digest"], package_digest);
    assert_eq!(item["settingsPreviews"][0]["id"], "preview");
    let preview = f
        .app
        .core
        .call(
            "getPackageSettings",
            json!({"modId":id,"buildId":build_id,"id":"preview"}),
        )
        .unwrap();
    assert_eq!(preview["fields"][0]["defaultValue"], "true");
    assert!(!flag(&preview["fields"][0], "hasValue"));
    assert!(flag(&preview["fields"][0], "readOnly"));
    assert!(str_at(&preview, "digest").is_empty());
    assert!(
        f.app
            .core
            .call(
                "getPackageSettings",
                json!({"modId":id,"buildId":"other","id":"preview"}),
            )
            .is_err()
    );
    f.app.ui.add([accept("preview")]);
    f.command("settings-preview", &format!("{id}/0"));

    let out = f.folder("export");
    f.app.ui.add([
        Step::Pick(Kind::Folder, out.clone()),
        fill("导出到新的文件夹", &[("name", "snapshot")]),
        accept("核对导出清单"),
        accept("已导出独立副本"),
    ]);
    f.command("export", "");
    let files = fs::read_dir(out.join("snapshot/data"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 1);
    assert!(files[0].contains(".patch_"));
}

#[test]
fn arsenal_maps_renamed_locations_requires_order_and_reviews_after_detach() {
    let mut f = TestApp::new();
    let original = f.app.data.active_id().to_owned();
    let mods = f.folder("arsenal-mods");
    let data = f.base.join("hd2a_data.json");
    package(
        &mods.join("Tone"),
        "声音",
        "8ebc901c-00e5-4cd1-9d50-d45ed39d0b25",
        123,
        true,
    );
    let snapshot = json!({
        "librarySystemVersion":1,"selectedProfile":"night","deployedProfile":"night",
        "profileOrder":["night","day"],
        "modsLibrary":[{"uuid":"tone","label":"声音","path":"C:\\OldLibrary\\Tone",
            "options":[{"name":"可选效果","include":["option"]},{"name":"额外色彩","include":["extra"]}]}],
        "modsList":{
            "night":{"label":"Arsenal 夜间","mods":[{"uuid":"tone","enabled":true,"options":[
                {"name":"可选效果","enabled":true},{"name":"额外色彩","enabled":true}
            ]}]},
            "day":{"label":"Arsenal 日常","mods":[{"uuid":"tone","enabled":false}]}
        }
    });
    let json = snapshot.to_string();
    fs::write(&data, &json).unwrap();
    let root = mods.to_str().unwrap();
    f.app.ui.add([
        Step::Pick(Kind::Arsenal, data.clone()),
        fill("选择要迁入的预设", &[("profile-0", "1"), ("root", root)]),
        fill("原管理器如何排序？", &[("order", "0")]),
        fill("核对来源目录", &[("decision-0", "0")]),
        accept("核对迁移内容"),
        cancel("迁入结果"),
    ]);
    f.command("arsenal-manual", "");
    assert_eq!(f.app.data.active_id(), original);
    assert_eq!(f.app.data.profiles().len(), 2);
    let prof = f
        .app
        .data
        .profiles()
        .iter()
        .find(|p| p["id"] != original)
        .unwrap();
    let migrated = str_at(prof, "id").to_owned();
    assert_eq!(num(prof, "enabled"), 1);
    assert!(str_at(prof, "name").contains("夜间"));
    assert_eq!(fs::read_to_string(&data).unwrap(), json);
    fs::rename(&mods, f.base.join("arsenal-mods-unavailable")).unwrap();
    fs::rename(&data, f.base.join("arsenal-source-unavailable.json")).unwrap();
    f.app.ui.add([accept("迁移对照")]);
    f.command("review-migration", &migrated);
    f.command("profile", &migrated);
    assert_eq!(num(f.app.data.active(), "enabled"), 1);
    assert!(num(&f.app.data.analysis, "files") > 0);
    let tone = str_at(&f.app.data.mods()[0], "id").to_owned();
    f.app.execute(Command::Options(tone, 1, None)).unwrap();
    let read_review = |f: &mut TestApp| {
        f.app
            .core
            .call("listMigrationRows", json!({"profileId":migrated}))
            .unwrap()
    };
    assert!(flag(&read_review(&mut f), "needsReview"));
    let visible = crate::deployment::deployment_state_for_screen("blocked", &f.app.data.analysis);
    assert_eq!(visible, "migrationReview");
    assert_eq!(
        crate::deployment::deployment_state_for_screen(
            "blocked",
            &json!({
                "findings":[{"level":"blocker","code":"MIGRATION_REVIEW"},{"level":"blocker","code":"BAD_PATCH"}]
            })
        ),
        "blocked"
    );
    f.app.ui.add([cancel("迁移对照")]);
    f.command("review-migration", "");
    assert!(flag(&read_review(&mut f), "needsReview"));
    let revision = f.app.core.revision();
    f.app.ui.add([Step::ReviewText(
        "核对迁入后的变化",
        vec!["关闭 · 额外色彩"],
        vec!["原来 ·", "当前共用主加载器", "可选效果"],
    )]);
    f.command("deploy", "");
    assert_eq!(f.app.core.revision(), revision);
    assert!(flag(&read_review(&mut f), "needsReview"));
    f.app
        .ui
        .add([accept("核对迁入后的变化"), Step::CancelPick(Kind::Folder)]);
    f.command("deploy", "");
    assert!(!flag(&read_review(&mut f), "needsReview"));
    assert!(f.app.data.workspace["gameTarget"].is_null());
}

#[test]
fn blocked_deployment_can_check_arsenal_once_then_return_to_the_same_launch_preview() {
    let mut f = TestApp::new();
    let mods = f.folder("arsenal-source/mods");
    let source = f.base.join("arsenal-source/hd2a_data.json");
    let tone = mods.join("Tone");
    package(
        &tone,
        "灯光",
        "8ebc901c-00e5-4cd1-9d50-d45ed39d0b25",
        123,
        true,
    );
    fs::write(&source, json!({
        "librarySystemVersion":1, "setTopPriority":false, "selectedProfile":"night",
        "deployedProfile":"night", "userModsDir":mods,
        "profileOrder":["night"],
        "modsLibrary":[{"uuid":"tone","label":"灯光","path":"Tone","options":[
            {"name":"可选效果","include":["option"]},{"name":"额外色彩","include":["extra"]}
        ]}],
        "modsList":{"night":{"label":"Arsenal 夜间","mods":[{"uuid":"tone","enabled":true,"options":[
            {"name":"可选效果","enabled":true},{"name":"额外色彩","enabled":false}
        ]}]}}
    }).to_string()).unwrap();
    f.app.ui.add([
        Step::Pick(Kind::Arsenal, source.clone()),
        fill(
            "选择要迁入的预设",
            &[("profile-0", "1"), ("root", mods.to_str().unwrap())],
        ),
        accept("核对迁移内容"),
        cancel("迁入结果"),
    ]);
    f.command("arsenal-manual", "");
    let profile = f
        .app
        .data
        .profiles()
        .iter()
        .find(|p| p["name"] == "Arsenal 夜间")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    f.command("profile", &profile);
    let id = str_at(&f.app.data.mods()[0], "id").to_owned();
    f.app.execute(Command::Options(id, 1, None)).unwrap();
    f.app.data.arsenal_candidate = source.to_str().unwrap().to_owned();

    let game = synthetic_game(&f);
    f.app.ui.game_candidates = vec![game.clone()];
    let patch = game.join("data/9ba626afa44a3aa3.patch_0");
    fs::copy(tone.join("option/9ba626afa44a3aa3.patch_0"), &patch).unwrap();
    let initial = fs::read(&patch).unwrap();
    f.app.ui.add([
        accept("核对迁入后的变化"),
        accept("确认 Steam 游戏目录"),
        cancel("发现已有游戏补丁"),
    ]);
    f.command("deploy-launch", "");
    assert!(!game.join(".divecrate-deploy").exists());
    assert_eq!(fs::read(&patch).unwrap(), initial);

    f.app.ui.add([
        accept("发现已有游戏补丁"),
        accept("核对上次部署的预设"),
        cancel("继续管理 Arsenal 部署"),
    ]);
    f.command("deploy-launch", "");
    assert!(!game.join(".divecrate-deploy").exists());

    f.app.ui.add([
        accept("发现已有游戏补丁"),
        accept("核对上次部署的预设"),
        accept("继续管理 Arsenal 部署"),
        cancel("部署并启动"),
    ]);
    f.command("deploy-launch", "");
    assert!(flag(&f.app.data.workspace["gameTarget"], "adopted"));
    assert_eq!(fs::read(&patch).unwrap(), initial);
    assert!(!game.join("data/9ba626afa44a3aa3.patch_1").exists());
    assert_eq!(f.app.ui.launches.get(), 0);
}
